//! Reuse frame storage whose values are never needed at the same time.
//!
//! Lowering first assigns virtual slots. This pass builds an instruction-level
//! CFG (including structured loops), solves backwards liveness, and colors the
//! interference graph. Calls preserve the caller's live values across resume
//! edges; callees have independent frames. Equal-sized aggregate regions can share storage too. Partial writes preserve
//! the rest of a region; only complete overwrites kill its previous value.

use std::collections::{BTreeSet, HashMap, VecDeque};

use crate::{
    Address, AggregateRegion, Continuation, ContinuationId, FrameAggregateDescriptor,
    FrameAggregateId, FrameInstruction, FrameSlot, FunctionDescriptor, ParameterLocation,
    Terminator, ValueOperand,
};

use crate::cir::effects::{self, Effect};
use crate::cir::operands::{map_body, map_terminator};

type Slots = BTreeSet<usize>;

#[derive(Default)]
struct Node {
    scalar_slots: usize,
    uses: Slots,
    defs: Slots,
    successors: Vec<usize>,
    copy: Option<(usize, usize)>,
}

impl Node {
    fn new(function: &FunctionDescriptor) -> Self {
        Self {
            scalar_slots: function.frame_slots(),
            ..Self::default()
        }
    }
    fn region_slot(&self, region: AggregateRegion) -> Option<usize> {
        match region {
            AggregateRegion::Frame(id) => Some(self.scalar_slots + id.index()),
            _ => None,
        }
    }
    fn read_region(&mut self, region: AggregateRegion) {
        if let Some(slot) = self.region_slot(region) {
            self.uses.insert(slot);
        }
    }
    fn write_region(&mut self, region: AggregateRegion, complete: bool) {
        if let Some(slot) = self.region_slot(region) {
            self.defs.insert(slot);
            if !complete {
                self.uses.insert(slot);
            }
        }
    }
    fn read(&mut self, address: Address) {
        match address {
            Address::Frame(slot) => {
                self.uses.insert(slot.index());
            }
            Address::ArrayElement { array, .. } => self.read_region(array),
            _ => {}
        }
    }
    fn write(&mut self, address: Address) {
        match address {
            Address::Frame(slot) => {
                self.defs.insert(slot.index());
            }
            Address::ArrayElement { array, .. } => self.write_region(array, false),
            _ => {}
        }
    }
    fn effect(&mut self, effect: Effect, function: &FunctionDescriptor) {
        match effect {
            Effect::Read(operand) => self.operand(operand, false, function),
            Effect::Write(operand) => self.operand(operand, true, function),
            Effect::Clobber(address) => self.write(address),
            Effect::MayWrite(region) => self.write_region(region, false),
            Effect::CallResult(callee) => {
                let _ = callee;
            }
        }
    }
    fn operand(&mut self, operand: ValueOperand, write: bool, function: &FunctionDescriptor) {
        match operand {
            ValueOperand::Cell(address) => {
                if write {
                    self.write(address);
                } else {
                    self.read(address);
                }
            }
            ValueOperand::Array(region) => {
                if write {
                    self.write_region(region, true);
                } else {
                    self.read_region(region);
                }
            }
            ValueOperand::Aggregate {
                region,
                offset,
                cells,
            } => {
                if write {
                    self.write_region(region, full_region(region, offset, cells, function));
                } else {
                    self.read_region(region);
                }
            }
        }
    }
}

fn full_region(
    region: AggregateRegion,
    offset: usize,
    cells: usize,
    function: &FunctionDescriptor,
) -> bool {
    matches!(region, AggregateRegion::Frame(id) if offset == 0 && function.frame_aggregate(id).unwrap().cells() == cells)
}

