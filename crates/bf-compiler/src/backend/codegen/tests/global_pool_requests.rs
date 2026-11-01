use super::*;

#[test]
fn unchecked_forwarded_indices_do_not_reserve_unused_pool_scratch() {
    let source = "struct P{cell page;cell slot;cell bank;}cell[32][256][256] arena;cell read(P p){if(p.bank>31){abort();}return arena[p.bank][p.page][p.slot];}void main(){P p;output(read(p));}";
    let program = crate::lower_source_with_options(
        source,
        crate::ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    let original = program
        .functions()
        .iter()
        .find(|f| f.name() == Some("read"))
        .unwrap();
    let pooled = lower(&program, false).unwrap();
    let packed = pooled.function(original.id()).unwrap();
    assert_eq!(packed.frame_slots(), original.frame_slots());
    // The checked route still reserves its genuinely used bound-test scratch.
    let checked = lower(&program, true).unwrap();
    assert!(checked.function(original.id()).unwrap().frame_slots() > original.frame_slots());
}

#[test]
fn forwarded_indices_preserve_repeated_arguments_and_output_aliases() {
    let id = |n| ContinuationId::new(n).unwrap();
    let f = FunctionId::new(0);
    let g = GlobalId::new(1);
    let array = |n| AggregateRegion::Frame(crate::FrameAggregateId::new(n));
    let at = |region, index| Address::ArrayElement {
        array: region,
        index,
    };
    // The second base has a nonzero page byte: page 255 must carry
    // into the bank without modifying a forwarded low byte.
    for prefix in [0, 131328] {
        for (exchange, alias_output, live_offset) in [
            (true, true, true),
            (true, false, false),
            (false, true, true),
            (false, false, false),
            (false, false, true),
        ] {
            let index = 65535;
            let offsets: [_; 3] = std::array::from_fn(|i| at(array(0), i));
            let mut init = offsets
                .into_iter()
                .enumerate()
                .map(|(i, dst)| FrameInstruction::Set {
                    dst,
                    value: (index >> (8 * i)) as u8,
                })
                .collect::<Vec<_>>();
            init.extend([211, 0, 127].into_iter().enumerate().map(|(i, value)| {
                FrameInstruction::Set {
                    dst: at(AggregateRegion::Global(g), index + i),
                    value,
                }
            }));
            let offset = LogicalOffset::wide(offsets[0], offsets[1], offsets[2]);
            let destination = if alias_output && !exchange {
                array(0)
            } else {
                array(1)
            };
            let request = if exchange {
                Terminator::AggregateExchange {
                    region: AggregateRegion::Global(g),
                    offset,
                    source: offsets[0],
                    destination: at(array(1), 0),
                    return_to: id(2),
                }
            } else {
                Terminator::AggregateLoad {
                    source: AggregateRegion::Global(g),
                    offset,
                    destination: ValueOperand::aggregate(destination, 3),
                    cells: 3,
                    return_to: id(2),
                }
            };
            let mut observed = (0..3)
                .map(|i| FrameInstruction::Output {
                    src: at(destination, i),
                })
                .collect::<Vec<_>>();
            if live_offset {
                observed.extend(
                    offsets
                        .into_iter()
                        .map(|src| FrameInstruction::Output { src }),
                );
            }
            observed.extend((0..3).map(|i| FrameInstruction::Output {
                src: at(AggregateRegion::Global(g), index + i),
            }));
            let mut globals = Vec::new();
            if prefix != 0 {
                globals.push(GlobalDescriptor::aggregate(GlobalId::new(0), prefix));
            }
            globals.push(GlobalDescriptor::aggregate(g, 131072));
            let p = ContinuationProgram::new_with_globals(
                f,
                globals,
                vec![FunctionDescriptor::new_aggregates(
                    f,
                    vec![],
                    0,
                    (0..2)
                        .map(|i| {
                            crate::FrameAggregateDescriptor::new(crate::FrameAggregateId::new(i), 3)
                        })
                        .collect(),
                    0,
                    ValueType::Void,
                    id(1),
                )],
                vec![
                    Continuation::new(id(1), f, init, request),
                    Continuation::new(id(2), f, observed, Terminator::Halt),
                ],
            )
            .unwrap();
            let mut expected = Vec::new();
            crate::run_continuations_with_io(
                &p,
                &mut &b""[..],
                &mut expected,
                Default::default(),
                |_| {},
            )
            .unwrap();
            for checks in [false, true] {
                let pooled = lower(&p, checks).unwrap();
                let mut actual = Vec::new();
                crate::run_continuations_with_io(
                    &pooled,
                    &mut &b""[..],
                    &mut actual,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                assert_eq!(actual, expected);
                for (uniform_frames, static_frames) in
                    [(true, false), (false, false), (false, true)]
                {
                    for nibble_transfer in [false, true] {
                        let bf = optimize_bf(
                            &lower_continuations_with_codegen_options(
                                &p,
                                AbiCodegenOptions {
                                    left_stack: true,
                                    uniform_frames,
                                    static_frames,
                                    nibble_transfer,
                                    pool_bounds_checks: checks,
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
                                b"",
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
                                "prefix={prefix} exchange={exchange} alias={alias_output} live={live_offset} checks={checks} uniform={uniform_frames} fixed={static_frames} nibble={nibble_transfer} RLE={rle}"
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

#[test]
fn scalar_aliases_and_non_frame_indices_keep_wide_cir_valid() {
    let id = |n| ContinuationId::new(n).unwrap();
    let f = FunctionId::new(0);
    let g = GlobalId::new(1);
    let region = AggregateRegion::Global(g);
    let at = |index| Address::ArrayElement {
        array: region,
        index,
    };
    for index in [
        Address::Frame(FrameSlot::new(0)),
        Address::AbiValue,
        Address::Global(GlobalId::new(0)),
    ] {
        let p = ContinuationProgram::new_with_globals(
            f,
            vec![
                GlobalDescriptor::cell(GlobalId::new(0)),
                GlobalDescriptor::aggregate(g, 256),
            ],
            vec![FunctionDescriptor::new(
                f,
                vec![],
                1,
                ValueType::Void,
                id(1),
            )],
            vec![
                Continuation::new(
                    id(1),
                    f,
                    vec![
                        FrameInstruction::Set {
                            dst: index,
                            value: 3,
                        },
                        FrameInstruction::Set {
                            dst: at(4),
                            value: 93,
                        },
                    ],
                    Terminator::ArrayStore {
                        array: region,
                        index,
                        value: index,
                        return_to: id(2),
                    },
                ),
                Continuation::new(
                    id(2),
                    f,
                    vec![FrameInstruction::AddConst {
                        dst: index,
                        value: 1,
                    }],
                    Terminator::ArrayLoad {
                        array: region,
                        index,
                        destination: index,
                        return_to: id(3),
                    },
                ),
                Continuation::new(
                    id(3),
                    f,
                    [index, at(3), at(4)]
                        .into_iter()
                        .map(|src| FrameInstruction::Output { src })
                        .collect(),
                    Terminator::Halt,
                ),
            ],
        )
        .unwrap();
        for checks in [false, true] {
            let pooled = lower(&p, checks).unwrap();
            for program in [&p, &pooled] {
                let mut actual = Vec::new();
                crate::run_continuations_with_io(
                    program,
                    &mut &b""[..],
                    &mut actual,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                assert_eq!(actual, [93, 3, 93]);
            }
            for (uniform_frames, static_frames) in [(true, false), (false, false), (false, true)] {
                for nibble_transfer in [false, true] {
                    let bf = optimize_bf(
                        &lower_continuations_with_codegen_options(
                            &p,
                            AbiCodegenOptions {
                                left_stack: true,
                                uniform_frames,
                                static_frames,
                                nibble_transfer,
                                pool_bounds_checks: checks,
                                unlimited_tape: true,
                                ..Default::default()
                            },
                        )
                        .unwrap(),
                    );
                    let mut code = Vec::new();
                    bf.write_compressed_source(&mut code).unwrap();
                    assert_eq!(
                        bf_interpreter::run_unbounded(&code, b"").unwrap(),
                        [93, 3, 93],
                        "index={index:?} checks={checks} uniform={uniform_frames} fixed={static_frames} nibble={nibble_transfer}"
                    );
                }
            }
        }
    }
}

#[test]
fn compact_pool_checks_high_bytes_before_omitting_portal_arguments() {
    let id = |n| ContinuationId::new(n).unwrap();
    let f = FunctionId::new(0);
    let g = GlobalId::new(0);
    let at = |i| Address::Frame(FrameSlot::new(i));
    let global = |i| Address::ArrayElement {
        array: AggregateRegion::Global(g),
        index: i,
    };
    for cells in [1, 256, 257, 65536, 65537] {
        let p = ContinuationProgram::new_with_globals(
            f,
            vec![GlobalDescriptor::aggregate(g, cells)],
            vec![FunctionDescriptor::new(
                f,
                vec![],
                5,
                ValueType::Void,
                id(1),
            )],
            vec![
                Continuation::new(
                    id(1),
                    f,
                    vec![
                        FrameInstruction::Set {
                            dst: global(0),
                            value: 41,
                        },
                        FrameInstruction::Set {
                            dst: global(cells - 1),
                            value: 107,
                        },
                    ],
                    Terminator::Goto { target: id(2) },
                ),
                Continuation::new(
                    id(2),
                    f,
                    vec![FrameInstruction::Input { dst: at(4) }],
                    Terminator::Branch {
                        condition: at(4),
                        then_target: id(3),
                        else_target: id(5),
                    },
                ),
                Continuation::new(
                    id(3),
                    f,
                    (0..3)
                        .map(|i| FrameInstruction::Input { dst: at(i) })
                        .chain([FrameInstruction::Set {
                            dst: at(3),
                            value: 211,
                        }])
                        .collect(),
                    Terminator::AggregateLoad {
                        source: AggregateRegion::Global(g),
                        offset: LogicalOffset::wide(at(0), at(1), at(2)),
                        destination: ValueOperand::Cell(at(3)),
                        cells: 1,
                        return_to: id(4),
                    },
                ),
                Continuation::new(
                    id(4),
                    f,
                    [at(3), global(0), global(cells - 1), at(0), at(1), at(2)]
                        .into_iter()
                        .map(|src| FrameInstruction::Output { src })
                        .collect(),
                    Terminator::Goto { target: id(2) },
                ),
                Continuation::new(id(5), f, vec![], Terminator::Halt),
            ],
        )
        .unwrap();
        let mut input = Vec::new();
        let mut expected = Vec::new();
        for index in [0usize, 255, 256, 65535, 65536, 0xffffff, 0, cells - 1] {
            let bytes = [index as u8, (index >> 8) as u8, (index >> 16) as u8];
            input.extend([1, bytes[0], bytes[1], bytes[2]]);
            let first = if cells == 1 { 107 } else { 41 };
            let value = if index >= cells {
                0
            } else if index == cells - 1 {
                107
            } else if index == 0 {
                first
            } else {
                0
            };
            expected.extend([value, first, 107, bytes[0], bytes[1], bytes[2]]);
        }
        input.push(0);
        for (uniform_frames, static_frames) in [(true, false), (false, false), (false, true)] {
            for nibble_transfer in [false, true] {
                let bf = optimize_bf(
                    &lower_continuations_with_codegen_options(
                        &p,
                        AbiCodegenOptions {
                            left_stack: true,
                            uniform_frames,
                            static_frames,
                            nibble_transfer,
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
                        "cells={cells} uniform={uniform_frames} fixed={static_frames} nibble={nibble_transfer} RLE={rle}"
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
