//! Backend-only global packing. Static operands and dynamic requests use the
//! same logical slices; source/CIR identities and the public IR stay unchanged.
use super::*;
use crate::GlobalDescriptor;

const LIMIT: usize = 1 << 24;

#[derive(Clone, Copy)]
struct Slice {
    pool: GlobalId,
    base: usize,
    cells: usize,
}

pub(super) fn lower(
    original: &ContinuationProgram,
    bounds_checks: bool,
) -> Result<ContinuationProgram, AbiCodegenError> {
    let lifetime = lifetime::Plan::new(original);
    let mut globals = original
        .globals()
        .iter()
        .filter(|g| matches!(g.value_type(), ValueType::Cell))
        .cloned()
        .collect::<Vec<_>>();
    let mut next = original
        .globals()
        .iter()
        .map(|g| g.id().index())
        .max()
        .unwrap_or(0)
        + 1;
    let mut pools = vec![(GlobalId::new(next), 0usize)];
    next += 1;
    let mut slices = HashMap::new();
    // A compact pool precedes fixed contexts. Heap pools remain independently
    // addressable when their combined capacity exceeds the 24-bit index space.
    let mut pending = Vec::new();
    let compact_limit = 65_536usize.saturating_sub(globals.len());
    for g in original.globals() {
        let cells = match g.value_type() {
            ValueType::Array(n) | ValueType::Aggregate { cells: n } => n,
            _ => continue,
        };
        if cells == 0 {
            globals.push(*g);
            continue;
        }
        let align = cells.next_power_of_two().min(256);
        let base = pools[0].1.next_multiple_of(align);
        if base + cells <= compact_limit {
            slices.insert(
                g.id(),
                Slice {
                    pool: pools[0].0,
                    base,
                    cells,
                },
            );
            pools[0].1 = base + cells;
        } else {
            pending.push((g.id(), cells));
        }
    }
    if !pending.is_empty() {
        pools.push((GlobalId::new(next), 0));
        next += 1;
    }
    for (id, cells) in pending {
        let mut pool = pools.len() - 1;
        let mut base = pools[pool].1.next_multiple_of(256);
        if base.checked_add(cells).is_none_or(|n| n > LIMIT) {
            pools.push((GlobalId::new(next), 0));
            next += 1;
            pool += 1;
            base = 0;
        }
        slices.insert(
            id,
            Slice {
                pool: pools[pool].0,
                base,
                cells,
            },
        );
        pools[pool].1 = base + cells;
    }
    for (id, cells) in pools {
        if cells > 0 {
            globals.push(GlobalDescriptor::aggregate(id, cells));
        }
    }
    let mut used = original
        .continuations()
        .iter()
        .map(|c| c.id().get())
        .collect::<HashSet<_>>();
    let mut functions = original.functions().to_vec();
    // Scratch belongs to the function, but requests do not overlap. Reuse one
    // small reservation for all sites rather than growing with call-site count.
    let scratch = functions
        .iter()
        .map(|f| (f.id(), f.frame_slots()))
        .collect::<HashMap<_, _>>();
    let mut required_slots = HashMap::new();
    let mut continuations = Vec::new();
    for c in original.continuations() {
        let mut body = Vec::new();
        let mut body_sources = Vec::new();
        for (i, instruction) in c.body().iter().enumerate() {
            let mapped = map_body(std::slice::from_ref(instruction), &slices);
            body_sources.extend(std::iter::repeat_n(c.body_sources()[i], mapped.len()));
            body.extend(mapped);
        }
        let original = |body, term| {
            Continuation::new(c.id(), c.function(), body, term)
                .with_source_spans(body_sources.clone(), c.terminator_source())
        };
        let mut term = map_term(c.terminator().clone(), &slices);
        let Some(request) = Request::of(c.terminator()) else {
            continuations.push(original(body, term));
            continue;
        };
        let Some(&slice) = slices.get(&request.region) else {
            continuations.push(original(body, term));
            continue;
        };
        let start = scratch[&c.function()];
        let required = required_slots.entry(c.function()).or_insert(start);
        let mut observe = |address: &mut Address| {
            if let Address::Frame(slot) = address {
                *required = (*required).max(slot.index() + 1);
            }
        };
        let temp = |i| Address::Frame(FrameSlot::new(start + i));
        let advance_offset = request.advance > 0
            && request
                .index
                .into_iter()
                .flatten()
                .any(|address| !lifetime.terminal_dead(c.id(), address));
        let mut index = [temp(0), temp(1), temp(2)];
        // The scalar array CIR permits index==operand; wide CIR requires a
        // frame-owned offset disjoint from scalar inputs/outputs. Preserve
        // that invariant even when the call setup could handle the alias.
        let scalar_operand = match term {
            Terminator::ArrayLoad { destination, .. }
            | Terminator::AggregateLoad {
                destination: ValueOperand::Cell(destination),
                ..
            }
            | Terminator::AggregateExchange { destination, .. } => Some(destination),
            Terminator::ArrayStore { value, .. }
            | Terminator::AggregateStore {
                source: ValueOperand::Cell(value),
                ..
            } => Some(value),
            _ => None,
        };
        for (byte, src) in request.index.into_iter().enumerate() {
            let src = src.map(|src| map_address(src, &slices));
            // Call setup already snapshots the indices into callee parameters.
            // Bypass a private snapshot when no pool-base addition (including
            // carries from lower bytes) can change this byte. A live original
            // word offset still needs separate storage: the private portal's
            // resume must not advance it in addition to our own resume.
            let unchanged = slice.base & ((1usize << ((byte + 1) * 8)) - 1) == 0;
            if !advance_offset
                && unchanged
                && let Some(src) = src
                && Some(src) != scalar_operand
                && matches!(
                    src,
                    Address::Frame(_)
                        | Address::ArrayElement {
                            array: AggregateRegion::Frame(_),
                            ..
                        }
                )
            {
                index[byte] = src;
            } else {
                body.push(match src {
                    Some(src) => FrameInstruction::Copy {
                        src,
                        dst: index[byte],
                    },
                    None => FrameInstruction::Set {
                        dst: index[byte],
                        value: 0,
                    },
                });
            }
        }
        // Check the original slice before adding the pool base. Unchecked
        // emission instead assumes that the whole requested span is valid.
        let maximum = slice.cells.checked_sub(request.width);
        let check = maximum.filter(|_| bounds_checks).and_then(|maximum| {
            range_check(index, request.index.map(|a| a.is_some()), maximum, start, 2)
        });
        let valid = !bounds_checks || (maximum.is_some() && check.is_none());
        if let Some(check) = check {
            body.extend(check);
        } else if bounds_checks && maximum.is_none() {
            body.push(FrameInstruction::Set {
                dst: temp(3),
                value: 0,
            });
        }
        // Preserve the offset mutation specified by aggregate CIR, including
        // destination/offset aliasing: advance the original cells after output.
        let resume = if advance_offset {
            allocate_hidden_id(&mut used)?
        } else {
            request.return_to
        };
        if advance_offset {
            let mapped = request.index.map(|a| a.map(|a| map_address(a, &slices)));
            let mut advance = Vec::new();
            for _ in 0..request.advance {
                increment(
                    &mut advance,
                    &mapped.iter().flatten().copied().collect::<Vec<_>>(),
                    temp(4),
                );
            }
            crate::cir::operands::map_body(&mut advance, &mut observe);
            continuations.push(Continuation::new(
                resume,
                c.function(),
                advance,
                Terminator::Goto {
                    target: request.return_to,
                },
            ));
        }
        let mut prepare = Vec::new();
        for byte in 0..3 {
            let value = ((slice.base >> (byte * 8)) & 255) as u8;
            if value == 0 {
                continue;
            }
            prepare.push(FrameInstruction::AddConst {
                dst: index[byte],
                value,
            });
            if byte < 2 {
                let mut carry = Vec::new();
                increment(&mut carry, &index[byte + 1..], temp(4));
                prepare.extend([
                    FrameInstruction::Copy {
                        src: index[byte],
                        dst: temp(4),
                    },
                    FrameInstruction::Set {
                        dst: temp(5),
                        value,
                    },
                    FrameInstruction::Compare {
                        left: temp(4),
                        right: temp(5),
                        dst: temp(4),
                        true_value: 1,
                        false_value: 0,
                    },
                    FrameInstruction::Branch {
                        condition: temp(4),
                        then_body: carry,
                        else_body: vec![],
                    },
                ]);
            }
        }
        term = request.pooled(
            term,
            slice.pool,
            LogicalOffset::wide(index[0], index[1], index[2]),
            resume,
        );
        // Most requests forward some or all original index bytes. Reserve
        // only scratch actually named by generated code, retaining original
        // slot numbers and sharing the maximum across requests in a function.
        crate::cir::operands::map_body(&mut body, &mut observe);
        crate::cir::operands::map_body(&mut prepare, &mut observe);
        crate::cir::operands::map_terminator(&mut term, &mut observe);
        if !valid {
            observe(&mut temp(3)); // Condition for the generated validity branch.
        }
        if valid {
            body.extend(prepare);
            continuations.push(original(body, term));
        } else {
            let yes = allocate_hidden_id(&mut used)?;
            let no = allocate_hidden_id(&mut used)?;
            continuations.push(original(
                body,
                Terminator::Branch {
                    condition: temp(3),
                    then_target: yes,
                    else_target: no,
                },
            ));
            continuations.push(Continuation::new(yes, c.function(), prepare, term));
            let invalid = request
                .output
                .map(|v| map_operand(v, &slices))
                .into_iter()
                .flat_map(|v| {
                    (0..request.width).map(move |i| FrameInstruction::Set {
                        dst: element(v, i),
                        value: 0,
                    })
                })
                .collect();
            continuations.push(Continuation::new(
                no,
                c.function(),
                invalid,
                Terminator::Goto { target: resume },
            ));
        }
    }
    for f in &mut functions {
        if let Some(&slots) = required_slots.get(&f.id()) {
            *f = f.clone().with_frame_slots(slots);
        }
    }
    ContinuationProgram::new_with_globals(original.main(), globals, functions, continuations)
        .map(|p| p.with_source_files(original.source_files().to_vec()))
        .map_err(AbiCodegenError::GlobalPoolValidation)
}

