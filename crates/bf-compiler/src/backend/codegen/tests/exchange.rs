use super::*;

fn exchange_program(global: bool, cells: usize, index: usize) -> ContinuationProgram {
    let main = FunctionId::new(0);
    let aggregate = crate::FrameAggregateId::new(0);
    let region = if global {
        AggregateRegion::Global(GlobalId::new(0))
    } else {
        AggregateRegion::Frame(aggregate)
    };
    let slot = |n| Address::Frame(FrameSlot::new(n));
    let offset = LogicalOffset::new(slot(0), slot(1));
    let payload = Address::ArrayElement {
        array: region,
        index,
    };
    let load = |next| Terminator::AggregateLoad {
        source: region,
        offset,
        destination: ValueOperand::Cell(slot(3)),
        cells: 1,
        return_to: id(next),
    };
    ContinuationProgram::new_with_globals(
        main,
        if global {
            vec![crate::GlobalDescriptor::aggregate(GlobalId::new(0), cells)]
        } else {
            vec![]
        },
        vec![FunctionDescriptor::new_aggregates(
            main,
            vec![],
            4,
            if global {
                vec![]
            } else {
                vec![crate::FrameAggregateDescriptor::new(aggregate, cells)]
            },
            0,
            ValueType::Void,
            id(1),
        )],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![
                    FrameInstruction::Set {
                        dst: payload,
                        value: 211,
                    },
                    FrameInstruction::Input { dst: slot(0) },
                    FrameInstruction::Input { dst: slot(1) },
                    FrameInstruction::Input { dst: slot(2) },
                ],
                Terminator::AggregateExchange {
                    region,
                    offset,
                    source: slot(2),
                    destination: slot(2),
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![FrameInstruction::Output { src: slot(2) }],
                load(3),
            ),
            Continuation::new(
                id(3),
                main,
                vec![
                    FrameInstruction::Output { src: slot(3) },
                    FrameInstruction::Set {
                        dst: slot(2),
                        value: 0,
                    },
                ],
                Terminator::AggregateExchange {
                    region,
                    offset,
                    source: slot(2),
                    destination: slot(2),
                    return_to: id(4),
                },
            ),
            Continuation::new(
                id(4),
                main,
                vec![FrameInstruction::Output { src: slot(2) }],
                load(5),
            ),
            Continuation::new(
                id(5),
                main,
                vec![
                    FrameInstruction::Output { src: slot(3) },
                    FrameInstruction::Set {
                        dst: slot(2),
                        value: 77,
                    },
                ],
                Terminator::AggregateStore {
                    destination: region,
                    offset,
                    source: ValueOperand::Cell(slot(2)),
                    cells: 1,
                    return_to: id(6),
                },
            ),
            Continuation::new(id(6), main, vec![], load(7)),
            Continuation::new(
                id(7),
                main,
                vec![
                    FrameInstruction::Output { src: slot(3) },
                    FrameInstruction::Output { src: slot(0) },
                    FrameInstruction::Output { src: slot(1) },
                ],
                Terminator::Halt,
            ),
        ],
    )
    .unwrap()
}

