use super::*;
use crate::GlobalDescriptor;
use FrameInstruction as I;

fn id(n: u16) -> ContinuationId {
    ContinuationId::new(n).unwrap()
}
fn a(n: usize) -> Address {
    Address::Frame(FrameSlot::new(n))
}

fn fixture(shift: usize, constant: u8, live: Option<Address>, alias: bool) -> ContinuationProgram {
    let f = FunctionId::new(0);
    let g = AggregateRegion::Global(GlobalId::new(0));
    let mut body = vec![
        I::Input { dst: a(0) },
        I::Input { dst: a(6) },
        I::Set {
            dst: a(1),
            value: constant,
        },
        I::Set {
            dst: a(2),
            value: 0,
        },
    ];
    if shift == 8 {
        body.push(I::Transfer {
            src: a(0),
            targets: vec![FrameTransferTarget {
                dst: a(2),
                factor: 1,
            }],
        });
    } else {
        let stride = 1u8 << shift;
        body.push(I::Loop {
            condition: a(0),
            body: vec![
                I::Copy {
                    src: a(1),
                    dst: a(3),
                },
                I::Set {
                    dst: a(4),
                    value: 0u8.wrapping_sub(stride),
                },
                I::Compare {
                    left: a(3),
                    right: a(4),
                    dst: a(5),
                    true_value: 0,
                    false_value: 1,
                },
                I::AddConst {
                    dst: a(1),
                    value: stride,
                },
                I::Branch {
                    condition: a(5),
                    then_body: vec![I::AddConst {
                        dst: a(2),
                        value: 1,
                    }],
                    else_body: vec![],
                },
                I::AddConst {
                    dst: a(0),
                    value: 255,
                },
            ],
        });
    }
    let mut observed = vec![I::Output { src: a(7) }];
    if let Some(src) = live {
        observed.push(I::Output { src });
    }
    let mut tail = Vec::new();
    for i in 0..256usize {
        let target = (i << shift) + usize::from(constant);
        for index in [target, target ^ 1] {
            tail.push(I::Output {
                src: Address::ArrayElement { array: g, index },
            });
        }
    }
    ContinuationProgram::new_with_globals(
        f,
        vec![GlobalDescriptor::aggregate(GlobalId::new(0), 256 << shift)],
        vec![FunctionDescriptor::new(
            f,
            vec![],
            10,
            ValueType::Void,
            id(1),
        )],
        vec![
            Continuation::new(
                id(1),
                f,
                vec![I::Input { dst: a(8) }],
                Terminator::Branch {
                    condition: a(8),
                    then_target: id(2),
                    else_target: id(4),
                },
            ),
            Continuation::new(
                id(2),
                f,
                body,
                Terminator::AggregateExchange {
                    region: g,
                    offset: LogicalOffset::new(a(1), a(2)),
                    source: if alias { a(1) } else { a(6) },
                    destination: a(7),
                    return_to: id(3),
                },
            ),
            Continuation::new(id(3), f, observed, Terminator::Goto { target: id(1) }),
            Continuation::new(id(4), f, tail, Terminator::Halt),
        ],
    )
    .unwrap()
}

fn matched(p: &ContinuationProgram) -> Option<ShiftedIndex> {
    let c = p.continuation(id(2)).unwrap();
    match_shifted_index(
        c,
        &request(c.terminator(), false).unwrap(),
        10,
        &lifetime::Plan::new(p),
        &stable_zeros(p)[&FunctionId::new(0)],
    )
}