/// Lexicographic <= against a constant. None means every representable input
/// is valid. Test the most significant byte first so a strict comparison can
/// stop without decomposing the lower bytes. The original index is preserved.
fn range_check(
    index: [Address; 3],
    present: [bool; 3],
    maximum: usize,
    start: usize,
    byte: usize,
) -> Option<Vec<FrameInstruction>> {
    use FrameInstruction as I;
    let temp = |i| Address::Frame(FrameSlot::new(start + i));
    let yes = || {
        vec![I::Set {
            dst: temp(3),
            value: 1,
        }]
    };
    let no = || {
        vec![I::Set {
            dst: temp(3),
            value: 0,
        }]
    };
    let bound = ((maximum >> (byte * 8)) & 255) as u8;
    let lower = || {
        if byte == 0 {
            None
        } else {
            range_check(index, present, maximum, start, byte - 1)
        }
    };
    if !present[byte] {
        return if bound == 0 { lower() } else { None };
    }
    let lower = lower();
    if bound == 255 && lower.is_none() {
        return None;
    }
    let last_comparison = lower.is_none();
    let equal = lower.unwrap_or_else(yes);
    let mut body = vec![I::Copy {
        src: index[byte],
        dst: temp(4),
    }];
    if bound == 0 {
        body.push(I::Branch {
            condition: temp(4),
            then_body: no(),
            else_body: equal,
        });
    } else if last_comparison && bound <= 31 {
        // With no stricter lower byte, <=bound is exactly <bound+1.
        // Keep this for small bounds: a large constant would make Compare
        // clear a large unary remainder, while nibble's constant-borrow tree
        // remains useful there. No wrapping or three-way result is needed.
        body.extend([
            I::Set {
                dst: temp(5),
                value: bound + 1,
            },
            I::Compare {
                left: temp(4),
                right: temp(5),
                dst: temp(3),
                true_value: 1,
                false_value: 0,
            },
        ]);
    } else {
        body.extend([
            I::Set {
                dst: temp(5),
                value: bound,
            },
            I::SubWithBorrow {
                left: temp(4),
                right: temp(5),
                difference: temp(6),
                borrow: temp(7),
                true_value: 1,
                false_value: 0,
            },
            I::Branch {
                condition: temp(7),
                then_body: yes(),
                else_body: vec![I::Branch {
                    condition: temp(6),
                    then_body: no(),
                    else_body: equal,
                }],
            },
        ]);
    }
    Some(body)
}