pub(crate) fn allocate(
    function: FunctionDescriptor,
    continuations: Vec<Continuation>,
) -> (FunctionDescriptor, Vec<Continuation>) {
    let mut nodes = Vec::new();
    // Reserve continuation entry nodes so forward and back edges can be wired
    // before their instruction bodies have been built.
    let entries: HashMap<_, _> = continuations
        .iter()
        .enumerate()
        .map(|(index, continuation)| (continuation.id(), index))
        .collect();
    nodes.resize_with(continuations.len(), || Node::new(&function));
    for continuation in &continuations {
        let terminal = terminator_node(continuation.terminator(), &entries, &function);
        let terminal_id = nodes.len();
        nodes.push(terminal);
        let first = build_body(continuation.body(), terminal_id, &mut nodes, &function);
        nodes[entries[&continuation.id()]].successors.push(first);
    }
    let live = liveness(&nodes);
    let mut interference =
        vec![Slots::new(); function.frame_slots() + function.frame_aggregates().len()];
    for (index, node) in nodes.iter().enumerate() {
        // Backend operations must retain distinct operands even when an input
        // dies at this instruction (notably destructive transfers and portals).
        let operands: Slots = node.uses.union(&node.defs).copied().collect();
        // A scalar or complete aggregate Copy can become a self-copy when its
        // source dies here. Live-out interference still separates both cells
        // whenever either value must remain independently observable.
        if node.copy.is_none() {
            clique(&mut interference, &operands);
        }
        for successor in &node.successors {
            for &definition in &node.defs {
                for &other in &live[*successor] {
                    edge(&mut interference, definition, other);
                }
            }
        }
        // Covers values initialized by frame entry, before any explicit write.
        if index == entries[&function.entry()] {
            clique(&mut interference, &live[index]);
            let parameters: Slots = function
                .parameter_locations()
                .iter()
                .map(|parameter| match parameter {
                    ParameterLocation::Cell(slot) => slot.index(),
                    ParameterLocation::Array(id)
                    | ParameterLocation::Aggregate(id)
                    | ParameterLocation::AggregateElement { aggregate: id, .. } => {
                        function.frame_slots() + id.index()
                    }
                })
                .collect();
            clique(&mut interference, &parameters);
            for parameter in parameters {
                for &other in &live[index] {
                    edge(&mut interference, parameter, other);
                }
            }
        }
    }
    let mut classes = vec![None; function.frame_slots()];
    classes.extend(
        function
            .frame_aggregates()
            .iter()
            .map(|region| Some(region.cells())),
    );
    let mut preferred = vec![Vec::new(); interference.len()];
    for (src, dst) in nodes.iter().filter_map(|n| n.copy) {
        preferred[src].push(dst);
        preferred[dst].push(src);
    }
    let mapping = color(&interference, &classes, &preferred);
    let count = mapping[..function.frame_slots()]
        .iter()
        .max()
        .map_or(0, |slot| slot + 1);
    let mut aggregates = Vec::new();
    let mut aggregate_ids = HashMap::new();
    let aggregate_mapping: Vec<_> = function
        .frame_aggregates()
        .iter()
        .map(|region| {
            let color = mapping[function.frame_slots() + region.id().index()];
            *aggregate_ids.entry(color).or_insert_with(|| {
                let id = FrameAggregateId::new(aggregates.len());
                aggregates.push(FrameAggregateDescriptor::new(id, region.cells()));
                id
            })
        })
        .collect();
    let parameters = function
        .parameter_locations()
        .iter()
        .map(|parameter| match parameter {
            ParameterLocation::Cell(slot) => {
                ParameterLocation::Cell(FrameSlot::new(mapping[slot.index()]))
            }
            ParameterLocation::Array(id) => ParameterLocation::Array(aggregate_mapping[id.index()]),
            ParameterLocation::Aggregate(id) => {
                ParameterLocation::Aggregate(aggregate_mapping[id.index()])
            }
            ParameterLocation::AggregateElement { aggregate, index } => {
                ParameterLocation::AggregateElement {
                    aggregate: aggregate_mapping[aggregate.index()],
                    index: *index,
                }
            }
        })
        .collect();
    let descriptor = FunctionDescriptor::new_aggregates(
        function.id(),
        parameters,
        count,
        aggregates,
        function.outbox_cells(),
        function.return_type(),
        function.entry(),
    )
    .with_fixed_context(function.fixed_context());
    let descriptor = match function.name() {
        Some(name) => descriptor.with_name(name),
        None => descriptor,
    };
    let continuations = continuations
        .into_iter()
        .map(|continuation| {
            let mut body = continuation.body().to_vec();
            let mut terminator = continuation.terminator().clone();
            let remap = &mut |address: &mut Address| match address {
                Address::Frame(slot) => *slot = FrameSlot::new(mapping[slot.index()]),
                Address::ArrayElement {
                    array: AggregateRegion::Frame(id),
                    ..
                } => *id = aggregate_mapping[id.index()],
                _ => {}
            };
            map_body(&mut body, remap);
            map_terminator(&mut terminator, remap);
            Continuation::new(continuation.id(), continuation.function(), body, terminator)
                .with_source_spans(
                    continuation.body_sources().to_vec(),
                    continuation.terminator_source(),
                )
        })
        .collect();
    (descriptor, continuations)
}

