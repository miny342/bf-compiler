//! May-be-nonzero local cells at ordinary function exits.
//!
//! Fresh activations are zero except arguments. Joins union dirty cells, and
//! loop headers include their backedges. The result is used only for original
//! CIR functions, never the private portal mailboxes introduced by lowering.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::cir::effects::{self, Effect};
use crate::cir::operands::{map_body, map_terminator};
use crate::{
    Address, AggregateRegion, ContinuationId, ContinuationProgram, FrameInstruction as I,
    FrameSlot, FunctionDescriptor, FunctionId, ParameterLocation as P, Terminator,
    ValueOperand as V,
};

type Cells = HashSet<Address>;

#[derive(Default)]
pub(super) struct Plan {
    returns: HashMap<ContinuationId, ReturnProof>,
}

struct ReturnProof {
    function: FunctionId,
    cells: Cells,
    // If return emission omits a trailing copy, prove the state before it.
    // Use that proof only while private lowering leaves the body unchanged.
    exact_body: Option<Vec<I>>,
}

fn universe(f: &FunctionDescriptor, nodes: &[&crate::Continuation]) -> Cells {
    let mut cells: Cells = (0..f.frame_slots())
        .map(|i| Address::Frame(FrameSlot::new(i)))
        .collect();
    for a in f.frame_aggregates().iter().filter(|a| a.cells() <= 256) {
        cells.extend((0..a.cells()).map(|index| Address::ArrayElement {
            array: AggregateRegion::Frame(a.id()),
            index,
        }));
    }
    let mut record = |a: &mut Address| {
        if matches!(
            a,
            Address::Frame(_)
                | Address::ArrayElement {
                    array: AggregateRegion::Frame(_),
                    ..
                }
        ) {
            cells.insert(*a);
        }
    };
    for c in nodes {
        map_body(&mut c.body().to_vec(), &mut record);
        map_terminator(&mut c.terminator().clone(), &mut record);
    }
    cells
}

fn zero(address: Address, dirty: &Cells, cells: &Cells) -> bool {
    cells.contains(&address) && !dirty.contains(&address)
}

fn write(address: Address, is_zero: bool, dirty: &mut Cells, cells: &Cells) {
    if cells.contains(&address) {
        if is_zero {
            dirty.remove(&address);
        } else {
            dirty.insert(address);
        }
    }
}

fn contains(value: V, address: Address) -> bool {
    match value {
        V::Cell(a) => a == address,
        V::Array(region) => {
            matches!(address, Address::ArrayElement { array, .. } if array == region)
        }
        V::Aggregate {
            region,
            offset,
            cells,
        } => {
            matches!(address, Address::ArrayElement { array, index } if array == region && index >= offset && index - offset < cells)
        }
    }
}

fn effect(effect: Effect, dirty: &mut Cells, cells: &Cells) {
    let written = match effect {
        Effect::Write(V::Cell(a)) | Effect::Clobber(a) => {
            write(a, false, dirty, cells);
            return;
        }
        Effect::Write(value) => value,
        Effect::MayWrite(region) => V::Array(region),
        Effect::Read(_) | Effect::CallResult(_) => return,
    };
    dirty.extend(cells.iter().filter(|&&a| contains(written, a)).copied());
}

fn body(ops: &[I], mut dirty: Cells, cells: &Cells) -> Cells {
    for op in ops {
        match op {
            I::Set { dst, value } => write(*dst, *value == 0, &mut dirty, cells),
            I::AddConst { value: 0, .. } => {}
            I::Copy { src, dst } => write(*dst, zero(*src, &dirty, cells), &mut dirty, cells),
            I::Nonzero {
                src,
                dst,
                adjustment,
                true_value,
                false_value,
            } => {
                let z = if zero(*src, &dirty, cells) {
                    if *adjustment == 0 {
                        *false_value == 0
                    } else {
                        *true_value == 0
                    }
                } else {
                    *true_value == 0 && *false_value == 0
                };
                write(*dst, z, &mut dirty, cells);
            }
            I::Transfer { src, targets } => {
                if !zero(*src, &dirty, cells) {
                    for t in targets.iter().filter(|t| t.factor != 0) {
                        write(t.dst, false, &mut dirty, cells);
                    }
                }
                write(*src, true, &mut dirty, cells);
            }
            I::AggregateCopy {
                src,
                dst,
                cells: count,
            } => {
                let copied: Vec<_> = cells
                    .iter()
                    .filter_map(|&a| match a {
                        Address::ArrayElement { array, index }
                            if array == *dst && index < *count =>
                        {
                            Some((
                                a,
                                zero(Address::ArrayElement { array: *src, index }, &dirty, cells),
                            ))
                        }
                        _ => None,
                    })
                    .collect();
                for (a, z) in copied {
                    write(a, z, &mut dirty, cells);
                }
            }
            I::Branch {
                condition,
                then_body,
                else_body,
            } => {
                let was_zero = zero(*condition, &dirty, cells);
                write(*condition, true, &mut dirty, cells);
                let mut next = body(else_body, dirty.clone(), cells);
                if !was_zero {
                    next.extend(body(then_body, dirty, cells));
                }
                write(*condition, true, &mut next, cells);
                dirty = next;
            }
            I::Loop {
                condition,
                body: inner,
            } => {
                if !zero(*condition, &dirty, cells) {
                    let initial = dirty;
                    let mut header = initial.clone();
                    loop {
                        let mut next = body(inner, header.clone(), cells);
                        next.extend(initial.iter().copied());
                        if next == header {
                            break;
                        }
                        header = next;
                    }
                    dirty = header;
                }
                write(*condition, true, &mut dirty, cells);
            }
            _ => effects::instruction(op, |e| effect(e, &mut dirty, cells)),
        }
    }
    dirty
}