#[test]
fn shifted_portal_indices_cover_every_byte_shift_and_constant_boundary() {
    for shift in 1..=8 {
        for constant in [0, ((1u16 << shift) - 1) as u8] {
            let p = fixture(shift, constant, None, false);
            let recipe = matched(&p).unwrap();
            assert_eq!((recipe.shift, recipe.constant), (shift, constant));
            let mut input = Vec::new();
            let mut expected = vec![0; 256];
            for i in 0..=255u8 {
                input.extend([1, i, i ^ 0xa5]);
                expected.extend([i ^ 0xa5, 0]);
            }
            input.push(0);
            let mut vm = Vec::new();
            crate::run_continuations_with_io(
                &p,
                &mut &input[..],
                &mut vm,
                Default::default(),
                |_| {},
            )
            .unwrap();
            assert_eq!(vm, expected);
            for static_frames in [false, true] {
                let bf = crate::lower_continuations_with_codegen_options(
                    &p,
                    AbiCodegenOptions {
                        array_portal: true,
                        nibble_transfer: true,
                        anchor_bank: true,
                        static_frames,
                        unlimited_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut code = Vec::new();
                bf.write_compressed_source(&mut code).unwrap();
                let mut counts = None;
                for disabled in [false, true] {
                    let result = bf_interpreter::run_with_options(
                        &code,
                        &input,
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
                        result.output, expected,
                        "shift={shift}, constant={constant}, static={static_frames}, rle={disabled}"
                    );
                    let current = (
                        result.stats.executed_rle_instructions,
                        result.stats.executed_instructions,
                    );
                    if let Some(before) = counts {
                        assert_eq!(before, current);
                    }
                    counts = Some(current);
                }
            }
        }
    }
}

#[test]
fn shifted_index_proof_rejects_live_state_aliases_and_unclosed_arithmetic() {
    for live in [a(0), a(1), a(2)] {
        assert!(matched(&fixture(2, 0, Some(live), false)).is_none());
    }
    assert!(matched(&fixture(2, 0, None, true)).is_none());
    let p = fixture(2, 0, Some(a(9)), false);
    for mutate in [0, 1, 2, 3] {
        let nodes = p
            .continuations()
            .iter()
            .map(|c| {
                if c.id() != id(2) {
                    return c.clone();
                }
                let mut body = c.body().to_vec();
                let I::Loop { body: inner, .. } = body.last_mut().unwrap() else {
                    unreachable!()
                };
                match mutate {
                    0 => inner.insert(
                        0,
                        I::Copy {
                            src: a(9),
                            dst: a(2),
                        },
                    ),
                    1 => {
                        *inner.last_mut().unwrap() = I::Set {
                            dst: a(0),
                            value: 1,
                        }
                    }
                    3 => inner.insert(
                        0,
                        I::Set {
                            dst: a(9),
                            value: 17,
                        },
                    ),
                    _ => {
                        let I::Set { value, .. } = &mut inner[1] else {
                            unreachable!()
                        };
                        *value = value.wrapping_add(1);
                    }
                }
                if mutate == 0 {
                    body.insert(0, I::Input { dst: a(9) });
                }
                Continuation::new(c.id(), c.function(), body, c.terminator().clone())
            })
            .collect();
        let changed = ContinuationProgram::new_with_globals(
            p.main(),
            p.globals().to_vec(),
            p.functions().to_vec(),
            nodes,
        )
        .unwrap();
        assert!(matched(&changed).is_none(), "mutation={mutate}");
    }
}

#[test]
fn shifted_index_evaluator_matches_snapshot_and_branch_alias_semantics() {
    let body = vec![
        I::Transfer {
            src: a(0),
            targets: vec![
                FrameTransferTarget {
                    dst: a(0),
                    factor: 2,
                },
                FrameTransferTarget {
                    dst: a(1),
                    factor: 1,
                },
            ],
        },
        I::Branch {
            condition: a(1),
            then_body: vec![I::Set {
                dst: a(1),
                value: 17,
            }],
            else_body: vec![],
        },
    ];
    for v in 0..=255u8 {
        let mut state = vec![Some(v), Some(0)];
        execute(&body, &mut state, &mut 100).unwrap();
        assert_eq!(state, [Some(0), Some(0)]);
    }
}

#[test]
fn shifted_index_keeps_live_zero_comparison_lanes() {
    // Both comparison operands end at zero. The right operand also starts at
    // zero, so removing the kernel must preserve it even when it is live.
    assert!(matched(&fixture(2, 0, Some(a(4)), false)).is_some());
    assert!(matched(&fixture(2, 0, Some(a(3)), false)).is_some());
}

#[test]
fn shifted_index_frontend_generic_carry_and_recursive_callers_match_vm() {
    for width in [4, 32, 64] {
        let source = format!(
            "struct S {{cell[{width}] data;}} S[256] g; \
             void f(cell n){{cell i=input();S s;s.data[0]=input();\
             s.data[{last}]=input();g[i]=s;\
             if(n){{f(n-1);}} S r=g[i];\
             output(r.data[0]);output(r.data[{last}]);}}\
             void main(){{f(1);}}",
            last = width - 1
        );
        let p = crate::lower_source(&source).unwrap();
        let zeros = stable_zeros(&p);
        let live = lifetime::Plan::new(&p);
        let has_shifted = p.continuations().iter().any(|c| {
            request(c.terminator(), true).is_some_and(|r| {
                match_shifted_index(
                    c,
                    &r,
                    p.function(c.function()).unwrap().frame_slots(),
                    &live,
                    &zeros[&c.function()],
                )
                .is_some()
            })
        });
        if width == 4 {
            assert!(has_shifted);
        }
        let input = [255, 17, 211, 0, 93, 255];
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &p,
            &mut &input[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        let bf = crate::lower_continuations_with_codegen_options(
            &p,
            AbiCodegenOptions {
                array_portal: true,
                nibble_transfer: true,
                anchor_bank: true,
                unlimited_tape: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut code = Vec::new();
        bf.write_compressed_source(&mut code).unwrap();
        let result = bf_interpreter::run_with_options(
            &code,
            &input,
            bf_interpreter::RunOptions {
                unbounded_tape: true,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(result.output, expected, "width={width}");
    }
}

#[test]
fn shifted_index_generic_restore_lane_can_remain_live_across_requests() {
    let p = fixture(5, 0, Some(a(9)), false);
    let nodes = p
        .continuations()
        .iter()
        .map(|c| {
            if c.id() != id(2) {
                return c.clone();
            }
            let mut body = c.body().to_vec();
            let I::Loop { body: inner, .. } = body.last_mut().unwrap() else {
                unreachable!()
            };
            inner.splice(
                0..1,
                [
                    I::Set {
                        dst: a(3),
                        value: 0,
                    },
                    I::Transfer {
                        src: a(1),
                        targets: vec![
                            FrameTransferTarget {
                                dst: a(3),
                                factor: 1,
                            },
                            FrameTransferTarget {
                                dst: a(9),
                                factor: 1,
                            },
                        ],
                    },
                    I::Transfer {
                        src: a(9),
                        targets: vec![FrameTransferTarget {
                            dst: a(1),
                            factor: 1,
                        }],
                    },
                ],
            );
            Continuation::new(c.id(), c.function(), body, c.terminator().clone())
        })
        .collect();
    let p = ContinuationProgram::new_with_globals(
        p.main(),
        p.globals().to_vec(),
        p.functions().to_vec(),
        nodes,
    )
    .unwrap();
    assert!(matched(&p).is_some());
    let input = [1, 255, 211, 1, 0, 17, 0];
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &p,
        &mut &input[..],
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    let bf = crate::lower_continuations_with_codegen_options(
        &p,
        AbiCodegenOptions {
            array_portal: true,
            nibble_transfer: true,
            anchor_bank: true,
            unlimited_tape: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut code = Vec::new();
    bf.write_compressed_source(&mut code).unwrap();
    let result = bf_interpreter::run_with_options(
        &code,
        &input,
        bf_interpreter::RunOptions {
            unbounded_tape: true,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(result.output, expected);
}