fn build_body(
    body: &[FrameInstruction],
    mut next: usize,
    nodes: &mut Vec<Node>,
    function: &FunctionDescriptor,
) -> usize {
    let mut end = body.len();
    while end > 0 {
        if let Some((start, region)) = full_field_copy(body, end, function) {
            let mut node = Node::new(function);
            node.successors.push(next);
            node.write_region(region, true);
            for instruction in &body[start..end] {
                if let FrameInstruction::Copy { src, .. } = instruction {
                    node.read(*src);
                }
            }
            next = nodes.len();
            nodes.push(node);
            end = start;
            continue;
        }
        // Lowering clears aggregates with a contiguous run of element sets.
        // Treat a full run as one definition so stale contents are not live.
        if let Some((start, region)) = full_initialization(body, end, function) {
            let mut node = Node::new(function);
            node.successors.push(next);
            node.write_region(region, true);
            next = nodes.len();
            nodes.push(node);
            end = start;
            continue;
        }
        end -= 1;
        let instruction = &body[end];
        let mut node = Node {
            successors: vec![next],
            ..Node::new(function)
        };
        if let FrameInstruction::Copy {
            src: Address::Frame(src),
            dst: Address::Frame(dst),
        }
        | FrameInstruction::Nonzero {
            src: Address::Frame(src),
            dst: Address::Frame(dst),
            ..
        } = instruction
        {
            node.copy = Some((src.index(), dst.index()));
        }
        if let FrameInstruction::AggregateCopy {
            src: AggregateRegion::Frame(src),
            dst: AggregateRegion::Frame(dst),
            cells,
        } = instruction
            && function.frame_aggregate(*src).unwrap().cells() == *cells
            && function.frame_aggregate(*dst).unwrap().cells() == *cells
        {
            // A whole copy transfers ownership when the source dies. Partial
            // copies must retain distinct storage for the untouched suffix.
            node.copy = Some((
                function.frame_slots() + src.index(),
                function.frame_slots() + dst.index(),
            ));
        }
        match instruction {
            FrameInstruction::Loop { condition, body } => {
                node.read(*condition);
                let header = nodes.len();
                nodes.push(node);
                let first = build_body(body, header, nodes, function);
                nodes[header].successors.push(first);
                next = header;
                continue;
            }
            FrameInstruction::Branch {
                condition,
                then_body,
                else_body,
            } => {
                // The backend owns the condition until the structured branch
                // finishes. Keep it separate from writes in either body.
                node.read(*condition);
                let exit = nodes.len();
                nodes.push(node);
                let then_entry = build_body(then_body, exit, nodes, function);
                let else_entry = build_body(else_body, exit, nodes, function);
                node = Node {
                    successors: vec![then_entry, else_entry],
                    ..Node::new(function)
                };
                node.read(*condition);
                node.write(*condition);
            }
            _ => effects::instruction(instruction, |effect| node.effect(effect, function)),
        }
        next = nodes.len();
        nodes.push(node);
    }
    next
}

fn terminator_node(
    terminator: &Terminator,
    entries: &HashMap<ContinuationId, usize>,
    function: &FunctionDescriptor,
) -> Node {
    let mut node = Node::new(function);
    effects::terminator(terminator, |effect| node.effect(effect, function));
    node.successors
        .extend(terminator.edges().map(|(target, _)| entries[&target]));
    node
}