fn increment(body: &mut Vec<FrameInstruction>, index: &[Address], test: Address) {
    body.push(FrameInstruction::AddConst {
        dst: index[0],
        value: 1,
    });
    if index.len() > 1 {
        let mut carry = Vec::new();
        increment(&mut carry, &index[1..], test);
        body.push(FrameInstruction::Copy {
            src: index[0],
            dst: test,
        });
        body.push(FrameInstruction::Branch {
            condition: test,
            then_body: vec![],
            else_body: carry,
        });
    }
}
fn map_address(a: Address, s: &HashMap<GlobalId, Slice>) -> Address {
    if let Address::ArrayElement {
        array: AggregateRegion::Global(g),
        index,
    } = a
        && let Some(p) = s.get(&g)
    {
        Address::ArrayElement {
            array: AggregateRegion::Global(p.pool),
            index: p.base + index,
        }
    } else {
        a
    }
}
fn element(v: ValueOperand, i: usize) -> Address {
    match v {
        ValueOperand::Cell(a) => a,
        ValueOperand::Array(array) => Address::ArrayElement { array, index: i },
        ValueOperand::Aggregate { region, offset, .. } => Address::ArrayElement {
            array: region,
            index: offset + i,
        },
    }
}
fn map_operand(v: ValueOperand, s: &HashMap<GlobalId, Slice>) -> ValueOperand {
    match v {
        ValueOperand::Cell(a) => ValueOperand::Cell(map_address(a, s)),
        ValueOperand::Array(AggregateRegion::Global(g)) if s.contains_key(&g) => {
            let p = s[&g];
            ValueOperand::Aggregate {
                region: AggregateRegion::Global(p.pool),
                offset: p.base,
                cells: p.cells,
            }
        }
        ValueOperand::Aggregate {
            region: AggregateRegion::Global(g),
            offset,
            cells,
        } if s.contains_key(&g) => {
            let p = s[&g];
            ValueOperand::Aggregate {
                region: AggregateRegion::Global(p.pool),
                offset: p.base + offset,
                cells,
            }
        }
        _ => v,
    }
}
fn map_body(body: &[FrameInstruction], s: &HashMap<GlobalId, Slice>) -> Vec<FrameInstruction> {
    let mut out = Vec::new();
    for i in body {
        match i {
            FrameInstruction::AggregateCopy { src, dst, cells }
                if [src, dst]
                    .iter()
                    .any(|r| matches!(r, AggregateRegion::Global(g) if s.contains_key(g))) =>
            {
                for index in 0..*cells {
                    out.push(FrameInstruction::Copy {
                        src: map_address(Address::ArrayElement { array: *src, index }, s),
                        dst: map_address(Address::ArrayElement { array: *dst, index }, s),
                    });
                }
            }
            FrameInstruction::Loop { condition, body } => out.push(FrameInstruction::Loop {
                condition: map_address(*condition, s),
                body: map_body(body, s),
            }),
            FrameInstruction::Branch {
                condition,
                then_body,
                else_body,
            } => out.push(FrameInstruction::Branch {
                condition: map_address(*condition, s),
                then_body: map_body(then_body, s),
                else_body: map_body(else_body, s),
            }),
            _ => {
                let mut i = i.clone();
                crate::cir::operands::map_body(std::slice::from_mut(&mut i), &mut |a| {
                    *a = map_address(*a, s)
                });
                out.push(i);
            }
        }
    }
    out
}
fn map_term(mut t: Terminator, s: &HashMap<GlobalId, Slice>) -> Terminator {
    // Regions are separately replaced by Request::pooled. Mapping their dummy
    // index zero through map_terminator would discard the pool base.
    match &mut t {
        Terminator::Call { arguments, .. } => {
            for v in arguments {
                *v = map_operand(*v, s)
            }
        }
        Terminator::Return { value } => *value = value.map(|v| map_operand(v, s)),
        Terminator::AggregateLoad {
            offset,
            destination,
            ..
        } => {
            *destination = map_operand(*destination, s);
            map_offset(offset, s);
        }
        Terminator::AggregateStore { offset, source, .. } => {
            *source = map_operand(*source, s);
            map_offset(offset, s);
        }
        Terminator::AggregateExchange {
            offset,
            source,
            destination,
            ..
        } => {
            map_offset(offset, s);
            *source = map_address(*source, s);
            *destination = map_address(*destination, s);
        }
        Terminator::ArrayLoad {
            index, destination, ..
        } => {
            *index = map_address(*index, s);
            *destination = map_address(*destination, s);
        }
        Terminator::ArrayStore { index, value, .. } => {
            *index = map_address(*index, s);
            *value = map_address(*value, s);
        }
        Terminator::Branch { condition, .. } => *condition = map_address(*condition, s),
        _ => {}
    }
    t
}
fn map_offset(o: &mut LogicalOffset, s: &HashMap<GlobalId, Slice>) {
    o.low = map_address(o.low, s);
    o.high = map_address(o.high, s);
    o.bank = o.bank.map(|a| map_address(a, s));
}
struct Request {
    region: GlobalId,
    index: [Option<Address>; 3],
    width: usize,
    advance: usize,
    output: Option<ValueOperand>,
    return_to: ContinuationId,
}
impl Request {
    fn of(t: &Terminator) -> Option<Self> {
        let (region, index, width, advance, output, return_to) = match *t {
            Terminator::ArrayLoad {
                array: AggregateRegion::Global(g),
                index,
                destination,
                return_to,
            } => (
                g,
                [Some(index), None, None],
                1,
                0,
                Some(ValueOperand::Cell(destination)),
                return_to,
            ),
            Terminator::ArrayStore {
                array: AggregateRegion::Global(g),
                index,
                return_to,
                ..
            } => (g, [Some(index), None, None], 1, 0, None, return_to),
            Terminator::AggregateLoad {
                source: AggregateRegion::Global(g),
                offset,
                destination,
                cells,
                return_to,
            } => (
                g,
                [Some(offset.low), Some(offset.high), offset.bank],
                cells,
                cells.saturating_sub(1),
                Some(destination),
                return_to,
            ),
            Terminator::AggregateStore {
                destination: AggregateRegion::Global(g),
                offset,
                cells,
                return_to,
                ..
            } => (
                g,
                [Some(offset.low), Some(offset.high), offset.bank],
                cells,
                cells.saturating_sub(1),
                None,
                return_to,
            ),
            Terminator::AggregateExchange {
                region: AggregateRegion::Global(g),
                offset,
                destination,
                return_to,
                ..
            } => (
                g,
                [Some(offset.low), Some(offset.high), offset.bank],
                1,
                0,
                Some(ValueOperand::Cell(destination)),
                return_to,
            ),
            _ => return None,
        };
        Some(Self {
            region,
            index,
            width,
            advance,
            output,
            return_to,
        })
    }
    fn pooled(
        &self,
        t: Terminator,
        pool: GlobalId,
        offset: LogicalOffset,
        return_to: ContinuationId,
    ) -> Terminator {
        match t {
            Terminator::ArrayLoad { destination, .. }
            | Terminator::AggregateLoad {
                destination: ValueOperand::Cell(destination),
                ..
            } => Terminator::AggregateLoad {
                source: AggregateRegion::Global(pool),
                offset,
                destination: ValueOperand::Cell(destination),
                cells: self.width,
                return_to,
            },
            Terminator::AggregateLoad { destination, .. } => Terminator::AggregateLoad {
                source: AggregateRegion::Global(pool),
                offset,
                destination,
                cells: self.width,
                return_to,
            },
            Terminator::ArrayStore { value, .. } => Terminator::AggregateStore {
                destination: AggregateRegion::Global(pool),
                offset,
                source: ValueOperand::Cell(value),
                cells: 1,
                return_to,
            },
            Terminator::AggregateStore { source, .. } => Terminator::AggregateStore {
                destination: AggregateRegion::Global(pool),
                offset,
                source,
                cells: self.width,
                return_to,
            },
            Terminator::AggregateExchange {
                source,
                destination,
                ..
            } => Terminator::AggregateExchange {
                region: AggregateRegion::Global(pool),
                offset,
                source,
                destination,
                return_to,
            },
            _ => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lexicographic_bounds_match_integer_comparison_and_preserve_indices() {
        use FrameInstruction as I;
        let f = FunctionId::new(0);
        let at = |i| Address::Frame(FrameSlot::new(i));
        let entry = ContinuationId::new(1).unwrap();
        for maximum in [
            0, 1, 253, 255, 256, 257, 511, 65533, 65535, 65536, 0x1ffffd, 0xffffff,
        ] {
            for mask in 0..8 {
                let present = std::array::from_fn(|i| mask & (1 << i) != 0);
                let mut body = Vec::new();
                for (i, yes) in present.into_iter().enumerate() {
                    body.push(if yes {
                        I::Input { dst: at(i) }
                    } else {
                        I::Set {
                            dst: at(i),
                            value: 0,
                        }
                    });
                }
                body.extend(
                    range_check([at(0), at(1), at(2)], present, maximum, 3, 2).unwrap_or_else(
                        || {
                            vec![I::Set {
                                dst: at(6),
                                value: 1,
                            }]
                        },
                    ),
                );
                body.push(I::Output { src: at(6) });
                body.extend((0..3).map(|i| I::Output { src: at(i) }));
                body.push(I::Input { dst: at(11) });
                let p = ContinuationProgram::new(
                    f,
                    vec![FunctionDescriptor::new(
                        f,
                        vec![],
                        12,
                        ValueType::Void,
                        entry,
                    )],
                    vec![Continuation::new(
                        entry,
                        f,
                        vec![
                            I::Input { dst: at(11) },
                            I::Loop {
                                condition: at(11),
                                body,
                            },
                        ],
                        Terminator::Halt,
                    )],
                )
                .unwrap();
                let mut values = vec![
                    0,
                    1,
                    maximum.saturating_sub(1),
                    maximum,
                    (maximum + 1).min(0xffffff),
                    0xffffff,
                ];
                for bank in [0usize, 1, 31, 32, 255] {
                    for page in [0, 1, 254, 255] {
                        for slot in [0, 1, 253, 254, 255] {
                            values.push((bank << 16) | (page << 8) | slot);
                        }
                    }
                }
                let mut input = Vec::new();
                let mut expected = Vec::new();
                for value in values {
                    input.push(1);
                    let bytes = std::array::from_fn::<_, 3, _>(|i| {
                        if present[i] {
                            ((value >> (8 * i)) & 255) as u8
                        } else {
                            0
                        }
                    });
                    for (i, yes) in present.into_iter().enumerate() {
                        if yes {
                            input.push(bytes[i]);
                        }
                    }
                    let index = usize::from(bytes[0])
                        | (usize::from(bytes[1]) << 8)
                        | (usize::from(bytes[2]) << 16);
                    expected.push(u8::from(index <= maximum));
                    expected.extend(bytes);
                }
                input.push(0);
                let mut actual = Vec::new();
                crate::run_continuations_with_io(
                    &p,
                    &mut input.as_slice(),
                    &mut actual,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                assert_eq!(actual, expected, "maximum={maximum} present={present:?}");
                let bf = lower_continuations_with_codegen_options(
                    &p,
                    AbiCodegenOptions {
                        uniform_frames: true,
                        nibble_transfer: true,
                        unlimited_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut code = Vec::new();
                bf.write_compressed_source(&mut code).unwrap();
                assert_eq!(
                    bf_interpreter::run_unbounded(&code, &input).unwrap(),
                    expected,
                    "BF maximum={maximum} present={present:?}"
                );
            }
        }
    }
    #[test]
    fn packed_cir_preserves_direct_aggregates_and_argument_snapshots() {
        let source = "struct P{cell a;cell b;cell c;}P first;P second;cell[256] a;cell[256] b;
          cell change(){first.a=90;return 1;}cell f(P p,cell n){return p.a+n;}
          void main(){first=P{a:65,c:70};second=first;cell i=input();a[i]=77;b[i]=88;
            output(f(first,change()));output(second.c);output(a[i]);output(b[i]);}";
        let program = crate::lower_source(source).unwrap();
        let pooled = lower(&program, true).unwrap();
        let unchecked = lower(&program, false).unwrap();
        let mut outputs = Vec::new();
        for p in [&program, &pooled, &unchecked] {
            let mut out = Vec::new();
            crate::run_continuations_with_io(
                p,
                &mut &b"\xff"[..],
                &mut out,
                Default::default(),
                |_| {},
            )
            .unwrap();
            outputs.push(out);
        }
        assert_eq!(outputs[0], b"BFMX");
        assert_eq!(outputs[0], outputs[1]);
        assert_eq!(outputs[0], outputs[2]);
    }
    #[test]
    fn capacity_above_twenty_four_bits_uses_separate_pools() {
        let source = "cell[256][256][256] a;cell[256][256][256] b;void main(){output(a[0][0][0]);output(b[0][0][0]);}";
        let p = lower(&crate::lower_source(source).unwrap(), true).unwrap();
        assert_eq!(p.globals().len(), 2);
        assert!(
            p.globals()
                .iter()
                .all(|g| g.value_type() == ValueType::Aggregate { cells: LIMIT })
        );
        assert_ne!(p.globals()[0].id(), p.globals()[1].id());
    }
}

#[cfg(test)]
mod exchange_tests {
    use super::*;
    #[test]
    fn pooled_exchange_snapshots_an_aliased_input_and_output() {
        let id = |v| ContinuationId::new(v).unwrap();
        let f = FunctionId::new(0);
        let at = |i| Address::Frame(FrameSlot::new(i));
        let g = GlobalId::new(0);
        let target = Address::ArrayElement {
            array: AggregateRegion::Global(g),
            index: 2,
        };
        let program = ContinuationProgram::new_with_globals(
            f,
            vec![GlobalDescriptor::aggregate(g, 4)],
            vec![FunctionDescriptor::new(
                f,
                vec![],
                4,
                ValueType::Void,
                id(1),
            )],
            vec![
                Continuation::new(
                    id(1),
                    f,
                    vec![
                        FrameInstruction::Set {
                            dst: at(0),
                            value: 2,
                        },
                        FrameInstruction::Set {
                            dst: at(1),
                            value: 0,
                        },
                        FrameInstruction::Set {
                            dst: at(2),
                            value: 0,
                        },
                        FrameInstruction::Set {
                            dst: at(3),
                            value: 65,
                        },
                        FrameInstruction::Set {
                            dst: target,
                            value: 90,
                        },
                    ],
                    Terminator::AggregateExchange {
                        region: AggregateRegion::Global(g),
                        offset: LogicalOffset::wide(at(0), at(1), at(2)),
                        source: at(3),
                        destination: at(3),
                        return_to: id(2),
                    },
                ),
                Continuation::new(
                    id(2),
                    f,
                    vec![
                        FrameInstruction::Output { src: at(3) },
                        FrameInstruction::Output { src: target },
                    ],
                    Terminator::Halt,
                ),
            ],
        )
        .unwrap();
        for static_frames in [false, true] {
            for nibble_transfer in [false, true] {
                let bf = lower_continuations_with_codegen_options(
                    &program,
                    AbiCodegenOptions {
                        left_stack: true,
                        unlimited_tape: true,
                        static_frames,
                        nibble_transfer,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut source = Vec::new();
                bf.write_compressed_source(&mut source).unwrap();
                for rle in [false, true] {
                    let result = bf_interpreter::run_with_options(
                        &source,
                        b"",
                        bf_interpreter::RunOptions {
                            unbounded_tape: true,
                            disable_clear: rle,
                            disable_scan: rle,
                            disable_transfer: rle,
                            disable_remote_transfer: rle,
                            disable_countdown: rle,
                            disable_compare: rle,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(result.output, b"ZA");
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "tests/global_pool_requests.rs"]
mod request_tests;
