use super::*;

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