fn liveness(nodes: &[Node]) -> Vec<Slots> {
    let mut predecessors = vec![Vec::new(); nodes.len()];
    for (index, node) in nodes.iter().enumerate() {
        for &successor in &node.successors {
            predecessors[successor].push(index);
        }
    }
    let mut live = vec![Slots::new(); nodes.len()];
    let mut pending: VecDeque<_> = (0..nodes.len()).rev().collect();
    let mut queued = vec![true; nodes.len()];
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let node = &nodes[index];
        let mut updated = node.uses.clone();
        for successor in &node.successors {
            updated.extend(live[*successor].difference(&node.defs).copied());
        }
        if updated != live[index] {
            live[index] = updated;
            for &predecessor in &predecessors[index] {
                if !queued[predecessor] {
                    queued[predecessor] = true;
                    pending.push_back(predecessor);
                }
            }
        }
    }
    live
}

fn edge(graph: &mut [Slots], left: usize, right: usize) {
    if left != right {
        graph[left].insert(right);
        graph[right].insert(left);
    }
}
fn clique(graph: &mut [Slots], slots: &Slots) {
    for &left in slots {
        for &right in slots.range(..left) {
            edge(graph, left, right);
        }
    }
}
fn color(graph: &[Slots], classes: &[Option<usize>], preferred: &[Vec<usize>]) -> Vec<usize> {
    let mut order: Vec<_> = (0..graph.len()).collect();
    order.sort_by_key(|&slot| (std::cmp::Reverse(graph[slot].len()), slot));
    let mut mapping = vec![None; graph.len()];
    let mut color_classes = Vec::new();
    for slot in order {
        let used: Slots = graph[slot]
            .iter()
            .filter_map(|&neighbor| mapping[neighbor])
            .collect();
        let color = preferred[slot]
            .iter()
            .filter_map(|&neighbor| mapping[neighbor])
            .find(|&color| color_classes[color] == classes[slot] && !used.contains(&color))
            .or_else(|| {
                color_classes
                    .iter()
                    .enumerate()
                    .find(|(color, class)| **class == classes[slot] && !used.contains(color))
                    .map(|(color, _)| color)
            })
            .unwrap_or_else(|| {
                color_classes.push(classes[slot]);
                color_classes.len() - 1
            });
        mapping[slot] = Some(color);
    }
    let mut mapping: Vec<_> = mapping
        .into_iter()
        .map(|color| color.expect("every slot was colored"))
        .collect();
    let mut scalar_colors = HashMap::new();
    for (slot, class) in classes.iter().enumerate() {
        if class.is_none() {
            let next = scalar_colors.len();
            mapping[slot] = *scalar_colors.entry(mapping[slot]).or_insert(next);
        }
    }
    mapping
}

/// Recognize complete straight-line aggregate initialization without expanding
/// liveness into one virtual register per payload cell.
fn full_initialization(
    body: &[FrameInstruction],
    end: usize,
    function: &FunctionDescriptor,
) -> Option<(usize, AggregateRegion)> {
    let FrameInstruction::Set {
        dst:
            Address::ArrayElement {
                array: AggregateRegion::Frame(id),
                index,
            },
        ..
    } = &body[end - 1]
    else {
        return None;
    };
    let cells = function.frame_aggregate(*id)?.cells();
    if *index + 1 != cells || end < cells {
        return None;
    }
    let start = end - cells;
    let region = AggregateRegion::Frame(*id);
    body[start..end].iter().enumerate().all(|(index, instruction)| {
        matches!(instruction, FrameInstruction::Set { dst: Address::ArrayElement { array, index: actual }, .. } if *array == region && *actual == index)
    }).then_some((start, region))
}