impl Plan {
    pub(super) fn new(program: &ContinuationProgram) -> Self {
        let mut result = Self::default();
        for f in program.functions() {
            let nodes: Vec<_> = program
                .continuations()
                .iter()
                .filter(|c| c.function() == f.id())
                .collect();
            if !nodes
                .iter()
                .any(|c| matches!(c.terminator(), Terminator::Return { .. }))
            {
                continue;
            }
            let cells = universe(f, &nodes);
            let indices: HashMap<_, _> =
                nodes.iter().enumerate().map(|(i, c)| (c.id(), i)).collect();
            let mut initial = Cells::new();
            for p in f.parameter_locations() {
                let value = match *p {
                    P::Cell(s) => V::Cell(Address::Frame(s)),
                    P::AggregateElement { aggregate, index } => V::Cell(Address::ArrayElement {
                        array: AggregateRegion::Frame(aggregate),
                        index,
                    }),
                    P::Array(a) | P::Aggregate(a) => V::Array(AggregateRegion::Frame(a)),
                };
                effect(Effect::Write(value), &mut initial, &cells);
            }
            let mut entries = vec![None; nodes.len()];
            entries[indices[&f.entry()]] = Some(initial);
            let mut pending = VecDeque::from([indices[&f.entry()]]);
            while let Some(i) = pending.pop_front() {
                let c = nodes[i];
                let mut state = body(c.body(), entries[i].as_ref().unwrap().clone(), &cells);
                effects::terminator(c.terminator(), |e| effect(e, &mut state, &cells));
                for (target, _) in c.terminator().edges() {
                    let next = indices[&target];
                    if let Some(entry) = &mut entries[next] {
                        let old_len = entry.len();
                        entry.extend(state.iter().copied());
                        if old_len != entry.len() {
                            pending.push_back(next);
                        }
                    } else {
                        entries[next] = Some(state.clone());
                        pending.push_back(next);
                    }
                }
            }
            for (i, c) in nodes.iter().enumerate() {
                if !matches!(c.terminator(), Terminator::Return { .. }) {
                    continue;
                }
                if let Some(entry) = entries[i].take() {
                    let immediate = super::control::immediate_return_source(c);
                    let end = immediate.map_or(c.body().len(), |(end, _)| end);
                    let dirty = body(&c.body()[..end], entry, &cells);
                    result.returns.insert(
                        c.id(),
                        ReturnProof {
                            function: f.id(),
                            cells: cells.difference(&dirty).copied().collect(),
                            exact_body: immediate.map(|_| c.body().to_vec()),
                        },
                    );
                }
            }
        }
        result
    }

    pub(super) fn usable(&self, c: &crate::Continuation, omitted_copy: bool) -> bool {
        self.returns.get(&c.id()).is_some_and(|proof| {
            proof.function == c.function()
                && match (&proof.exact_body, omitted_copy) {
                    (Some(original), true) => original == c.body(),
                    (None, false) => true,
                    _ => false,
                }
        })
    }

