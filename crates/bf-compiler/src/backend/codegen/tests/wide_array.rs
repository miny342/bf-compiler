use super::*;
use crate::GlobalDescriptor;

fn program(index: usize) -> ContinuationProgram {
    let main = FunctionId::new(0);
    let g = AggregateRegion::Global(GlobalId::new(0));
    let a = AggregateRegion::Frame(crate::FrameAggregateId::new(0));
    let at = |array, index| Address::ArrayElement { array, index };
    let lanes = [
        Address::Frame(FrameSlot::new(0)),
        Address::Frame(FrameSlot::new(1)),
        Address::Frame(FrameSlot::new(2)),
    ];
    let offset = LogicalOffset::wide(lanes[0], lanes[1], lanes[2]);
    let reset = || {
        lanes
            .iter()
            .enumerate()
            .map(|(n, &dst)| FrameInstruction::Set {
                dst,
                value: (index >> (n * 8)) as u8,
            })
            .collect::<Vec<_>>()
    };
    let mut init = reset();
    init.extend(
        [255, 0, 127]
            .into_iter()
            .enumerate()
            .map(|(n, value)| FrameInstruction::Set {
                dst: at(a, n),
                value,
            }),
    );
    init.extend(
        [(index - 1, 93), (index + 3, 107)]
            .into_iter()
            .map(|(i, value)| FrameInstruction::Set {
                dst: at(g, i),
                value,
            }),
    );
    let mut before = lanes
        .iter()
        .map(|&src| FrameInstruction::Output { src })
        .collect::<Vec<_>>();
    before.extend(reset());
    before.push(FrameInstruction::Set {
        dst: Address::AbiValue,
        value: 211,
    });
    let mut observed = lanes
        .iter()
        .map(|&src| FrameInstruction::Output { src })
        .collect::<Vec<_>>();
    observed.push(FrameInstruction::Output {
        src: Address::AbiValue,
    });
    observed.extend((0..3).map(|i| FrameInstruction::Output { src: at(a, i) }));
    observed.extend(
        [index - 1, index + 3]
            .into_iter()
            .map(|i| FrameInstruction::Output { src: at(g, i) }),
    );
    ContinuationProgram::new_with_globals(
        main,
        vec![GlobalDescriptor::aggregate(GlobalId::new(0), 131072)],
        vec![FunctionDescriptor::new_aggregates(
            main,
            vec![],
            3,
            vec![crate::FrameAggregateDescriptor::new(
                crate::FrameAggregateId::new(0),
                3,
            )],
            0,
            ValueType::Void,
            id(1),
        )],
        vec![
            Continuation::new(
                id(1),
                main,
                init,
                Terminator::AggregateStore {
                    destination: g,
                    offset,
                    source: ValueOperand::aggregate(a, 3),
                    cells: 3,
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                before,
                Terminator::AggregateLoad {
                    source: g,
                    offset,
                    destination: ValueOperand::aggregate(a, 3),
                    cells: 3,
                    return_to: id(3),
                },
            ),
            Continuation::new(id(3), main, observed, Terminator::Halt),
        ],
    )
    .unwrap()
}

#[test]
fn wide_portals_preserve_offsets_live_abi_and_bank_crossing_spans() {
    for index in [255, 65534, 65535, 65536, 131068] {
        let p = program(index);
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &p,
            &mut &b""[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        for static_frames in [false, true] {
            for nibble_transfer in [false, true] {
                for left_stack in [false, true] {
                    let bf = lower_continuations_with_codegen_options(
                        &p,
                        AbiCodegenOptions {
                            left_stack,
                            unlimited_tape: true,
                            static_frames,
                            nibble_transfer,
                            anchor_bank: nibble_transfer,
                            inplace_compare: nibble_transfer,
                            ..Default::default()
                        },
                    )
                    .unwrap_or_else(|e| {
                        panic!(
                            "index={index}, static={static_frames}, nibble={nibble_transfer}: {e:?}"
                        )
                    });
                    let mut source = Vec::new();
                    bf.write_compressed_source(&mut source).unwrap();
                    let run = bf_interpreter::run_with_options(
                        &source,
                        b"",
                        bf_interpreter::RunOptions {
                            unbounded_tape: true,
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(
                        run.output, expected,
                        "index={index}, static={static_frames}, nibble={nibble_transfer}"
                    );
                }
            }
        }
    }
}

#[test]
fn full_24_bit_global_indices_work_with_byte_and_bit_dispatch() {
    let p=crate::lower_source("cell[256][256][256] g;void main(){cell b=input();cell p=input();cell s=input();g[b][p][s]=127;output(g[b][p][s]);}").unwrap();
    for (bit_pc, left_stack) in [(false, false), (true, false), (true, true)] {
        for nibble_transfer in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &p,
                AbiCodegenOptions {
                    bit_pc,
                    left_stack,
                    nibble_transfer,
                    static_frames: false,
                    unlimited_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            let run = bf_interpreter::run_with_options(
                &source,
                &[255, 255, 255],
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(run.output, [127], "bit={bit_pc} nibble={nibble_transfer}");
        }
    }
}

#[test]
fn wide_source_lowering_handles_odd_strides_prefixes_and_general_spans() {
    let cases: &[(&str, &[u8])] = &[
        (
            "struct S{cell prefix;cell[3][200][200] g;cell suffix;}S object;cell tail;void main(){object.prefix=91;object.suffix=92;tail=93;cell b=input();cell p=input();cell s=input();object.g[b][p][s]=input();output(object.g[b][p][s]);output(object.prefix);output(object.suffix);output(tail);}",
            &[2, 199, 199, 255],
        ),
        (
            "cell[2][256][256] g;void main(){cell b=input();cell p=input();cell s=input();cell[5] a;a[0]=255;a[1]=0;a[2]=127;a[3]=1;a[4]=254;store(g[b][p][s],a);a[0]=0;load(a,g[b][p][s]);output(a[0]);output(a[1]);output(a[2]);output(a[3]);output(a[4]);}",
            &[0, 255, 254],
        ),
    ];
    for &(source, input) in cases {
        let p = crate::lower_source(source).unwrap();
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &p,
            &mut &input[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        for (bit_pc, left_stack) in [(false, false), (true, false), (true, true)] {
            for nibble_transfer in [false, true] {
                let bf = lower_continuations_with_codegen_options(
                    &p,
                    AbiCodegenOptions {
                        bit_pc,
                        left_stack,
                        nibble_transfer,
                        unlimited_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut encoded = Vec::new();
                bf.write_compressed_source(&mut encoded).unwrap();
                let actual = bf_interpreter::run_unbounded(&encoded, input).unwrap();
                assert_eq!(actual, expected, "bit={bit_pc} nibble={nibble_transfer}");
            }
        }
    }
}

#[test]
fn wide_aggregate_resumes_preserve_live_outboxes_and_shifted_destinations() {
    let outbox = |index| Address::ArrayElement {
        array: AggregateRegion::Outbox,
        index,
    };
    for destination_offset in [None, Some(0), Some(1), Some(3)] {
        for keep_offsets in [false, true] {
            let p = program(65535);
            let mut bodies = p
                .continuations()
                .iter()
                .map(|c| c.body().to_vec())
                .collect::<Vec<_>>();
            let mut terms = p
                .continuations()
                .iter()
                .map(|c| c.terminator().clone())
                .collect::<Vec<_>>();
            for i in 0..7 {
                bodies[0].push(FrameInstruction::Set {
                    dst: outbox(i),
                    value: 17 + i as u8,
                });
            }
            if let Some(offset) = destination_offset {
                let Terminator::AggregateLoad { destination, .. } = &mut terms[1] else {
                    unreachable!()
                };
                *destination = ValueOperand::Aggregate {
                    region: AggregateRegion::Outbox,
                    offset,
                    cells: 3,
                };
                for i in &mut bodies[2] {
                    if let FrameInstruction::Output {
                        src: Address::ArrayElement { array, index },
                    } = i
                        && matches!(array, AggregateRegion::Frame(_))
                    {
                        *array = AggregateRegion::Outbox;
                        *index += offset;
                    }
                }
            }
            if !keep_offsets {
                for body in &mut bodies[1..] {
                    body.retain(|i| {
                        !matches!(
                            i,
                            FrameInstruction::Output {
                                src: Address::Frame(_)
                            }
                        )
                    });
                }
            }
            bodies[2].extend((0..7).map(|i| FrameInstruction::Output { src: outbox(i) }));
            let p = ContinuationProgram::new_with_globals(
                p.main(),
                p.globals().to_vec(),
                vec![p.functions()[0].clone().with_outbox_cells(7)],
                p.continuations()
                    .iter()
                    .zip(bodies)
                    .zip(terms)
                    .map(|((c, body), term)| Continuation::new(c.id(), c.function(), body, term))
                    .collect(),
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
            for (left_stack, uniform_frames) in [(false, false), (true, false), (true, true)] {
                for nibble_transfer in [false, true] {
                    let bf = optimize_bf(
                        &lower_continuations_with_codegen_options(
                            &p,
                            AbiCodegenOptions {
                                left_stack,
                                uniform_frames,
                                nibble_transfer,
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
                            "dst={destination_offset:?} live={keep_offsets} left={left_stack} uniform={uniform_frames} nibble={nibble_transfer} RLE={rle}"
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