/// Scalar replacement can leave a contiguous field-copy sequence populating
/// an ABI aggregate. The old destination is dead at a complete overwrite;
/// treating each leaf as a partial write would keep every staging region live
/// back to function entry. Same-region reads retain sequential copy semantics.
fn full_field_copy(
    body: &[FrameInstruction],
    end: usize,
    function: &FunctionDescriptor,
) -> Option<(usize, AggregateRegion)> {
    let FrameInstruction::Copy {
        dst:
            Address::ArrayElement {
                array: AggregateRegion::Frame(id),
                index,
            },
        ..
    } = &body[end - 1]
    else {
        return None;
    };
    let cells = function.frame_aggregate(*id)?.cells();
    if cells == 0 || *index + 1 != cells || end < cells {
        return None;
    }
    let start = end - cells;
    let region = AggregateRegion::Frame(*id);
    body[start..end]
        .iter()
        .enumerate()
        .all(|(index, instruction)| {
            matches!(instruction, FrameInstruction::Copy {
            src,
            dst: Address::ArrayElement { array, index: actual },
        } if *array == region && *actual == index
            && !matches!(src, Address::ArrayElement { array, .. } if *array == region))
        })
        .then_some((start, region))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend::{lexer, lowering, macro_expansion, parser, semantic};
    use crate::{
        AbiConfig, ContinuationProgram, ContinuationRunOptions, run_continuations_with_io,
    };

    #[test]
    fn complete_field_copies_kill_old_payload_but_partial_copies_preserve_it() {
        let main = crate::FunctionId::new(0);
        let entry = ContinuationId::new(1).unwrap();
        let region = |n| AggregateRegion::Frame(FrameAggregateId::new(n));
        let field = |n, index| Address::ArrayElement {
            array: region(n),
            index,
        };
        let source = Address::Frame(FrameSlot::new(0));
        for cells in [2, 3] {
            let f = FunctionDescriptor::new_aggregates(
                main,
                vec![],
                1,
                (0..2)
                    .map(|n| FrameAggregateDescriptor::new(FrameAggregateId::new(n), 3))
                    .collect(),
                0,
                crate::ValueType::Void,
                entry,
            );
            let mut body = vec![FrameInstruction::Input { dst: source }];
            for (n, count) in [(0, 3), (1, cells)] {
                body.extend((0..count).map(|index| FrameInstruction::Copy {
                    src: source,
                    dst: field(n, index),
                }));
                body.push(FrameInstruction::Output { src: field(n, 2) });
            }
            let original = ContinuationProgram::new(
                main,
                vec![f.clone()],
                vec![Continuation::new(
                    entry,
                    main,
                    body.clone(),
                    Terminator::Halt,
                )],
            )
            .unwrap();
            assert!(full_field_copy(&body, 4, &f).is_some());
            let mut overlapping = body.clone();
            overlapping[2] = FrameInstruction::Copy {
                src: field(0, 0),
                dst: field(0, 1),
            };
            assert!(full_field_copy(&overlapping, 4, &f).is_none());
            let (f, nodes) = allocate(f, original.continuations().to_vec());
            assert_eq!(f.frame_aggregates().len(), if cells == 3 { 1 } else { 2 });
            let allocated = ContinuationProgram::new(main, vec![f], nodes).unwrap();
            let bf = crate::compile_continuations(&allocated).unwrap();
            for value in 0..=255u8 {
                let expected = execute(&original, &[value]);
                assert_eq!(execute(&allocated, &[value]), expected);
                assert_eq!(
                    bf_interpreter::run(bf.as_bytes(), &[value]).unwrap(),
                    expected
                );
            }
        }
    }

    fn lower(source: &str, inline: bool, reuse: bool) -> ContinuationProgram {
        let ast = parser::parse(lexer::lex(source).unwrap()).unwrap();
        let ast = macro_expansion::expand(ast).unwrap();
        let hir = semantic::analyze(&ast).unwrap();
        let original = lowering::lower_hir_unallocated(&hir).unwrap();
        let program = if inline {
            crate::cir::inline::inline_automatic(&original, Default::default())
                .unwrap()
                .0
        } else {
            original
        };
        let (program, _) = crate::optimize_continuations(&program).unwrap();
        crate::cir::pipeline::allocate(&program, reuse).unwrap()
    }

    fn execute(program: &ContinuationProgram, input: &[u8]) -> Vec<u8> {
        let mut input = input;
        let mut output = Vec::new();
        run_continuations_with_io(
            program,
            &mut input,
            &mut output,
            ContinuationRunOptions::default(),
            |_| {},
        )
        .unwrap();
        output
    }

    fn check(source: &str, input: &[u8], expected: &[u8]) {
        for inline in [false, true] {
            let original = lower(source, inline, false);
            let allocated = lower(source, inline, true);
            assert_eq!(execute(&original, input), expected);
            assert_eq!(execute(&allocated, input), expected);
            {
                let chunk_cells = 16;
                let bf = crate::lower_continuations_with_config(
                    &allocated,
                    AbiConfig::new(chunk_cells).unwrap(),
                )
                .unwrap()
                .to_source();
                assert_eq!(
                    bf_interpreter::run(bf.as_bytes(), input).unwrap(),
                    expected,
                    "inline={inline}, D={chunk_cells}"
                );
            }
        }
    }

    #[test]
    fn reuses_dead_locals_and_temporaries_without_growing_with_statement_count() {
        let mut source = String::from("void main() {");
        for index in 0..100 {
            source.push_str(&format!("{{ cell value = {}; output(value + 1); }}", index));
        }
        source.push('}');
        let original = lower(&source, false, false);
        let allocated = lower(&source, false, true);
        assert!(original.functions()[0].frame_slots() >= 300);
        assert!(allocated.functions()[0].frame_slots() <= 4);
        assert_eq!(execute(&allocated, b""), (1..=100).collect::<Vec<_>>());
    }

    #[test]
    fn loop_back_edges_and_values_live_across_calls_remain_distinct() {
        check(
            r"
            cell recurse(cell n) {
                if (n == 0) { return 1; }
                cell saved = n;
                return recurse(n - 1) + saved;
            }
            void main() {
                cell n = 3;
                cell total;
                while (n) {
                    cell saved = n + 10;
                    total += recurse(n);
                    output(saved);
                    n -= 1;
                }
                output(total);
            }
        ",
            b"",
            &[13, 12, 11, 13],
        );
    }

    #[test]
    fn short_circuit_and_structured_arithmetic_preserve_live_values() {
        check(
            r"
            cell count;
            cell tick() { count += 1; return 1; }
            void main() {
                cell a = input();
                cell b = input();
                output(a < b);
                output(a == b);
                output((a && tick()) || tick());
                output(count);
                output(a); output(b);
            }
        ",
            &[3, 5],
            &[1, 0, 1, 1, 3, 5],
        );
    }

    #[test]
    fn aggregate_reuse_preserves_partial_stores_snapshots_and_portal_offsets() {
        check(
            r"
            struct Pair { cell a; cell b; }
            Pair[3] values;
            cell index;
            cell next() { index += 1; return index; }
            Pair change(Pair value) { value.a += 1; return value; }
            void emit(Pair first, Pair second) {
                output(first.a); output(first.b); output(second.a); output(second.b);
            }
            void main() {
                Pair original; original.a = 10; original.b = 20;
                values[next()] = change(original);
                Pair copy = values[index];
                copy.b += 1;
                emit(copy, change(copy));
                output(original.a); output(original.b);
            }
        ",
            b"",
            &[11, 21, 12, 21, 10, 20],
        );
    }

    #[test]
    fn whole_initializations_allow_aggregate_reuse_but_partial_writes_do_not_kill() {
        // Dynamic reads retain the full regions through dead-storage cleanup.
        let source = r"
            void main() {
                { cell[3] a; a[1] = 7; output(a[input()]); }
                { cell[3] b; output(b[input()]); b[2] = 8; output(b[input()]); }
                { cell[3] c; c[0] = 9; output(c[input()]); }
            }
        ";
        let original = lower(source, false, false);
        let allocated = lower(source, false, true);
        assert_eq!(original.functions()[0].frame_aggregates().len(), 3);
        assert_eq!(allocated.functions()[0].frame_aggregates().len(), 1);
        check(source, &[1, 1, 2, 0], &[7, 0, 8, 9]);
    }

    #[test]
    fn whole_copy_coalesces_but_partial_copies_and_independent_writes_do_not() {
        let main = crate::FunctionId::new(0);
        let entry = ContinuationId::new(1).unwrap();
        let region = |n| AggregateRegion::Frame(FrameAggregateId::new(n));
        let cell = |n, index| Address::ArrayElement {
            array: region(n),
            index,
        };
        for (cells, independent_write, regions) in [(3, false, 1), (2, false, 2), (3, true, 2)] {
            let f = FunctionDescriptor::new_aggregates(
                main,
                vec![],
                0,
                (0..2)
                    .map(|n| FrameAggregateDescriptor::new(FrameAggregateId::new(n), 3))
                    .collect(),
                0,
                crate::ValueType::Void,
                entry,
            );
            let mut body = vec![
                FrameInstruction::Set {
                    dst: cell(0, 0),
                    value: 17,
                },
                FrameInstruction::Set {
                    dst: cell(0, 1),
                    value: 18,
                },
                FrameInstruction::Set {
                    dst: cell(0, 2),
                    value: 19,
                },
                FrameInstruction::AggregateCopy {
                    src: region(0),
                    dst: region(1),
                    cells,
                },
            ];
            if independent_write {
                body.extend([
                    FrameInstruction::Set {
                        dst: cell(0, 0),
                        value: 77,
                    },
                    FrameInstruction::Output { src: cell(0, 0) },
                ]);
            }
            body.push(FrameInstruction::Output { src: cell(1, 0) });
            body.push(FrameInstruction::Output { src: cell(1, 2) });
            let original = ContinuationProgram::new(
                main,
                vec![f.clone()],
                vec![Continuation::new(entry, main, body, Terminator::Halt)],
            )
            .unwrap();
            let (f, cs) = allocate(f, original.continuations().to_vec());
            assert_eq!(f.frame_aggregates().len(), regions);
            let allocated = ContinuationProgram::new(main, vec![f], cs).unwrap();
            let expected = execute(&original, b"");
            assert_eq!(execute(&allocated, b""), expected);
            assert_eq!(
                bf_interpreter::run(
                    crate::compile_continuations(&allocated).unwrap().as_bytes(),
                    b""
                )
                .unwrap(),
                expected
            );
        }
    }

    #[test]
    fn side_effecting_arguments_are_evaluated_once_during_inline() {
        let source = r"
            cell counter;
            cell next() { counter += 1; return counter; }
            void emit(cell first, cell second) {
                cell local;
                cell[2] array;
                output(first); output(second); output(local); output(array[1]);
                local = 9; array[1] = 9;
            }
            void main() {
                { cell[2] available; output(available[0]); }
                cell first = 2;
                while (first) { emit(next(), next()); first -= 1; }
            }
        ";
        assert_eq!(lower(source, false, true).functions().len(), 3);
        // Affine cleanup can also make next() fit the global caller's frame.
        // The side-effect/order assertion below remains exact.
        assert!(lower(source, true, true).functions().len() <= 2);
        check(source, b"", &[0, 1, 2, 0, 0, 3, 4, 0, 0]);
    }

    #[test]
    fn global_free_inline_may_grow_caller_storage() {
        // Keep the payload live so this exercises inline frame growth.
        let source = r"
            void large() { cell[100] scratch; cell i=input(); scratch[i] = 7; output(scratch[i]); }
            void main() { large(); }
        ";
        let program = lower(source, true, true);
        assert_eq!(program.functions().len(), 1);
        assert!(
            program
                .function(program.main())
                .unwrap()
                .frame_aggregates()
                .iter()
                .any(|aggregate| aggregate.cells() == 100)
        );
        check(source, b"", &[7]);
    }

    #[test]
    fn global_using_callers_still_reject_frame_growth() {
        // Keep the payload live so cleanup cannot avoid the frame-growth limit.
        let source = r"
            cell global;
            void large() { cell[100] scratch; cell i=input(); scratch[i] = 7; output(scratch[i]); }
            void main() { large(); global = 1; output(global); }
        ";
        let program = lower(source, true, true);
        assert_eq!(program.functions().len(), 2);
        assert!(
            program
                .function(program.main())
                .unwrap()
                .frame_aggregates()
                .is_empty()
        );
        check(source, b"", &[7, 1]);
    }

    #[test]
    fn recursive_functions_remain_calls_and_early_returns_inline() {
        let source = r"
            void recursive(cell n) { if (n) { recursive(n - 1); } }
            void early(cell n) { if (n) { return; } output(1); }
            void main() { recursive(2); early(1); output(2); }
        ";
        assert_eq!(lower(source, true, true).functions().len(), 2);
        check(source, b"", &[2]);
    }
}
