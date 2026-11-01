use super::*;

#[test]
fn uniform_frame_exchange_preserves_snapshot_and_take_semantics() {
    for global in [false, true] {
        let program = exchange_program(global, 257, 256);
        for nibble_transfer in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &program,
                AbiCodegenOptions {
                    left_stack: false,
                    uniform_frames: true,
                    unlimited_tape: true,
                    nibble_transfer,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut code = Vec::new();
            bf.write_compressed_source(&mut code).unwrap();
            for value in [0, 1, 127, 255] {
                let mut count = None;
                for disabled in [false, true] {
                    let result = bf_interpreter::run_with_options(
                        &code,
                        &[0, 1, value],
                        bf_interpreter::RunOptions {
                            unbounded_tape: true,
                            collect_stats: true,
                            disable_clear: disabled,
                            disable_scan: disabled,
                            disable_transfer: disabled,
                            disable_countdown: disabled,
                            disable_remote_transfer: disabled,
                            disable_compare: disabled,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(
                        result.output,
                        [211, value, value, 0, 77, 0, 1],
                        "global={global}, nibble={nibble_transfer}, rle={disabled}"
                    );
                    if let Some(previous) = count {
                        assert_eq!(previous, result.stats.executed_rle_instructions);
                    }
                    count = Some(result.stats.executed_rle_instructions);
                }
            }
        }
    }
}

#[test]
fn scalar_portal_repeated_page_roundtrips_preserve_neighbours_and_counters() {
    let program = crate::lower_source(
        "cell[256][256] arena;
         void main() {
             arena[0][0] = 53;
             arena[255][255] = 107;
             while (input()) {
                 cell page = input(); cell slot = input(); cell value = input();
                 arena[page][slot] = value;
                 output(arena[page][slot]);
                 arena[page][slot] += 1;
                 output(arena[page][slot]);
                 output(page); output(slot);
             }
             output(arena[0][0]); output(arena[255][255]);
         }",
    )
    .unwrap();
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for page in [0u8, 1, 15, 16, 17, 127, 128, 254, 255]
        .into_iter()
        .chain([255, 128, 16, 15, 0])
    {
        let slot = page.wrapping_mul(137).wrapping_add(42);
        let value = page.wrapping_mul(73);
        input.extend([1, page, slot, value]);
        expected.extend([value, value.wrapping_add(1), page, slot]);
    }
    input.push(0);
    expected.extend([53, 107]);
    for bit_pc in [false, true] {
        for array_portal in [false, true] {
            if array_portal && !bit_pc {
                continue;
            }
            for static_frames in [false, true] {
                for extras in [false, true] {
                    let options = AbiCodegenOptions {
                        left_stack: false,
                        bit_pc,
                        array_portal,
                        static_frames,
                        nibble_transfer: extras,
                        anchor_bank: extras,
                        unlimited_tape: true,
                        ..Default::default()
                    };
                    let bf = lower_continuations_with_codegen_options(&program, options).unwrap();
                    let mut source = Vec::new();
                    bf.write_compressed_source(&mut source).unwrap();
                    let mut counts = None;
                    for disabled in [false, true] {
                        let run = bf_interpreter::run_with_options(
                            &source,
                            &input,
                            bf_interpreter::RunOptions {
                                collect_stats: true,
                                unbounded_tape: true,
                                disable_clear: disabled,
                                disable_scan: disabled,
                                disable_transfer: disabled,
                                disable_countdown: disabled,
                                disable_remote_transfer: disabled,
                                disable_compare: disabled,
                                ..Default::default()
                            },
                        )
                        .unwrap();
                        assert_eq!(run.output, expected, "{options:?}, RLE={disabled}");
                        let actual = (
                            run.stats.executed_rle_instructions,
                            run.stats.executed_instructions,
                        );
                        if let Some(previous) = counts {
                            assert_eq!(actual, previous, "{options:?}");
                        }
                        counts = Some(actual);
                    }
                }
            }
        }
    }
}

pub(super) fn exchange_program(global: bool, cells: usize, index: usize) -> ContinuationProgram {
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
                            left_stack: false,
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
                                left_stack: false,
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
                        left_stack: false,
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
                        left_stack: false,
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

#[test]
fn experimental_array_portal_shared_kernel_keeps_exchange_for_other_arrays() {
    let original = exchange_program(true, 257, 256);
    let other = AggregateRegion::Global(GlobalId::new(1));
    let mut globals = original.globals().to_vec();
    globals.push(crate::GlobalDescriptor::aggregate(GlobalId::new(1), 257));
    let mut continuations = original.continuations().to_vec();
    for c in &mut continuations {
        let mut terminator = c.terminator().clone();
        if c.id() == id(5)
            && let Terminator::AggregateStore { destination, .. } = &mut terminator
        {
            *destination = other;
        }
        if c.id() == id(6)
            && let Terminator::AggregateLoad { source, .. } = &mut terminator
        {
            *source = other;
        }
        *c = Continuation::new(c.id(), c.function(), c.body().to_vec(), terminator);
    }
    // Discover the read/write-only array before the array that uses exchange.
    // Both arrays still execute through the same global resolver.
    continuations.sort_by_key(|c| !matches!(c.id().get(), 5 | 6));
    let program = ContinuationProgram::new_with_globals(
        original.main(),
        globals,
        original.functions().to_vec(),
        continuations,
    )
    .unwrap();
    for static_frames in [false, true] {
        for nibble_transfer in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &program,
                AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    nibble_transfer,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            for value in [0, 255] {
                let input = [0, 1, value];
                let mut expected = Vec::new();
                crate::run_continuations_with_io(
                    &program,
                    &mut &input[..],
                    &mut expected,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                let mut counts = None;
                for disabled in [false, true] {
                    let run = bf_interpreter::run_with_options(
                        &source,
                        &input,
                        bf_interpreter::RunOptions {
                            collect_stats: true,
                            disable_clear: disabled,
                            disable_scan: disabled,
                            disable_transfer: disabled,
                            disable_countdown: disabled,
                            disable_remote_transfer: disabled,
                            disable_compare: disabled,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(run.output, expected);
                    let current = (
                        run.stats.executed_rle_instructions,
                        run.stats.executed_instructions,
                    );
                    if let Some(previous) = counts {
                        assert_eq!(current, previous);
                    }
                    counts = Some(current);
                }
            }
        }
    }
}

#[test]
fn experimental_array_portal_exchange_smoke() {
    for (cells, index) in [
        (1, 0),
        (17, 16),
        (257, 255),
        (257, 256),
        (4096, 4095),
        (4097, 4096),
        (65536, 32768),
        (65536, 65534),
        (65536, 65535),
    ] {
        for global in [true, false] {
            if !global && cells == 65536 {
                continue;
            }
            for fixed in [false, true] {
                for digits in [false, true] {
                    let program = exchange_program(global, cells, index);
                    let options = AbiCodegenOptions {
                        left_stack: false,
                        array_portal: true,
                        static_frames: fixed,
                        nibble_transfer: digits,
                        anchor_bank: digits,
                        unlimited_tape: true,
                        ..Default::default()
                    };
                    let bf = lower_continuations_with_codegen_options(&program, options).unwrap();
                    let mut source = Vec::new();
                    bf.write_compressed_source(&mut source).unwrap();
                    for value in [0, 255] {
                        let input = [index as u8, (index >> 8) as u8, value];
                        let result = bf_interpreter::run_with_options(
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
                            result.output,
                            [211, value, value, 0, 77, input[0], input[1]],
                            "global={global}, cells={cells}, index={index}, options={options:?}"
                        );
                        if cells == 257
                            && index == 256
                            && value == 255
                            && (global || (!fixed && !digits))
                        {
                            // The new marker scans must retain exact logical
                            // counters when recognized by the native runner.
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
                            assert_eq!(rle.output, result.output);
                            assert_eq!(
                                rle.stats.executed_rle_instructions,
                                result.stats.executed_rle_instructions
                            );
                            assert_eq!(
                                rle.stats.executed_instructions,
                                result.stats.executed_instructions
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn experimental_array_portal_compact_struct_clear_uses_its_own_geometry() {
    let main = FunctionId::new(0);
    let aggregate = crate::FrameAggregateId::new(0);
    let local = |index| Address::ArrayElement {
        array: AggregateRegion::Frame(aggregate),
        index,
    };
    let index = Address::Frame(FrameSlot::new(0));
    let result = Address::Frame(FrameSlot::new(1));
    let program = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::new(
            GlobalId::new(0),
            ValueType::Array(1),
        )],
        vec![FunctionDescriptor::new_aggregates(
            main,
            vec![],
            2,
            vec![crate::FrameAggregateDescriptor::new(aggregate, 64)],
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
                        dst: index,
                        value: 0,
                    },
                    FrameInstruction::Set {
                        dst: local(0),
                        value: 127,
                    },
                    FrameInstruction::Set {
                        dst: local(1),
                        value: 128,
                    },
                    FrameInstruction::Set {
                        dst: local(32),
                        value: 77,
                    },
                    FrameInstruction::Set {
                        dst: local(33),
                        value: 88,
                    },
                    FrameInstruction::Set {
                        dst: local(0),
                        value: 0,
                    },
                    FrameInstruction::Set {
                        dst: local(1),
                        value: 0,
                    },
                    FrameInstruction::Output { src: local(0) },
                    FrameInstruction::Output { src: local(1) },
                    FrameInstruction::Output { src: local(32) },
                    FrameInstruction::Output { src: local(33) },
                ],
                Terminator::ArrayLoad {
                    array: AggregateRegion::Global(GlobalId::new(0)),
                    index,
                    destination: result,
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![FrameInstruction::Output { src: result }],
                Terminator::Halt,
            ),
        ],
    )
    .unwrap();
    for static_frames in [false, true] {
        for extras in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &program,
                AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    nibble_transfer: extras,
                    anchor_bank: extras,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            let run = bf_interpreter::run_with_options(&source, &[], Default::default()).unwrap();
            assert_eq!(run.output, [0, 0, 77, 88, 0]);
        }
    }
}

#[test]
fn experimental_array_portal_mixes_local_byte_and_global_nibble_operations() {
    let original = exchange_program(false, 17, 16);
    let main = original.main();
    let region = AggregateRegion::Global(GlobalId::new(0));
    let slot = |n| Address::Frame(FrameSlot::new(n));
    let offset = LogicalOffset::new(slot(0), slot(1));
    let mut continuations = original.continuations().to_vec();
    let last = continuations.iter_mut().find(|c| c.id() == id(7)).unwrap();
    *last = Continuation::new(
        last.id(),
        main,
        last.body().to_vec(),
        Terminator::AggregateExchange {
            region,
            offset,
            source: slot(2),
            destination: slot(2),
            return_to: id(8),
        },
    );
    continuations.extend([
        Continuation::new(
            id(8),
            main,
            vec![FrameInstruction::Output { src: slot(2) }],
            Terminator::AggregateStore {
                destination: region,
                offset,
                source: ValueOperand::Cell(slot(3)),
                cells: 1,
                return_to: id(9),
            },
        ),
        Continuation::new(
            id(9),
            main,
            vec![],
            Terminator::AggregateLoad {
                source: region,
                offset,
                destination: ValueOperand::Cell(slot(3)),
                cells: 1,
                return_to: id(10),
            },
        ),
        Continuation::new(
            id(10),
            main,
            vec![FrameInstruction::Output { src: slot(3) }],
            Terminator::Halt,
        ),
    ]);
    let program = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::aggregate(GlobalId::new(0), 17)],
        original.functions().to_vec(),
        continuations,
    )
    .unwrap();
    for static_frames in [false, true] {
        let bf = lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                left_stack: false,
                array_portal: true,
                static_frames,
                nibble_transfer: true,
                anchor_bank: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut source = Vec::new();
        crate::optimize_bf(&bf)
            .write_compressed_source(&mut source)
            .unwrap();
        for new in [0, 255] {
            let result =
                bf_interpreter::run_with_options(&source, &[16, 0, new], Default::default())
                    .unwrap();
            assert_eq!(result.output, [211, new, new, 0, 77, 16, 0, 0, 77]);
        }
    }
}

#[test]
fn experimental_array_portal_recursion_and_aggregate_fallback() {
    let source = r"cell[256] arena;
cell marker;
struct Triple { cell a; cell b; cell c; }
Triple[256] triples;

cell recurse(cell depth) {
    cell[256] local;
    cell index = input();
    local[index] = depth + 10;
    arena[index] = depth + 40;
    cell old = arena[index];
    if (depth != 0) {
        cell next = recurse(depth - 1);
        output(next);
    }
    output(local[index]);
    return old;
}

void fixed_local(cell index) {
    cell[256] local;
    marker = 7;
    local[index] = 83;
    output(local[index]);
    output(marker);
}

void main() {
    cell index = input();
    fixed_local(index);
    Triple value;
    value.a = 11;
    value.b = 12;
    value.c = 13;
    triples[index] = value;
    Triple loaded = triples[index];
    output(loaded.a);
    output(loaded.b);
    output(loaded.c);
    triples[index].a = 91;
    output(triples[index].a);
    Triple again = triples[index];
    output(again.a);
    output(again.b);
    output(again.c);
    output(recurse(2));
}
";
    let program = crate::lower_source(source).unwrap();
    let input = [85, 16, 255, 0];
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &program,
        &mut &input[..],
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for static_frames in [false, true] {
        for extras in [false, true] {
            for region_emission in [false, true] {
                let options = AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    region_emission,
                    nibble_transfer: extras,
                    anchor_bank: extras,
                    unlimited_tape: true,
                    ..Default::default()
                };
                let bf = lower_continuations_with_codegen_options(&program, options).unwrap();
                let mut source = Vec::new();
                bf.write_compressed_source(&mut source).unwrap();
                let result = bf_interpreter::run_with_options(
                    &source,
                    &input,
                    bf_interpreter::RunOptions {
                        unbounded_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(result.output, expected, "options={options:?}");
            }
        }
    }
}

#[test]
fn experimental_array_portal_local_workspace_coexists_with_aggregate_fallback() {
    let source = r"struct Triple { cell a; cell b; cell c; }
cell marker;
void fixed(cell index) {
    Triple[256] local;
    Triple value;
    value.a = 90; value.b = 91; value.c = 92;
    marker = 3;
    local[index] = value;
    output(local[index].a);
    local[index].b = 93;
    Triple after = local[index];
    output(after.a); output(after.b); output(after.c);
    output(local[index].b);
}
void visit(cell depth, cell index) {
    Triple[256] local;
    Triple value;
    value.a = depth + 10;
    value.b = depth + 20;
    value.c = depth + 30;
    local[index] = value;
    output(local[index].a);
    local[index].b = depth + 40;
    marker = depth;
    if (depth != 0) { visit(depth - 1, index); }
    Triple after = local[index];
    output(after.a); output(after.b); output(after.c);
    output(local[index].b);
    local[index] = value;
    output(local[index].b);
}
void main() { cell index = input(); fixed(index); visit(2, index); }
";
    let program = crate::lower_source(source).unwrap();
    // Index 85 crosses the 256-cell page boundary inside a Triple. The
    // scalar kernel temporarily borrows flags between aggregate accesses.
    for index in [0, 85, 255] {
        let input = [index];
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &program,
            &mut &input[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        for static_frames in [false, true] {
            for region_emission in [false, true] {
                let options = AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    region_emission,
                    nibble_transfer: true,
                    anchor_bank: true,
                    unlimited_tape: true,
                    ..Default::default()
                };
                let bf = lower_continuations_with_codegen_options(&program, options).unwrap();
                let mut source = Vec::new();
                bf.write_compressed_source(&mut source).unwrap();
                let result = bf_interpreter::run_with_options(
                    &source,
                    &input,
                    bf_interpreter::RunOptions {
                        unbounded_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    result.output, expected,
                    "index={index}, options={options:?}"
                );
            }
        }
    }
}

#[test]
fn experimental_array_portal_preserves_abi_value_and_rle_counts() {
    for global in [false, true] {
        let original = exchange_program(global, 17, 16);
        let continuations = original
            .continuations()
            .iter()
            .map(|c| {
                let mut body = c.body().to_vec();
                if c.id() == id(1) {
                    body.insert(
                        0,
                        FrameInstruction::Set {
                            dst: Address::ArrayElement {
                                array: AggregateRegion::Outbox,
                                index: 0,
                            },
                            value: 77,
                        },
                    );
                    body.insert(
                        0,
                        FrameInstruction::Set {
                            dst: Address::AbiValue,
                            value: 143,
                        },
                    );
                }
                body.push(FrameInstruction::Output {
                    src: Address::AbiValue,
                });
                body.push(FrameInstruction::Output {
                    src: Address::ArrayElement {
                        array: AggregateRegion::Outbox,
                        index: 0,
                    },
                });
                Continuation::new(c.id(), c.function(), body, c.terminator().clone())
            })
            .collect();
        let program = ContinuationProgram::new_with_globals(
            original.main(),
            original.globals().to_vec(),
            original
                .functions()
                .iter()
                .map(|f| {
                    FunctionDescriptor::new_aggregates(
                        f.id(),
                        f.parameter_locations().to_vec(),
                        f.frame_slots(),
                        f.frame_aggregates().to_vec(),
                        1,
                        f.return_type(),
                        f.entry(),
                    )
                })
                .collect(),
            continuations,
        )
        .unwrap();
        for static_frames in [false, true] {
            for nibble_transfer in [false, true] {
                let bf = lower_continuations_with_codegen_options(
                    &program,
                    AbiCodegenOptions {
                        left_stack: false,
                        array_portal: true,
                        static_frames,
                        nibble_transfer,
                        anchor_bank: nibble_transfer,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut source = Vec::new();
                crate::optimize_bf(&bf)
                    .write_compressed_source(&mut source)
                    .unwrap();
                for new in [0, 255] {
                    let input = [16, 0, new];
                    let mut expected = Vec::new();
                    crate::run_continuations_with_io(
                        &program,
                        &mut &input[..],
                        &mut expected,
                        Default::default(),
                        |_| {},
                    )
                    .unwrap();
                    let native = bf_interpreter::run_with_options(
                        &source,
                        &input,
                        bf_interpreter::RunOptions {
                            collect_stats: true,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    let rle = bf_interpreter::run_with_options(
                        &source,
                        &input,
                        bf_interpreter::RunOptions {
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
                        native.output, expected,
                        "global={global}, static={static_frames}, nibble={nibble_transfer}"
                    );
                    assert_eq!(rle.output, expected);
                    assert_eq!(
                        native.stats.executed_rle_instructions,
                        rle.stats.executed_rle_instructions
                    );
                    assert_eq!(
                        native.stats.executed_instructions,
                        rle.stats.executed_instructions
                    );
                }
            }
        }
    }
}

#[test]
fn experimental_array_portal_shared_pull_preserves_aliases_and_rejects_mixed_recipes() {
    for nonuniform in [false, true] {
        let original = exchange_program(true, 257, 16);
        let continuations = original
            .continuations()
            .iter()
            .map(|c| {
                let mut terminator = c.terminator().clone();
                if let Terminator::AggregateStore {
                    destination,
                    return_to,
                    ..
                } = terminator
                {
                    // The index and write value share a live source. Both snapshots
                    // must see it before the payload changes; the final output
                    // still observes the original index.
                    terminator = Terminator::ArrayStore {
                        array: destination,
                        index: Address::Frame(FrameSlot::new(0)),
                        value: Address::Frame(FrameSlot::new(0)),
                        return_to,
                    };
                }
                if nonuniform
                    && c.id() == id(6)
                    && let Terminator::AggregateLoad { offset, .. } = &mut terminator
                {
                    offset.low = Address::Frame(FrameSlot::new(2));
                }
                Continuation::new(c.id(), c.function(), c.body().to_vec(), terminator)
            })
            .collect();
        let program = ContinuationProgram::new_with_globals(
            original.main(),
            original.globals().to_vec(),
            original.functions().to_vec(),
            continuations,
        )
        .unwrap();
        for static_frames in [false, true] {
            let annotated = lower_continuations_with_profile_and_codegen_options(
                &program,
                ProfileGranularity::Abi,
                AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    ..Default::default()
                },
            )
            .unwrap();
            let artifact = optimize_annotated_bf(&annotated).profile_artifact(true);
            let pulls = artifact
                .map
                .sites
                .iter()
                .any(|s| s.stable_key.starts_with("abi.portal.scalar.request.pull."));
            let dedicated =
                std::env::var("BFC_EVAL_ARRAY_PORTAL_PROTOCOL").as_deref() == Ok("dedicated");
            assert_eq!(pulls, static_frames && !nonuniform && !dedicated);
            for value in [0, 255] {
                let input = [16, 0, value];
                let mut expected = Vec::new();
                crate::run_continuations_with_io(
                    &program,
                    &mut &input[..],
                    &mut expected,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                let native = bf_interpreter::run_with_options(
                    artifact.source.as_bytes(),
                    &input,
                    bf_interpreter::RunOptions {
                        collect_stats: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let rle = bf_interpreter::run_with_options(
                    artifact.source.as_bytes(),
                    &input,
                    bf_interpreter::RunOptions {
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
                assert_eq!(native.output, expected);
                assert_eq!(rle.output, expected);
                assert_eq!(
                    native.stats.executed_rle_instructions,
                    rle.stats.executed_rle_instructions
                );
                assert_eq!(
                    native.stats.executed_instructions,
                    rle.stats.executed_instructions
                );
            }
        }
    }
}

#[test]
fn experimental_array_portal_caller_bits_preserve_live_indices_and_all_byte_patterns() {
    let main = FunctionId::new(0);
    let array = AggregateRegion::Global(GlobalId::new(0));
    let low = Address::Frame(FrameSlot::new(0));
    let high = Address::Frame(FrameSlot::new(1));
    let result = Address::Frame(FrameSlot::new(2));
    // Both indices remain live after the store and load. The low index must
    // be rebuilt from its bits; the zero high byte must stay zero.
    let program = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::aggregate(GlobalId::new(0), 256)],
        vec![FunctionDescriptor::new(
            main,
            vec![],
            3,
            ValueType::Void,
            id(1),
        )],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![
                    FrameInstruction::Input { dst: low },
                    FrameInstruction::Copy {
                        src: low,
                        dst: result,
                    },
                ],
                Terminator::AggregateStore {
                    destination: array,
                    offset: LogicalOffset::new(low, high),
                    source: ValueOperand::Cell(result),
                    cells: 1,
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![],
                Terminator::AggregateLoad {
                    source: array,
                    offset: LogicalOffset::new(low, high),
                    destination: ValueOperand::Cell(result),
                    cells: 1,
                    return_to: id(3),
                },
            ),
            Continuation::new(
                id(3),
                main,
                vec![
                    FrameInstruction::Output { src: result },
                    FrameInstruction::Output { src: low },
                    FrameInstruction::Output { src: high },
                ],
                Terminator::Halt,
            ),
        ],
    )
    .unwrap();
    for static_frames in [false, true] {
        let bf = lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                left_stack: false,
                array_portal: true,
                static_frames,
                nibble_transfer: true,
                anchor_bank: false,
                ..Default::default()
            },
        )
        .unwrap();
        let mut source = Vec::new();
        crate::optimize_bf(&bf)
            .write_compressed_source(&mut source)
            .unwrap();
        for value in 0..=u8::MAX {
            let native = bf_interpreter::run_with_options(
                &source,
                &[value],
                bf_interpreter::RunOptions {
                    collect_stats: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let rle = bf_interpreter::run_with_options(
                &source,
                &[value],
                bf_interpreter::RunOptions {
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
                native.output,
                [value, value, 0],
                "fixed={static_frames}, value={value}"
            );
            assert_eq!(rle.output, native.output);
            assert_eq!(
                native.stats.executed_rle_instructions,
                rle.stats.executed_rle_instructions
            );
            assert_eq!(
                native.stats.executed_instructions,
                rle.stats.executed_instructions
            );
        }
    }
}

#[test]
fn experimental_array_portal_uniform_response_preserves_zero_store_and_aliases() {
    for uniform in [false, true] {
        for stores in [false, true] {
            for destination in [2, 3] {
                let original = exchange_program(true, 256, 16);
                let slot = |n| Address::Frame(FrameSlot::new(n));
                let nodes = original
                    .continuations()
                    .iter()
                    .map(|c| {
                        let body = c
                            .body()
                            .iter()
                            .map(|i| match i {
                                FrameInstruction::Output { src } if uniform && *src == slot(3) => {
                                    FrameInstruction::Output {
                                        src: slot(destination),
                                    }
                                }
                                other => other.clone(),
                            })
                            .chain(
                                (c.id() == id(6))
                                    .then_some(FrameInstruction::Output { src: slot(2) }),
                            )
                            .collect();
                        let mut t = c.terminator().clone();
                        match &mut t {
                            Terminator::AggregateLoad {
                                destination: dst, ..
                            } if uniform => *dst = ValueOperand::Cell(slot(destination)),
                            Terminator::AggregateExchange {
                                destination: dst, ..
                            } if uniform => *dst = slot(destination),
                            Terminator::AggregateStore { return_to, .. } if !stores => {
                                t = Terminator::Goto { target: *return_to }
                            }
                            _ => {}
                        }
                        Continuation::new(c.id(), c.function(), body, t)
                    })
                    .collect();
                let program = ContinuationProgram::new_with_globals(
                    original.main(),
                    original.globals().to_vec(),
                    original.functions().to_vec(),
                    nodes,
                )
                .unwrap();
                for static_frames in [false, true] {
                    for nibble_transfer in [false, true] {
                        let annotated = lower_continuations_with_profile_and_codegen_options(
                            &program,
                            ProfileGranularity::Abi,
                            AbiCodegenOptions {
                                left_stack: false,
                                array_portal: true,
                                static_frames,
                                nibble_transfer,
                                anchor_bank: true,
                                ..Default::default()
                            },
                        )
                        .unwrap();
                        let artifact = optimize_annotated_bf(&annotated).profile_artifact(true);
                        let fusion = matches!(
                            std::env::var("BFC_EVAL_ARRAY_PORTAL_PROTOCOL")
                                .unwrap_or_else(|_| "local-combined".into())
                                .as_str(),
                            "local-fused" | "local-combined"
                        );
                        assert_eq!(
                            artifact
                                .map
                                .sites
                                .iter()
                                .any(|s| s.stable_key == "abi.portal.scalar.response.direct"),
                            fusion && uniform && static_frames
                        );
                        for value in [0, 255] {
                            let input = [16, 0, value];
                            let mut expected = Vec::new();
                            crate::run_continuations_with_io(
                                &program,
                                &mut &input[..],
                                &mut expected,
                                Default::default(),
                                |_| {},
                            )
                            .unwrap();
                            let mut counts = None;
                            for disabled in [false, true] {
                                let result = bf_interpreter::run_with_options(
                                    artifact.source.as_bytes(),
                                    &input,
                                    bf_interpreter::RunOptions {
                                        collect_stats: true,
                                        disable_clear: disabled,
                                        disable_scan: disabled,
                                        disable_transfer: disabled,
                                        disable_countdown: disabled,
                                        disable_remote_transfer: disabled,
                                        disable_compare: disabled,
                                        ..Default::default()
                                    },
                                )
                                .unwrap();
                                assert_eq!(
                                    result.output, expected,
                                    "uniform={uniform}, stores={stores}, dst={destination}, fixed={static_frames}, nibble={nibble_transfer}"
                                );
                                let logical = (
                                    result.stats.executed_rle_instructions,
                                    result.stats.executed_instructions,
                                );
                                if let Some(previous) = counts {
                                    assert_eq!(logical, previous);
                                }
                                counts = Some(logical);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn experimental_array_portal_many_mailboxes_reuse_saved_pcs_and_zero_landings() {
    // Nine arrays exercise a four-bit, non-power-of-two local return tree.
    // Repeated requests reuse every mailbox's saved PC and response packet.
    let mut source = String::new();
    for i in 0..9 {
        source.push_str(&format!("cell[17] data{i}; "));
    }
    source.push_str("void main() { cell go=input(); while(go) { cell i=input(); cell v=input(); ");
    for i in 0..9 {
        source.push_str(&format!("data{i}[i]=v+{i}; output(data{i}[i]); "));
    }
    source.push_str("go=input(); } }");
    let program = crate::lower_source(&source).unwrap();
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for (index, value) in [(0, 0u8), (16, 255), (3, 17), (0, 255), (16, 0)] {
        input.extend([1, index, value]);
        expected.extend((0..9).map(|i| value.wrapping_add(i)));
    }
    input.push(0);
    for static_frames in [false, true] {
        for nibble_transfer in [false, true] {
            let annotated = lower_continuations_with_profile_and_codegen_options(
                &program,
                ProfileGranularity::Abi,
                AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    nibble_transfer,
                    anchor_bank: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let artifact = optimize_annotated_bf(&annotated).profile_artifact(true);
            let mut logical = None;
            for disabled in [false, true] {
                let result = bf_interpreter::run_with_options(
                    artifact.source.as_bytes(),
                    &input,
                    bf_interpreter::RunOptions {
                        collect_stats: true,
                        disable_clear: disabled,
                        disable_scan: disabled,
                        disable_transfer: disabled,
                        disable_countdown: disabled,
                        disable_remote_transfer: disabled,
                        disable_compare: disabled,
                        profile: Some(bf_interpreter::ProfileOptions {
                            map: artifact.map.clone(),
                            mode: bf_interpreter::ProfileMode::Counters,
                        }),
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    result.output, expected,
                    "fixed={static_frames}, bits={nibble_transfer}"
                );
                let counts = (
                    result.stats.executed_rle_instructions,
                    result.stats.executed_instructions,
                );
                if let Some(previous) = logical {
                    assert_eq!(counts, previous);
                }
                logical = Some(counts);
                if static_frames
                    && std::env::var("BFC_EVAL_ARRAY_PORTAL_PROTOCOL").as_deref()
                        == Ok("local-shared")
                {
                    let profile = result.profile.unwrap();
                    let total = |key: &str| {
                        profile
                            .sites
                            .iter()
                            .filter(|s| {
                                artifact
                                    .map
                                    .sites
                                    .iter()
                                    .find(|m| m.id == s.site)
                                    .unwrap()
                                    .stable_key
                                    == key
                            })
                            .map(|s| s.counters.rle_instructions)
                            .sum::<u64>()
                    };
                    assert!(total("abi.portal.scalar.local.return") > 0);
                    assert_eq!(total("abi.portal.scalar.mailbox.return"), 0);
                }
            }
        }
    }
}

#[test]
fn experimental_array_portal_saved_sixteen_bit_pc_dispatches_in_place() {
    let original = exchange_program(true, 17, 16);
    let mut continuations = original.continuations().to_vec();
    // Keep enough real dispatcher entries to require all sixteen PC bits.
    // Sparse logical IDs alone would still receive a short dense encoding.
    let used = continuations.iter().map(|c| c.id()).collect::<HashSet<_>>();
    for n in 1..=32768 {
        if !used.contains(&id(n)) {
            continuations.push(Continuation::new(
                id(n),
                original.main(),
                vec![],
                Terminator::Halt,
            ));
        }
    }
    let program = ContinuationProgram::new_with_globals(
        original.main(),
        original.globals().to_vec(),
        original.functions().to_vec(),
        continuations,
    )
    .unwrap();
    let annotated = lower_continuations_with_profile_and_codegen_options(
        &program,
        ProfileGranularity::Abi,
        AbiCodegenOptions {
            left_stack: false,
            array_portal: true,
            static_frames: true,
            region_emission: false,
            nibble_transfer: true,
            anchor_bank: true,
            unlimited_tape: true,
            ..Default::default()
        },
    )
    .unwrap();
    let artifact = optimize_annotated_bf(&annotated).profile_artifact(true);
    assert!(
        artifact
            .map
            .sites
            .iter()
            .any(|s| s.stable_key == "abi.dispatch.bits"
                && s.attributes.get("pc_bits").is_some_and(|bits| bits == "16"))
    );
    let mut counts = None;
    for disabled in [false, true] {
        let result = bf_interpreter::run_with_options(
            artifact.source.as_bytes(),
            &[16, 0, 255],
            bf_interpreter::RunOptions {
                collect_stats: true,
                unbounded_tape: true,
                disable_clear: disabled,
                disable_scan: disabled,
                disable_transfer: disabled,
                disable_countdown: disabled,
                disable_remote_transfer: disabled,
                disable_compare: disabled,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.output, [211, 255, 255, 0, 77, 16, 0]);
        let logical = (
            result.stats.executed_rle_instructions,
            result.stats.executed_instructions,
        );
        if let Some(previous) = counts {
            assert_eq!(logical, previous);
        }
        counts = Some(logical);
    }
}

#[test]
fn experimental_array_portal_reuses_free_ids_at_u16_limit() {
    let original = exchange_program(true, 17, 16);
    let f = original.function(original.main()).unwrap();
    let functions = vec![FunctionDescriptor::new_aggregates(
        f.id(),
        f.parameter_locations().to_vec(),
        f.frame_slots(),
        f.frame_aggregates().to_vec(),
        f.outbox_cells(),
        f.return_type(),
        id(u16::MAX),
    )];
    let continuations = original
        .continuations()
        .iter()
        .map(|c| {
            Continuation::new(
                if c.id() == id(1) {
                    id(u16::MAX)
                } else {
                    c.id()
                },
                c.function(),
                c.body().to_vec(),
                c.terminator().clone(),
            )
        })
        .collect();
    let program = ContinuationProgram::new_with_globals(
        original.main(),
        original.globals().to_vec(),
        functions,
        continuations,
    )
    .unwrap();
    for nibble_transfer in [false, true] {
        let bf = lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                left_stack: false,
                array_portal: true,
                nibble_transfer,
                ..Default::default()
            },
        )
        .unwrap();
        let mut source = Vec::new();
        bf.write_compressed_source(&mut source).unwrap();
        assert_eq!(
            bf_interpreter::run(&source, &[16, 0, 255]).unwrap(),
            [211, 255, 255, 0, 77, 16, 0]
        );
    }
}

#[test]
fn scalar_portal_region_terminal_arms_keep_their_fixed_caller_origin() {
    let p = crate::lower_source(
        "cell[32] a; cell[32] b;
         void visit(cell i) {
             if (i) { a[i] = i; } else { b[i] = i + 17; }
             output(a[i]); output(b[i]); output(i);
         }
         void main() { visit(input()); visit(input()); }",
    )
    .unwrap();
    for static_frames in [false, true] {
        for extras in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &p,
                AbiCodegenOptions {
                    left_stack: false,
                    array_portal: true,
                    static_frames,
                    nibble_transfer: extras,
                    anchor_bank: extras,
                    inplace_compare: extras,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut code = Vec::new();
            crate::optimize_bf(&bf)
                .write_compressed_source(&mut code)
                .unwrap();
            for input in [[0, 31], [31, 0], [1, 2]] {
                let mut expected = Vec::new();
                crate::run_continuations_with_io(
                    &p,
                    &mut &input[..],
                    &mut expected,
                    Default::default(),
                    |_| {},
                )
                .unwrap();
                let mut counts = None;
                for rle in [false, true] {
                    let run = bf_interpreter::run_with_options(
                        &code,
                        &input,
                        bf_interpreter::RunOptions {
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
                        run.output, expected,
                        "static={static_frames}, extras={extras}, input={input:?}, rle={rle}"
                    );
                    let current = (
                        run.stats.executed_rle_instructions,
                        run.stats.executed_instructions,
                    );
                    if let Some(previous) = counts {
                        assert_eq!(current, previous);
                    }
                    counts = Some(current);
                }
            }
        }
    }
}