#[test]
fn portal_exchange_and_zero_input_take_match_vm_across_transports() {
    for (cells, index) in [
        (17, 16),
        (257, 255),
        (257, 256),
        (4097, 4096),
        (65536, 65535),
    ] {
        for global in [false, true] {
            // A full 16-bit region exceeds the existing per-activation frame
            // limit; exercise that offset through an unlimited global instead.
            if !global && cells == 65536 {
                continue;
            }
            let program = exchange_program(global, cells, index);
            for bit_pc in [false, true] {
                for fixed in [false, true] {
                    for extras in [false, true] {
                        let options = AbiCodegenOptions {
                            bit_pc,
                            static_frames: fixed,
                            nibble_transfer: extras,
                            anchor_bank: extras,
                            unlimited_tape: true,
                            ..Default::default()
                        };
                        let bf =
                            lower_continuations_with_codegen_options(&program, options).unwrap();
                        let mut source = Vec::new();
                        bf.write_compressed_source(&mut source).unwrap();
                        for new in [0, 1, 127, 255] {
                            let input = [index as u8, (index >> 8) as u8, new];
                            let expected = [211, new, new, 0, 77, input[0], input[1]];
                            let mut vm_output = Vec::new();
                            let stats = crate::run_continuations_with_io(
                                &program,
                                &mut &input[..],
                                &mut vm_output,
                                Default::default(),
                                |_| {},
                            )
                            .unwrap();
                            assert_eq!(vm_output, expected);
                            assert_eq!(stats.aggregate_exchanges, 2);
                            assert_eq!(stats.aggregate_loads, 3);
                            assert_eq!(stats.aggregate_stores, 1);
                            let native = bf_interpreter::run_with_options(
                                &source,
                                &input,
                                bf_interpreter::RunOptions {
                                    unbounded_tape: true,
                                    collect_stats: true,
                                    ..Default::default()
                                },
                            )
                            .unwrap();
                            assert_eq!(
                                native.output, expected,
                                "cells={cells}, index={index}, global={global}, options={options:?}, new={new}"
                            );
                            if cells <= 257 {
                                let rle = bf_interpreter::run_with_options(
                                    &source,
                                    &input,
                                    bf_interpreter::RunOptions {
                                        unbounded_tape: true,
                                        collect_stats: true,
                                        disable_clear: true,
                                        disable_scan: true,
                                        disable_transfer: true,
                                        disable_countdown: true,
                                        disable_remote_transfer: true,
                                        disable_compare: true,
                                        ..Default::default()
                                    },
                                )
                                .unwrap();
                                assert_eq!(
                                    native.stats.executed_rle_instructions,
                                    rle.stats.executed_rle_instructions
                                );
                                assert_eq!(
                                    native.stats.executed_instructions,
                                    rle.stats.executed_instructions
                                );
                                assert_eq!(
                                    rle.output, expected,
                                    "RLE cells={cells}, global={global}, options={options:?}, new={new}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn portal_exchange_preserves_an_aliased_payload_source_and_optimizer_effects() {
    for global in [false, true] {
        for index in [2, 16, 256] {
            let original = exchange_program(global, 257, index);
            let region = if global {
                AggregateRegion::Global(GlobalId::new(0))
            } else {
                AggregateRegion::Frame(crate::FrameAggregateId::new(0))
            };
            let mut map = |address: &mut Address| {
                if *address == Address::Frame(FrameSlot::new(2)) {
                    *address = Address::ArrayElement {
                        array: region,
                        index: 2,
                    };
                }
            };
            let continuations = original
                .continuations()
                .iter()
                .map(|c| {
                    let mut body = c.body().to_vec();
                    let mut terminal = c.terminator().clone();
                    crate::cir::operands::map_body(&mut body, &mut map);
                    crate::cir::operands::map_terminator(&mut terminal, &mut map);
                    Continuation::new(c.id(), c.function(), body, terminal)
                })
                .collect();
            let p = ContinuationProgram::new_with_globals(
                original.main(),
                original.globals().to_vec(),
                original.functions().to_vec(),
                continuations,
            )
            .unwrap();
            let optimized = crate::optimize_continuations(&p).unwrap().0;
            for program in [&p, &optimized] {
                let input = [index as u8, (index >> 8) as u8, 83];
                let mut expected = Vec::new();
                crate::run_continuations_with_io(
                    program,
                    &mut &input[..],
                    &mut expected,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                for bit_pc in [false, true] {
                    for static_frames in [false, true] {
                        let bf = lower_continuations_with_codegen_options(
                            program,
                            AbiCodegenOptions {
                                bit_pc,
                                static_frames,
                                nibble_transfer: true,
                                anchor_bank: true,
                                ..Default::default()
                            },
                        )
                        .unwrap();
                        let mut source = Vec::new();
                        bf.write_compressed_source(&mut source).unwrap();
                        assert_eq!(
                            run(&source, &input).unwrap(),
                            expected,
                            "global={global}, index={index}, bit_pc={bit_pc}, fixed={static_frames}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn portal_exchange_rejects_a_mailbox_aliasing_either_offset_half() {
    let original = exchange_program(true, 257, 256);
    for slot in [0, 1] {
        let continuations = original
            .continuations()
            .iter()
            .map(|c| {
                let mut terminal = c.terminator().clone();
                if let Terminator::AggregateExchange { destination, .. } = &mut terminal {
                    *destination = Address::Frame(FrameSlot::new(slot));
                }
                Continuation::new(c.id(), c.function(), c.body().to_vec(), terminal)
            })
            .collect();
        assert!(matches!(
            ContinuationProgram::new_with_globals(
                original.main(),
                original.globals().to_vec(),
                original.functions().to_vec(),
                continuations
            ),
            Err(crate::ContinuationIrError::LogicalOffsetAliasesOperand { .. })
        ));
    }
}

#[test]
fn portal_exchange_snapshots_an_offset_stored_in_its_selected_payload() {
    let main = FunctionId::new(0);
    let aggregate = crate::FrameAggregateId::new(0);
    let region = AggregateRegion::Frame(aggregate);
    let field = |index| Address::ArrayElement {
        array: region,
        index,
    };
    let value = Address::Frame(FrameSlot::new(0));
    let program = ContinuationProgram::new(
        main,
        vec![FunctionDescriptor::new_aggregates(
            main,
            vec![],
            1,
            vec![crate::FrameAggregateDescriptor::new(aggregate, 4)],
            0,
            ValueType::Void,
            id(1),
        )],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![
                    FrameInstruction::Set {
                        dst: field(1),
                        value: 1,
                    },
                    FrameInstruction::Set {
                        dst: field(2),
                        value: 0,
                    },
                    FrameInstruction::Set {
                        dst: value,
                        value: 173,
                    },
                ],
                Terminator::AggregateExchange {
                    region,
                    offset: LogicalOffset::new(field(1), field(2)),
                    source: value,
                    destination: value,
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![
                    FrameInstruction::Output { src: value },
                    FrameInstruction::Output { src: field(1) },
                    FrameInstruction::Output { src: field(2) },
                ],
                Terminator::Halt,
            ),
        ],
    )
    .unwrap();
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &program,
        &mut &[][..],
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(expected, [1, 173, 0]);
    for bit_pc in [false, true] {
        for static_frames in [false, true] {
            for extras in [false, true] {
                let bf = lower_continuations_with_codegen_options(
                    &program,
                    AbiCodegenOptions {
                        bit_pc,
                        static_frames,
                        nibble_transfer: extras,
                        anchor_bank: extras,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut source = Vec::new();
                bf.write_compressed_source(&mut source).unwrap();
                assert_eq!(run(&source, &[]).unwrap(), expected);
            }
        }
    }
}

#[test]
fn portal_exchange_returns_old_value_to_a_distinct_cell_and_preserves_live_input() {
    let original = exchange_program(true, 257, 256);
    let input_cell = Address::Frame(FrameSlot::new(2));
    let result_cell = Address::Frame(FrameSlot::new(3));
    let cs = original
        .continuations()
        .iter()
        .map(|c| {
            let mut body = c.body().to_vec();
            let mut terminal = c.terminator().clone();
            if let Terminator::AggregateExchange { destination, .. } = &mut terminal {
                *destination = result_cell;
            }
            if c.id() == id(2) || c.id() == id(4) {
                body.insert(0, FrameInstruction::Output { src: result_cell });
            }
            Continuation::new(c.id(), c.function(), body, terminal)
        })
        .collect();
    let p = ContinuationProgram::new_with_globals(
        original.main(),
        original.globals().to_vec(),
        original.functions().to_vec(),
        cs,
    )
    .unwrap();
    let input = [0, 1, 255];
    let expected = [211, 255, 255, 255, 0, 0, 77, 0, 1];
    let mut vm_output = Vec::new();
    crate::run_continuations_with_io(
        &p,
        &mut &input[..],
        &mut vm_output,
        Default::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(vm_output, expected);
    assert_ne!(input_cell, result_cell);
    for bit_pc in [false, true] {
        for static_frames in [false, true] {
            for extras in [false, true] {
                let bf = lower_continuations_with_codegen_options(
                    &p,
                    AbiCodegenOptions {
                        bit_pc,
                        static_frames,
                        nibble_transfer: extras,
                        anchor_bank: extras,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut source = Vec::new();
                bf.write_compressed_source(&mut source).unwrap();
                for rle in [false, true] {
                    let result = bf_interpreter::run_with_options(
                        &source,
                        &input,
                        bf_interpreter::RunOptions {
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
                        result.output, expected,
                        "bit={bit_pc}, fixed={static_frames}, extras={extras}, RLE={rle}"
                    );
                }
            }
        }
    }
}
