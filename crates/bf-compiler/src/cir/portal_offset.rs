//! Forward dead aggregate fields directly into global portals.
//!
//! Only a suffix of field-to-temporary copies is removed. No writes or control
//! boundaries are crossed, both the temporary and field must die at the
//! portal, and payload aliases are excluded. Final source lowering also permits
//! multi-cell portals: their offset writes are unobservable only when both
//! original fields and temporaries are dead, as required by the same checks.

use std::collections::HashMap;

use crate::cir::virtual_cleanup::{Live, body_entry, clean_function, function_exits};
use crate::{
    Address, AggregateRegion, Continuation, FrameInstruction as I, FunctionDescriptor, Terminator,
    ValueOperand as V,
};

pub(crate) fn optimize(
    f: FunctionDescriptor,
    nodes: Vec<Continuation>,
) -> (FunctionDescriptor, Vec<Continuation>) {
    optimize_impl(f, nodes, false)
}

/// Keep inline cost trials on the original single-cell policy. Enable wider
/// span forwarding only after inline choices have been fixed.
pub(crate) fn optimize_spans(
    f: FunctionDescriptor,
    nodes: Vec<Continuation>,
) -> (FunctionDescriptor, Vec<Continuation>) {
    optimize_impl(f, nodes, true)
}

fn optimize_impl(
    f: FunctionDescriptor,
    nodes: Vec<Continuation>,
    spans: bool,
) -> (FunctionDescriptor, Vec<Continuation>) {
    if !nodes.iter().any(|c| {
        matches!(
            c.terminator(),
            Terminator::AggregateLoad {
                source: AggregateRegion::Global(_),
                cells,
                ..
            } | Terminator::AggregateStore {
                destination: AggregateRegion::Global(_),
                cells,
                ..
            } if *cells == 1 || spans
        ) && matches!(
            c.body().last(),
            Some(I::Copy {
                src: Address::ArrayElement {
                    array: AggregateRegion::Frame(_),
                    ..
                },
                ..
            })
        )
    }) {
        return (f, nodes);
    }
    let entries: HashMap<_, _> = nodes
        .iter()
        .zip(function_exits(&f, &nodes))
        .map(|(c, live)| (c.id(), body_entry(c.body(), live, &f)))
        .collect();
    let mut changed = false;
    let rewritten = nodes
        .iter()
        .map(|c| {
            let mut terminal = c.terminator().clone();
            let (offset, operand, return_to) = match &mut terminal {
                Terminator::AggregateLoad {
                    source: AggregateRegion::Global(_),
                    offset,
                    cells,
                    destination,
                    return_to,
                } if *cells == 1 || spans => (offset, *destination, *return_to),
                Terminator::AggregateStore {
                    destination: AggregateRegion::Global(_),
                    offset,
                    cells,
                    source,
                    return_to,
                } if *cells == 1 || spans => (offset, *source, *return_to),
                _ => return c.clone(),
            };
            let live = &entries[&return_to];
            let mut payload = Live::default();
            payload.read(operand, &f);
            let mut kept = c.body().len();
            let mut forwarded = Vec::new();
            while kept > 0 {
                let I::Copy { src, dst } = c.body()[kept - 1] else {
                    break;
                };
                if !matches!(
                    src,
                    Address::ArrayElement {
                        array: AggregateRegion::Frame(_),
                        ..
                    }
                ) || !matches!(dst, Address::Frame(_) | Address::ArrayElement {
                    array: AggregateRegion::Frame(_), ..
                })
                    // A preceding copy may define the source of an already
                    // forwarded offset. Keep that definition in the body.
                    || forwarded.contains(&dst)
                    || live.observed(V::Cell(dst), &f)
                    || live.observed(V::Cell(src), &f)
                    || payload.observed(V::Cell(src), &f)
                    || payload.observed(V::Cell(dst), &f)
                {
                    break;
                }
                if dst == offset.low && src != offset.high && Some(src) != offset.bank {
                    offset.low = src;
                } else if dst == offset.high && src != offset.low && Some(src) != offset.bank {
                    offset.high = src;
                } else if Some(dst) == offset.bank && src != offset.low && src != offset.high {
                    offset.bank = Some(src);
                } else {
                    break;
                }
                forwarded.push(src);
                kept -= 1;
            }
            changed |= kept != c.body().len();
            Continuation::new(c.id(), c.function(), c.body()[..kept].to_vec(), terminal)
                .with_source_spans(c.body_sources()[..kept].to_vec(), c.terminator_source())
        })
        .collect::<Vec<_>>();
    if changed {
        clean_function(&f, &rewritten)
    } else {
        (f, nodes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ContinuationId, FrameAggregateDescriptor, FrameAggregateId, FrameSlot, FunctionId,
        GlobalId, LogicalOffset, ValueType,
    };

    fn fixture(
        global: bool,
        cells: usize,
        live: Option<Address>,
        payload: Address,
    ) -> (FunctionDescriptor, Vec<Continuation>) {
        let f = FunctionId::new(0);
        let id = |i| ContinuationId::new(i).unwrap();
        let field = |index| Address::ArrayElement {
            array: AggregateRegion::Frame(FrameAggregateId::new(0)),
            index,
        };
        let slot = |i| Address::Frame(FrameSlot::new(i));
        let descriptor = FunctionDescriptor::new_aggregates(
            f,
            vec![],
            3,
            vec![FrameAggregateDescriptor::new(FrameAggregateId::new(0), 4)],
            0,
            ValueType::Void,
            id(1),
        );
        (
            descriptor,
            vec![
                Continuation::new(
                    id(1),
                    f,
                    vec![
                        I::Copy {
                            src: field(0),
                            dst: slot(0),
                        },
                        I::Copy {
                            src: field(1),
                            dst: slot(1),
                        },
                    ],
                    Terminator::AggregateStore {
                        destination: if global {
                            AggregateRegion::Global(GlobalId::new(0))
                        } else {
                            AggregateRegion::Frame(FrameAggregateId::new(0))
                        },
                        offset: LogicalOffset::new(slot(1), slot(0)),
                        cells,
                        source: V::Cell(payload),
                        return_to: id(2),
                    },
                ),
                Continuation::new(
                    id(2),
                    f,
                    live.into_iter().map(|src| I::Output { src }).collect(),
                    Terminator::Halt,
                ),
            ],
        )
    }

    #[test]
    fn dead_fields_replace_both_offset_copies() {
        let slot = Address::Frame(FrameSlot::new(2));
        let (f, nodes) = fixture(true, 1, None, slot);
        let (_, nodes) = optimize(f, nodes);
        assert!(nodes[0].body().is_empty());
        let Terminator::AggregateStore { offset, .. } = nodes[0].terminator() else {
            panic!()
        };
        for address in [offset.low, offset.high] {
            assert!(matches!(address, Address::ArrayElement { .. }));
        }
    }

    #[test]
    fn live_sources_temporaries_aliases_and_multi_cell_offsets_are_retained() {
        let field = Address::ArrayElement {
            array: AggregateRegion::Frame(FrameAggregateId::new(0)),
            index: 1,
        };
        let slot = Address::Frame(FrameSlot::new(2));
        for (global, cells, live, payload) in [
            (false, 1, None, slot),
            (true, 2, None, slot),
            (true, 1, Some(field), slot),
            (true, 1, Some(Address::Frame(FrameSlot::new(1))), slot),
            (true, 1, None, field),
        ] {
            let (f, nodes) = fixture(global, cells, live, payload);
            let (_, rewritten) = optimize(f, nodes.clone());
            assert_eq!(rewritten, nodes);
        }
    }

    #[test]
    fn flat_frame_forwarding_keeps_definitions_and_payload_snapshots() {
        let field = |index| Address::ArrayElement {
            array: AggregateRegion::Frame(FrameAggregateId::new(0)),
            index,
        };
        for payload_alias in [false, true] {
            let (f, mut nodes) = fixture(true, 1, None, Address::Frame(FrameSlot::new(2)));
            let mut terminal = nodes[0].terminator().clone();
            let Terminator::AggregateStore { offset, source, .. } = &mut terminal else {
                panic!()
            };
            *offset = crate::LogicalOffset::new(field(1), field(3));
            if payload_alias {
                *source = V::Aggregate {
                    region: AggregateRegion::Frame(FrameAggregateId::new(0)),
                    offset: 1,
                    cells: 1,
                };
            }
            nodes[0] = Continuation::new(
                nodes[0].id(),
                f.id(),
                vec![
                    I::Copy {
                        src: field(2),
                        dst: field(0),
                    },
                    I::Copy {
                        src: field(0),
                        dst: field(1),
                    },
                ],
                terminal,
            );
            let (_, rewritten) = optimize(f, nodes.clone());
            if payload_alias {
                assert_eq!(rewritten, nodes);
            } else {
                assert_eq!(rewritten[0].body(), &nodes[0].body()[..1]);
                let Terminator::AggregateStore { offset, .. } = rewritten[0].terminator() else {
                    panic!()
                };
                assert_ne!(offset.low, offset.high);
            }
        }
    }
    #[test]
    fn span_forwarding_preserves_page_carries_live_offsets_and_payload_aliases() {
        use crate::{ContinuationProgram, FrameSlot, GlobalDescriptor};
        let at = |array, index| Address::ArrayElement { array, index };
        let pointer = AggregateRegion::Frame(FrameAggregateId::new(0));
        let values = AggregateRegion::Frame(FrameAggregateId::new(1));
        let global = AggregateRegion::Global(GlobalId::new(0));
        let slot = |i| Address::Frame(FrameSlot::new(i));
        for load in [false, true] {
            for (live, alias) in [
                (None, false),
                (Some(at(pointer, 1)), false),
                (Some(slot(1)), false),
                (None, true),
            ] {
                let (f, mut nodes) = fixture(true, 3, live, slot(2));
                let f = FunctionDescriptor::new_aggregates(
                    f.id(),
                    vec![],
                    3,
                    vec![
                        FrameAggregateDescriptor::new(FrameAggregateId::new(0), 4),
                        FrameAggregateDescriptor::new(FrameAggregateId::new(1), 3),
                    ],
                    0,
                    ValueType::Void,
                    f.entry(),
                );
                let payload = V::Aggregate {
                    region: if alias { pointer } else { values },
                    offset: usize::from(alias),
                    cells: 3,
                };
                let mut prefix = vec![
                    I::Input {
                        dst: at(pointer, 0),
                    },
                    I::Input {
                        dst: at(pointer, 1),
                    },
                    I::Set {
                        dst: at(pointer, 2),
                        value: 51,
                    },
                    I::Set {
                        dst: at(pointer, 3),
                        value: 107,
                    },
                ];
                prefix.extend(
                    [255, 0, 127]
                        .into_iter()
                        .enumerate()
                        .map(|(i, value)| I::Set {
                            dst: at(values, i),
                            value,
                        }),
                );
                let starts = [0, 255, 510, 7935];
                for start in starts {
                    prefix.extend(
                        [53, 0, 107]
                            .into_iter()
                            .enumerate()
                            .map(|(i, value)| I::Set {
                                dst: at(global, start + i),
                                value,
                            }),
                    );
                }
                prefix.extend_from_slice(nodes[0].body());
                let Terminator::AggregateStore {
                    offset, return_to, ..
                } = *nodes[0].terminator()
                else {
                    unreachable!()
                };
                let terminal = if load {
                    Terminator::AggregateLoad {
                        source: global,
                        offset,
                        destination: payload,
                        cells: 3,
                        return_to,
                    }
                } else {
                    Terminator::AggregateStore {
                        destination: global,
                        offset,
                        source: payload,
                        cells: 3,
                        return_to,
                    }
                };
                nodes[0] = Continuation::new(nodes[0].id(), f.id(), prefix, terminal);
                let mut observed = nodes[1].body().to_vec();
                let (region, offset) = if alias { (pointer, 1) } else { (values, 0) };
                observed.extend((0..3).map(|i| I::Output {
                    src: at(region, offset + i),
                }));
                for start in starts {
                    observed.extend((0..3).map(|i| I::Output {
                        src: at(global, start + i),
                    }));
                }
                nodes[1] = Continuation::new(nodes[1].id(), f.id(), observed, Terminator::Halt);
                let (optimized_f, optimized_nodes) = optimize_spans(f.clone(), nodes.clone());
                let make = |f: FunctionDescriptor, nodes| {
                    ContinuationProgram::new_with_globals(
                        f.id(),
                        vec![GlobalDescriptor::aggregate(GlobalId::new(0), 8192)],
                        vec![f],
                        nodes,
                    )
                    .unwrap()
                };
                let original = make(f, nodes);
                let optimized = make(optimized_f, optimized_nodes);
                for input in [[0, 0], [0, 255], [1, 254], [30, 255]] {
                    let mut expected = Vec::new();
                    crate::run_continuations_with_io(
                        &original,
                        &mut input.as_slice(),
                        &mut expected,
                        Default::default(),
                        |_| {},
                    )
                    .unwrap();
                    let mut actual = Vec::new();
                    crate::run_continuations_with_io(
                        &optimized,
                        &mut input.as_slice(),
                        &mut actual,
                        Default::default(),
                        |_| {},
                    )
                    .unwrap();
                    assert_eq!(
                        actual, expected,
                        "load={load} live={live:?} alias={alias} input={input:?}"
                    );
                    for left_stack in [false, true] {
                        let bf = crate::optimize_bf(
                            &crate::lower_continuations_with_codegen_options(
                                &optimized,
                                crate::AbiCodegenOptions {
                                    left_stack,
                                    nibble_transfer: true,
                                    static_frames: false,
                                    unlimited_tape: true,
                                    ..Default::default()
                                },
                            )
                            .unwrap(),
                        );
                        let mut code = Vec::new();
                        bf.write_compressed_source(&mut code).unwrap();
                        let mut count = None;
                        for rle in [false, true] {
                            let actual = bf_interpreter::run_with_options(
                                &code,
                                &input,
                                bf_interpreter::RunOptions {
                                    unbounded_tape: true,
                                    collect_stats: true,
                                    disable_clear: rle,
                                    disable_scan: rle,
                                    disable_transfer: rle,
                                    disable_countdown: rle,
                                    disable_remote_transfer: rle,
                                    disable_compare: rle,
                                    ..Default::default()
                                },
                            )
                            .unwrap();
                            assert_eq!(
                                actual.output, expected,
                                "load={load} live={live:?} alias={alias} input={input:?} left={left_stack} RLE={rle}"
                            );
                            if let Some(previous) = count {
                                assert_eq!(previous, actual.stats.executed_rle_instructions);
                            }
                            count = Some(actual.stats.executed_rle_instructions);
                        }
                    }
                }
            }
        }
    }
}