    pub(super) fn offsets(
        &self,
        id: ContinuationId,
        function: FunctionId,
        frame: &crate::backend::frame_layout::FrameLayout,
    ) -> std::collections::BTreeSet<isize> {
        self.returns
            .get(&id)
            .filter(|proof| proof.function == function)
            .into_iter()
            .flat_map(|proof| &proof.cells)
            .filter_map(|a| match *a {
                Address::Frame(s) => Some(frame.frame_offset(s)),
                Address::ArrayElement {
                    array: AggregateRegion::Frame(a),
                    index,
                } => frame.aggregate_element_offset(a, index).ok(),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Continuation, FrameAggregateDescriptor, FrameAggregateId, FunctionId, ValueType};
    fn s(i: usize) -> Address {
        Address::Frame(FrameSlot::new(i))
    }
    fn a(i: usize) -> Address {
        Address::ArrayElement {
            array: AggregateRegion::Frame(FrameAggregateId::new(0)),
            index: i,
        }
    }
    fn id(i: u16) -> ContinuationId {
        ContinuationId::new(i).unwrap()
    }
    fn fixture(ops: Vec<I>) -> ContinuationProgram {
        let main = FunctionId::new(0);
        let leaf = FunctionId::new(1);
        ContinuationProgram::new(
            main,
            vec![
                FunctionDescriptor::new(main, vec![], 1, ValueType::Void, id(1)),
                FunctionDescriptor::new_aggregates(
                    leaf,
                    vec![P::Cell(FrameSlot::new(0))],
                    6,
                    vec![FrameAggregateDescriptor::new(FrameAggregateId::new(0), 3)],
                    0,
                    ValueType::Void,
                    id(4),
                ),
            ],
            vec![
                Continuation::new(
                    id(1),
                    main,
                    vec![I::Input { dst: s(0) }],
                    Terminator::Call {
                        callee: leaf,
                        arguments: vec![V::Cell(s(0))],
                        return_to: id(2),
                    },
                ),
                Continuation::new(
                    id(2),
                    main,
                    vec![I::Set {
                        dst: s(0),
                        value: 0,
                    }],
                    Terminator::Call {
                        callee: leaf,
                        arguments: vec![V::Cell(s(0))],
                        return_to: id(3),
                    },
                ),
                Continuation::new(id(3), main, vec![], Terminator::Halt),
                Continuation::new(id(4), leaf, ops, Terminator::Return { value: None }),
            ],
        )
        .unwrap()
    }

    #[test]
    fn loop_backedges_join_dirty_cells_before_exit_proofs() {
        let p = fixture(vec![I::Loop {
            condition: s(0),
            body: vec![
                I::Copy {
                    src: s(4),
                    dst: s(2),
                },
                I::Set {
                    dst: s(4),
                    value: 1,
                },
                I::AddConst {
                    dst: s(0),
                    value: 255,
                },
            ],
        }]);
        let plan = Plan::new(&p);
        let z = &plan.returns[&id(4)].cells;
        assert!(z.contains(&s(0)));
        assert!(!z.contains(&s(2))); // Second iteration copies a nonzero value.
        assert!(!z.contains(&s(4)));
        assert!(z.contains(&a(2)));
    }

    #[test]
    fn dirty_cells_are_cleared_before_repeated_frame_reuse() {
        let p = fixture(vec![
            I::Output { src: s(1) },
            I::Output { src: s(2) },
            I::Output { src: a(0) },
            I::Output { src: a(2) },
            I::Copy {
                src: s(0),
                dst: s(1),
            },
            I::Transfer {
                src: s(0),
                targets: vec![crate::FrameTransferTarget {
                    dst: s(2),
                    factor: 1,
                }],
            },
            I::Set {
                dst: a(2),
                value: 1,
            },
            I::Branch {
                condition: s(1),
                then_body: vec![I::Set {
                    dst: a(0),
                    value: 9,
                }],
                else_body: vec![I::Set {
                    dst: a(0),
                    value: 0,
                }],
            },
            I::Set {
                dst: a(2),
                value: 0,
            },
        ]);
        let plan = Plan::new(&p);
        let z = &plan.returns[&id(4)].cells;
        for a in [s(0), s(1), a(1), a(2)] {
            assert!(z.contains(&a));
        }
        for a in [s(2), a(0)] {
            assert!(!z.contains(&a));
        }
        for extra in [false, true] {
            let bf = crate::lower_continuations_with_codegen_options(
                &p,
                crate::AbiCodegenOptions {
                    static_frames: false,
                    region_emission: false,
                    nibble_transfer: extra,
                    inplace_compare: extra,
                    anchor_bank: extra,
                    ..Default::default()
                },
            )
            .unwrap();
            let source = crate::optimize_bf(&bf).to_source();
            for v in 0..=255u8 {
                assert_eq!(
                    bf_interpreter::run(source.as_bytes(), &[v]).unwrap(),
                    vec![0; 8]
                );
            }
        }
    }

    #[test]
    fn omitted_return_copy_does_not_prove_its_old_destination_zero() {
        let p = fixture(vec![
            I::Output { src: s(1) },
            I::Input { dst: s(1) },
            I::Set {
                dst: s(2),
                value: 0,
            },
            I::Copy {
                src: s(2),
                dst: s(1),
            },
        ]);
        let mut functions = p.functions().to_vec();
        let f = &functions[1];
        functions[1] = FunctionDescriptor::new_aggregates(
            f.id(),
            f.parameter_locations().to_vec(),
            f.frame_slots(),
            f.frame_aggregates().to_vec(),
            f.outbox_cells(),
            ValueType::Cell,
            f.entry(),
        );
        let mut nodes = p.continuations().to_vec();
        let c = &nodes[3];
        nodes[3] = Continuation::new(
            c.id(),
            c.function(),
            c.body().to_vec(),
            Terminator::Return {
                value: Some(V::Cell(s(1))),
            },
        );
        let p = ContinuationProgram::new(p.main(), functions, nodes).unwrap();
        let plan = Plan::new(&p);
        assert!(plan.usable(&p.continuations()[3], true));
        assert!(!plan.returns[&id(4)].cells.contains(&s(1)));
        assert!(!plan.usable(&p.continuations()[3], false));
        let c = &p.continuations()[3];
        let mut changed = c.body().to_vec();
        changed.insert(
            0,
            I::Set {
                dst: s(5),
                value: 9,
            },
        );
        let changed = Continuation::new(c.id(), c.function(), changed, c.terminator().clone());
        assert!(!plan.usable(&changed, true));
        let bf = crate::lower_continuations_with_codegen_options(
            &p,
            crate::AbiCodegenOptions {
                static_frames: false,
                region_emission: false,
                ..Default::default()
            },
        )
        .unwrap();
        let source = crate::optimize_bf(&bf).to_source();
        for v in 0..=255u8 {
            assert_eq!(
                bf_interpreter::run(source.as_bytes(), &[1, v, 0]).unwrap(),
                [0, 0]
            );
        }
    }

    #[test]
    fn continuation_joins_keep_writes_from_either_arm_dirty() {
        let p = fixture(vec![]);
        let leaf = FunctionId::new(1);
        let mut nodes = p.continuations()[..3].to_vec();
        nodes.extend([
            Continuation::new(
                id(4),
                leaf,
                vec![I::Output { src: s(2) }],
                Terminator::Branch {
                    condition: s(0),
                    then_target: id(5),
                    else_target: id(6),
                },
            ),
            Continuation::new(
                id(5),
                leaf,
                vec![I::Set {
                    dst: s(2),
                    value: 8,
                }],
                Terminator::Goto { target: id(7) },
            ),
            Continuation::new(id(6), leaf, vec![], Terminator::Goto { target: id(7) }),
            Continuation::new(id(7), leaf, vec![], Terminator::Return { value: None }),
        ]);
        let p = ContinuationProgram::new(p.main(), p.functions().to_vec(), nodes).unwrap();
        assert!(!Plan::new(&p).returns[&id(7)].cells.contains(&s(2)));
        let bf = crate::lower_continuations_with_codegen_options(
            &p,
            crate::AbiCodegenOptions {
                static_frames: false,
                region_emission: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            bf_interpreter::run(crate::optimize_bf(&bf).to_source().as_bytes(), &[1]).unwrap(),
            [0, 0]
        );
    }

    #[test]
    fn recursive_calls_keep_parent_values_and_reused_locals() {
        let p = crate::lower_source_with_options(
            "void f(cell n){cell keep=input();cell z;output(z);if(n){f(n-1);}output(keep);}void main(){f(2);f(1);}",
            crate::ContinuationOptimizationOptions { inline_functions: false, ..Default::default() },
        ).unwrap().0;
        for extra in [false, true] {
            let bf = crate::lower_continuations_with_codegen_options(
                &p,
                crate::AbiCodegenOptions {
                    static_frames: false,
                    region_emission: false,
                    nibble_transfer: extra,
                    inplace_compare: extra,
                    anchor_bank: extra,
                    ..Default::default()
                },
            )
            .unwrap();
            let source = crate::optimize_bf(&bf).to_source();
            assert_eq!(
                bf_interpreter::run(source.as_bytes(), &[255, 128, 1, 42, 0]).unwrap(),
                [0, 0, 0, 1, 128, 255, 0, 0, 0, 42]
            );
        }
    }
}
