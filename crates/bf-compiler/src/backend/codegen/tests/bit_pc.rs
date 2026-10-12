use super::*;

fn check(program: &ContinuationProgram, input: &[u8]) {
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        program,
        &mut &input[..],
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for fixed in [false, true] {
        for regions in [false, true] {
            for extras in [false, true] {
                let options = AbiCodegenOptions {
                    bit_pc: true,
                    static_frames: fixed,
                    region_emission: regions,
                    nibble_transfer: extras,
                    inplace_compare: extras,
                    anchor_bank: extras,
                    ..Default::default()
                };
                let annotated = lower_continuations_with_profile_and_codegen_options(
                    program,
                    ProfileGranularity::Continuation,
                    options,
                )
                .unwrap();
                let artifact = optimize_annotated_bf(&annotated).profile_artifact(true);
                artifact
                    .map
                    .validate_for_source(artifact.source.as_bytes())
                    .unwrap();
                assert_eq!(
                    run(artifact.source.as_bytes(), input).unwrap(),
                    expected,
                    "fixed={fixed} regions={regions} extras={extras}"
                );
                if !regions {
                    let result = bf_interpreter::run_with_options(
                        artifact.source.as_bytes(),
                        input,
                        bf_interpreter::RunOptions {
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
                    assert_eq!(result.output, expected, "RLE-only");
                }
            }
        }
    }
}

#[test]
fn live_active_local_and_abort_use_the_context_head_guard() {
    let main = FunctionId::new(0);
    let slot = |i| Address::Frame(FrameSlot::new(i));
    let mut body = (0..27)
        .map(|i| FrameInstruction::Set {
            dst: slot(i),
            value: 31 + i as u8,
        })
        .collect::<Vec<_>>();
    body.extend((0..27).map(|i| FrameInstruction::Output { src: slot(i) }));
    let p = ContinuationProgram::new(
        main,
        vec![FunctionDescriptor::new(
            main,
            vec![],
            27,
            ValueType::Void,
            id(1),
        )],
        vec![Continuation::new(id(1), main, body, Terminator::Halt)],
    )
    .unwrap();
    check(&p, b"");
    let p = crate::lower_source_with_options(
        "cell[256] g; void die(){output(g[5]);abort();}
         void recurse(cell n){if(n){recurse(n-1);}die();output(99);}
         void main(){g[5]=88;recurse(2);output(77);}",
        crate::ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    check(&p, b"");
}

#[test]
fn relocated_scratch_preserves_live_fields_and_packed_arguments() {
    let main = FunctionId::new(0);
    let callee = FunctionId::new(1);
    let slot = |i| Address::Frame(FrameSlot::new(i));
    for condition in [0, 1, 255] {
        let mut body = (0..14)
            .map(|i| FrameInstruction::Set {
                dst: slot(i),
                value: 31 + i as u8,
            })
            .collect::<Vec<_>>();
        body.push(FrameInstruction::Set {
            dst: slot(0),
            value: condition,
        });
        let mut after = (0..14)
            .map(|i| FrameInstruction::Output { src: slot(i) })
            .collect::<Vec<_>>();
        after.push(FrameInstruction::Output {
            src: Address::AbiValue,
        });
        let p = ContinuationProgram::new(
            main,
            vec![
                FunctionDescriptor::new(main, vec![], 14, ValueType::Void, id(1)),
                FunctionDescriptor::new(
                    callee,
                    vec![FrameSlot::new(0), FrameSlot::new(1), FrameSlot::new(2)],
                    14,
                    ValueType::Cell,
                    id(10),
                ),
            ],
            vec![
                Continuation::new(
                    id(1),
                    main,
                    body,
                    Terminator::Call {
                        callee,
                        arguments: vec![
                            ValueOperand::Cell(slot(0)),
                            ValueOperand::Cell(slot(1)),
                            ValueOperand::Cell(slot(2)),
                        ],
                        return_to: id(2),
                    },
                ),
                Continuation::new(id(2), main, after, Terminator::Halt),
                Continuation::new(
                    id(10),
                    callee,
                    vec![],
                    Terminator::Branch {
                        condition: slot(0),
                        then_target: id(11),
                        else_target: id(12),
                    },
                ),
                Continuation::new(
                    id(11),
                    callee,
                    vec![
                        FrameInstruction::Copy {
                            src: slot(2),
                            dst: slot(3),
                        },
                        FrameInstruction::Output { src: slot(3) },
                    ],
                    Terminator::Return {
                        value: Some(ValueOperand::Cell(slot(1))),
                    },
                ),
                Continuation::new(
                    id(12),
                    callee,
                    vec![
                        FrameInstruction::Copy {
                            src: slot(1),
                            dst: slot(3),
                        },
                        FrameInstruction::Output { src: slot(3) },
                    ],
                    Terminator::Return {
                        value: Some(ValueOperand::Cell(slot(2))),
                    },
                ),
            ],
        )
        .unwrap();
        check(&p, b"");
    }
}

#[test]
fn mixed_byte_and_digit_origins_preserve_portal_heads() {
    for source in [
        "cell[256] g; cell h(cell i){g[i]=i+7;return g[i];} void f(cell n){cell i=input();cell[256] a;g[i]=i+1;output(g[i]);output(h(i));a[i]=g[i];output(a[i]);if(n){f(n-1);}output(g[i]);} void main(){f(1);}",
        "struct N{cell a;cell b;cell c;} N[256] g; N h(cell i){N n;n.a=i;n.b=i+7;n.c=255;g[i]=n;return g[i];} void f(cell n){cell i=input();N[256] a;N v;v.a=i+1;v.b=17;v.c=77;g[i]=v;v=g[i];output(v.a);v=h(i);a[i]=v;v=a[i];output(v.a);output(v.b);output(v.c);if(n){f(n-1);}v=g[i];output(v.b);} void main(){f(1);}",
    ] {
        let program = crate::lower_source_with_options(
            source,
            crate::ContinuationOptimizationOptions {
                inline_functions: false,
                ..Default::default()
            },
        )
        .unwrap()
        .0;
        for value in [0, 1, 15, 16, 85, 127, 128, 254, 255] {
            check(&program, &[value, 255 - value]);
        }
    }
}

#[test]
fn recursive_calls_and_consumed_resume_packets() {
    check(&recursive_countdown_program(), b"");
}

#[test]
fn comparisons_and_resume_locals_survive_repeated_recursive_and_fixed_calls() {
    let program = crate::lower_source_with_options(
        "cell g; cell[32] a;
         cell h(cell x){cell k=input();a[x]=k;output(x<g);output(g<x);return a[x];}
         cell f(cell n,cell x){cell keep=x+17;output(x<x);
             if(n){cell r=f(n-1,x+1);output(keep);return r+x;}
             return h(x);}
         void main(){g=128;output(f(2,1));output(f(1,3));output(h(5));}",
        crate::ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    for byte in [0, 1, 127, 128, 254, 255] {
        check(&program, &[byte, 255 - byte, byte]);
    }
}

#[test]
fn packed_parameters_are_not_cleared_and_dead_locals_are_zero_on_reuse() {
    let main = FunctionId::new(0);
    let callee = FunctionId::new(1);
    let slot = |index| Address::Frame(FrameSlot::new(index));
    let program = ContinuationProgram::new(
        main,
        vec![
            FunctionDescriptor::new(main, vec![], 5, ValueType::Void, id(1)),
            FunctionDescriptor::new(callee, vec![FrameSlot::new(4)], 5, ValueType::Cell, id(4)),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![FrameInstruction::Set {
                    dst: slot(4),
                    value: 255,
                }],
                Terminator::Call {
                    callee,
                    arguments: vec![ValueOperand::Cell(slot(4))],
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![
                    FrameInstruction::Output {
                        src: Address::AbiValue,
                    },
                    FrameInstruction::Set {
                        dst: slot(4),
                        value: 0,
                    },
                ],
                Terminator::Call {
                    callee,
                    arguments: vec![ValueOperand::Cell(slot(4))],
                    return_to: id(3),
                },
            ),
            Continuation::new(
                id(3),
                main,
                vec![FrameInstruction::Output {
                    src: Address::AbiValue,
                }],
                Terminator::Halt,
            ),
            Continuation::new(
                id(4),
                callee,
                vec![
                    FrameInstruction::Copy {
                        src: slot(4),
                        dst: slot(0),
                    },
                    FrameInstruction::Branch {
                        condition: slot(0),
                        then_body: vec![FrameInstruction::Set {
                            dst: slot(1),
                            value: 77,
                        }],
                        else_body: vec![],
                    },
                    FrameInstruction::Output { src: slot(1) },
                ],
                Terminator::Return {
                    value: Some(ValueOperand::Cell(slot(4))),
                },
            ),
        ],
    )
    .unwrap();
    check(&program, b"");
}

#[test]
fn live_old_pc_lanes_survive_mixed_portal_groups() {
    let main = FunctionId::new(0);
    let local = crate::FrameAggregateId::new(0);
    let slot = |i| Address::Frame(FrameSlot::new(i));
    let small = AggregateRegion::Global(GlobalId::new(0));
    let large = AggregateRegion::Global(GlobalId::new(1));
    let frame = AggregateRegion::Frame(local);
    let mut body = (0..26)
        .map(|i| FrameInstruction::Set {
            dst: slot(i),
            value: if i == 25 { 2 } else { i as u8 + 1 },
        })
        .collect::<Vec<_>>();
    let mut cs = Vec::new();
    for (step, region) in [small, large, frame].into_iter().enumerate() {
        let entry = 1 + 2 * step as u16;
        cs.push(Continuation::new(
            id(entry),
            main,
            std::mem::take(&mut body),
            Terminator::ArrayStore {
                array: region,
                index: slot(25),
                value: slot(24),
                return_to: id(entry + 1),
            },
        ));
        cs.push(Continuation::new(
            id(entry + 1),
            main,
            vec![],
            Terminator::ArrayLoad {
                array: region,
                index: slot(25),
                destination: Address::AbiValue,
                return_to: id(entry + 2),
            },
        ));
        body.push(FrameInstruction::Output {
            src: Address::AbiValue,
        });
    }
    body.extend((0..26).map(|i| FrameInstruction::Output { src: slot(i) }));
    cs.push(Continuation::new(id(7), main, body, Terminator::Halt));
    let program = ContinuationProgram::new_with_globals(
        main,
        vec![
            crate::GlobalDescriptor::new(GlobalId::new(0), ValueType::Array(3)),
            crate::GlobalDescriptor::aggregate(GlobalId::new(1), 512),
        ],
        vec![FunctionDescriptor::new_aggregates(
            main,
            vec![],
            26,
            vec![crate::FrameAggregateDescriptor::new(local, 256)],
            0,
            ValueType::Void,
            id(1),
        )],
        cs,
    )
    .unwrap();
    check(&program, b"");
}

#[test]
fn global_operations_at_case_entry_start_from_the_abi_origin() {
    let program = crate::lower_source(
        "cell[64] text; cell length; cell ch;
         void read_name(){while(ch != 0){text[length]=ch; length+=1; ch=input();}}
         void main(){ch=input();read_name();output(length);
                     cell i;while(i < length){output(text[i]);i+=1;}}",
    )
    .unwrap();
    check(&program, b"abc");
}

#[test]
fn sparse_ids_and_goto_bits_do_not_reenter_old_brackets() {
    let main = FunctionId::new(0);
    let ids = [id(1), id(0x100), id(0x1234), id(u16::MAX)];
    let function = FunctionDescriptor::new(main, vec![], 1, ValueType::Void, ids[0]);
    let cs = ids
        .iter()
        .enumerate()
        .map(|(i, &id)| {
            Continuation::new(
                id,
                main,
                vec![
                    FrameInstruction::Set {
                        dst: Address::Frame(FrameSlot::new(0)),
                        value: b'A' + i as u8,
                    },
                    FrameInstruction::Output {
                        src: Address::Frame(FrameSlot::new(0)),
                    },
                ],
                ids.get(i + 1)
                    .map_or(Terminator::Halt, |&target| Terminator::Goto { target }),
            )
        })
        .collect();
    check(
        &ContinuationProgram::new(main, vec![function], cs).unwrap(),
        b"",
    );
}

#[test]
fn local_and_global_portals_preserve_payload_and_resume() {
    for source in [
        "cell[3] g; cell f(cell i){cell[3] a; a[i]=i+1; g[i]=a[i]; return g[i];} void main(){cell i=input();output(f(i));}",
        "cell[256] g; void main() { cell i = 254; g[i] = 201; i += 1; g[i] = 77; i -= 1; output(g[i]); i += 1; output(g[i]); }",
        "void main() { cell[256] a; cell i = 254; a[i] = 201; i += 1; a[i] = 77; i -= 1; output(a[i]); i += 1; output(a[i]); }",
        "cell[256] g; cell f(cell i) { cell[256] a; a[i] = i; g[i] = a[i]; return g[i]; } void main() { cell i = 2; while (i < 5) { output(f(i)); i += 1; } }",
        "struct N { cell a; cell b; cell c; } N[256] g; void main() { cell i = 85; N n; n.a = 201; n.b = 77; n.c = 19; g[i] = n; N r = g[i]; output(r.a); output(r.b); output(r.c); }",
        "struct N { cell a; cell b; cell c; } void main() { N[256] a; cell i = 85; N n; n.a = 201; n.b = 77; n.c = 19; a[i] = n; N r = a[i]; output(r.a); output(r.b); output(r.c); }",
        "struct N { cell[32] a; } N[256] g; void main() { cell i = 255; N n; n.a[0] = 33; n.a[31] = 77; g[i] = n; N r = g[i]; output(r.a[0]); output(r.a[31]); }",
        "struct N { cell[32] a; } void main() { N[256] g; cell i = 255; N n; n.a[0] = 33; n.a[31] = 77; g[i] = n; N r = g[i]; output(r.a[0]); output(r.a[31]); }",
        "cell[256] g; void f(cell n){ g[n] = n; if(n){f(n-1);}output(g[n]); } void main(){f(3);}",
    ] {
        let program = crate::lower_source(source).unwrap();
        check(&program, b"\x02");
    }
}

#[test]
fn fixed_and_recursive_portals_share_pages_without_consuming_live_index_or_payload() {
    let source = "cell[32][256] g;
        cell fixed(cell i) { g[i][i]=i; output(i); return g[i][i]; }
        void recurse(cell n, cell i) {
            if(n) { recurse(n-1, i); }
            output(fixed(i)); output(g[i][i]);
            g[i][i]=i+1; output(g[i][i]); output(i);
        }
        void main() { cell i=input(); recurse(2, i); }";
    let program = crate::lower_source_with_options(
        source,
        crate::ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    for value in [0, 16, 31] {
        check(&program, &[value]);
    }
}

#[test]
fn bit_portals_keep_the_original_page_layout() {
    use crate::backend::frame_layout::{aggregate_page_portal_offset, aggregate_region_chunks};
    let bytes = AbiConfig::default();
    let bits = bytes.with_bit_pc(true);
    for cells in [1, 255, 256, 257, 4096, 65536] {
        assert_eq!(
            aggregate_region_chunks(cells, bits).unwrap(),
            aggregate_region_chunks(cells, bytes).unwrap(),
        );
    }
    assert_eq!(aggregate_page_portal_offset(0, bits).unwrap(), 0);
    for page in [1, 2, 16, 255] {
        assert_eq!(
            aggregate_page_portal_offset(page, bits).unwrap(),
            aggregate_page_portal_offset(page, bytes).unwrap(),
        );
    }
}

#[test]
fn fixed_bit_contexts_share_calls_and_deliver_results() {
    for source in [
        "cell g; cell f(cell x){g+=x;return g;} void main(){output(f(3));output(f(4));}",
        "cell g; cell f(cell x){g+=x;return g;} cell h(cell x){return f(x)+f(x+1);} void main(){output(h(3));output(h(4));}",
        "cell g; cell f(cell x){g+=x;return g;} void recurse(cell x){output(f(x));if(x){recurse(x-1);}output(f(x));} void main(){recurse(3);}",
        "struct N{cell a;cell b;cell c;} N[256] g; N f(cell x){N n; n.a=x; n.b=x+1; n.c=x+2; g[x]=n;return g[x];} void main(){cell x=input();N n=f(x);output(n.a);output(n.b);output(n.c);n=f(x+1);output(n.a);output(n.b);output(n.c);}",
        "cell[3] g; cell f(cell x){cell[3] a;a[x]=x+7;g[x]=a[x];return g[x];} cell h(cell x){return f(x);} void recurse(cell x){output(h(x));if(x){recurse(x-1);}} void main(){recurse(2);}",
        "cell g; struct N{cell a;cell b;cell c;} N f(cell x){N[256] a; N n; n.a=x; n.b=x+1; n.c=x+2; a[85]=n; g+=1; return a[85];} void main(){N n=f(17);output(n.a);output(n.b);output(n.c);n=f(255);output(n.a);output(n.b);output(n.c);output(g);}",
        "cell[3] g; cell h(cell n){g[n]=n+7;return g[n];} void f(cell n){g[n]=n;output(g[n]);output(h(n));if(n){f(n-1);}output(g[n]);} void main(){f(2);}",
        "struct N{cell a;cell b;cell c;} cell g; N f(N n){g+=n.a;n.b+=g;return n;} void main(){N n;n.a=2;n.b=17;n.c=255;N r=f(n);output(n.a);output(n.b);output(n.c);output(r.a);output(r.b);output(r.c);r=f(r);output(r.b);}",
    ] {
        let program = crate::lower_source_with_options(
            source,
            crate::ContinuationOptimizationOptions {
                inline_functions: false,
                ..Default::default()
            },
        )
        .unwrap()
        .0;
        let fixed = crate::cir::analysis::call_graph::global_context_functions(&program);
        assert!(!fixed.is_empty());
        check(&program, b"\x02");
    }
}

#[test]
fn fixed_bit_returns_select_origin_specific_extra_gates() {
    let main = FunctionId::new(0);
    let a = FunctionId::new(1);
    let b = FunctionId::new(2);
    let slot = Address::Frame(FrameSlot::new(0));
    let program = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::new(
            GlobalId::new(0),
            ValueType::Cell,
        )],
        vec![
            FunctionDescriptor::new(main, vec![], 1, ValueType::Void, id(1)),
            FunctionDescriptor::new(a, vec![], 1, ValueType::Cell, id(5)),
            FunctionDescriptor::new(b, vec![], 1, ValueType::Cell, id(6)),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![FrameInstruction::Input { dst: slot }],
                Terminator::Branch {
                    condition: slot,
                    then_target: id(2),
                    else_target: id(3),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![],
                Terminator::Call {
                    callee: a,
                    arguments: vec![],
                    return_to: id(4),
                },
            ),
            Continuation::new(
                id(3),
                main,
                vec![],
                Terminator::Call {
                    callee: b,
                    arguments: vec![],
                    return_to: id(4),
                },
            ),
            Continuation::new(
                id(4),
                main,
                vec![
                    FrameInstruction::Output {
                        src: Address::AbiValue,
                    },
                    FrameInstruction::Output {
                        src: Address::Global(GlobalId::new(0)),
                    },
                ],
                Terminator::Halt,
            ),
            Continuation::new(
                id(5),
                a,
                vec![FrameInstruction::Set {
                    dst: slot,
                    value: 41,
                }],
                Terminator::Return {
                    value: Some(ValueOperand::Cell(slot)),
                },
            ),
            Continuation::new(
                id(6),
                b,
                vec![FrameInstruction::Set {
                    dst: slot,
                    value: 82,
                }],
                Terminator::Return {
                    value: Some(ValueOperand::Cell(slot)),
                },
            ),
        ],
    )
    .unwrap();
    for input in [0, 1] {
        check(&program, &[input]);
    }
}

#[test]
fn all_sixteen_bits_and_maximum_continuation_code_execute() {
    let main = FunctionId::new(0);
    let callee = FunctionId::new(1);
    let slot = |i| Address::Frame(FrameSlot::new(i));
    let function = FunctionDescriptor::new(main, vec![], 1, ValueType::Void, id(1));
    let cs = (1..=u16::MAX)
        .map(|value| {
            Continuation::new(
                id(value),
                if value == 2 { callee } else { main },
                if value == u16::MAX {
                    vec![
                        FrameInstruction::Set {
                            dst: Address::Frame(FrameSlot::new(0)),
                            value: b'Z',
                        },
                        FrameInstruction::Output {
                            src: Address::Frame(FrameSlot::new(0)),
                        },
                    ]
                } else if value == 1 {
                    vec![FrameInstruction::Set {
                        dst: slot(0),
                        value: 255,
                    }]
                } else if value == 2 {
                    vec![
                        FrameInstruction::Copy {
                            src: slot(0),
                            dst: slot(14),
                        },
                        FrameInstruction::Output { src: slot(14) },
                    ]
                } else if value == 3 {
                    vec![FrameInstruction::Output {
                        src: Address::AbiValue,
                    }]
                } else {
                    vec![]
                },
                if value == 1 {
                    Terminator::Call {
                        callee,
                        arguments: vec![ValueOperand::Cell(slot(0))],
                        return_to: id(3),
                    }
                } else if value == 2 {
                    Terminator::Return {
                        value: Some(ValueOperand::Cell(slot(14))),
                    }
                } else if value == 3 {
                    Terminator::Goto {
                        target: id(u16::MAX),
                    }
                } else {
                    Terminator::Halt
                },
            )
        })
        .collect();
    let program = ContinuationProgram::new(
        main,
        vec![
            function,
            FunctionDescriptor::new(callee, vec![FrameSlot::new(0)], 15, ValueType::Cell, id(2)),
        ],
        cs,
    )
    .unwrap();
    let portal = PortalPlan::new(&program).unwrap();
    let mut encoding = DispatchEncoding::new(&program, &portal);
    encoding.enable_bits();
    assert_eq!(encoding.bit_width, 16);
    assert_eq!(encoding.encode(id(u16::MAX)), u16::MAX);
    let bf = lower_continuations_with_codegen_options(
        &program,
        AbiCodegenOptions {
            bit_pc: true,
            static_frames: false,
            region_emission: false,
            ..Default::default()
        },
    )
    .unwrap();
    let mut compressed = Vec::new();
    bf.write_compressed_source(&mut compressed).unwrap();
    assert_eq!(run(&compressed, b"").unwrap(), b"\xff\xffZ");
    assert_eq!(
        bf_interpreter::run_with_options(
            &compressed,
            b"",
            bf_interpreter::RunOptions {
                disable_clear: true,
                disable_scan: true,
                disable_transfer: true,
                disable_countdown: true,
                disable_remote_transfer: true,
                disable_compare: true,
                ..Default::default()
            }
        )
        .unwrap()
        .output,
        b"\xff\xffZ"
    );
}

#[test]
fn unified_results_preserve_independent_public_cir_value_and_outbox() {
    let main = FunctionId::new(0);
    let scalar = FunctionId::new(1);
    let pair = FunctionId::new(2);
    let void = FunctionId::new(3);
    let slot = Address::Frame(FrameSlot::new(0));
    let element = |index| Address::ArrayElement {
        array: AggregateRegion::Outbox,
        index,
    };
    let output = || {
        vec![
            FrameInstruction::Output {
                src: Address::AbiValue,
            },
            FrameInstruction::Output { src: element(0) },
            FrameInstruction::Output { src: element(1) },
        ]
    };
    let p = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::cell(GlobalId::new(0))],
        vec![
            FunctionDescriptor::new_aggregates(main, vec![], 1, vec![], 2, ValueType::Void, id(1)),
            FunctionDescriptor::new(scalar, vec![], 1, ValueType::Cell, id(10)),
            FunctionDescriptor::new_aggregates(
                pair,
                vec![],
                1,
                vec![],
                2,
                ValueType::Aggregate { cells: 2 },
                id(11),
            ),
            FunctionDescriptor::new(void, vec![], 0, ValueType::Void, id(12)),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![
                    FrameInstruction::Set {
                        dst: element(0),
                        value: 80,
                    },
                    FrameInstruction::Set {
                        dst: element(1),
                        value: 81,
                    },
                ],
                Terminator::Call {
                    callee: scalar,
                    arguments: vec![],
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                output(),
                Terminator::Call {
                    callee: pair,
                    arguments: vec![],
                    return_to: id(3),
                },
            ),
            Continuation::new(
                id(3),
                main,
                output(),
                Terminator::Call {
                    callee: void,
                    arguments: vec![],
                    return_to: id(4),
                },
            ),
            Continuation::new(id(4), main, output(), Terminator::Halt),
            Continuation::new(
                id(10),
                scalar,
                vec![
                    FrameInstruction::Copy {
                        src: Address::Global(GlobalId::new(0)),
                        dst: slot,
                    },
                    FrameInstruction::Set {
                        dst: slot,
                        value: 42,
                    },
                ],
                Terminator::Return {
                    value: Some(ValueOperand::Cell(slot)),
                },
            ),
            Continuation::new(
                id(11),
                pair,
                vec![
                    FrameInstruction::Copy {
                        src: Address::Global(GlobalId::new(0)),
                        dst: slot,
                    },
                    FrameInstruction::Set {
                        dst: element(0),
                        value: 65,
                    },
                    FrameInstruction::Set {
                        dst: element(1),
                        value: 66,
                    },
                ],
                Terminator::Return {
                    value: Some(ValueOperand::Aggregate {
                        region: AggregateRegion::Outbox,
                        offset: 0,
                        cells: 2,
                    }),
                },
            ),
            Continuation::new(
                id(12),
                void,
                vec![FrameInstruction::Output {
                    src: Address::Global(GlobalId::new(0)),
                }],
                Terminator::Return { value: None },
            ),
        ],
    )
    .unwrap();
    assert_eq!(return_buffer::ReturnBufferPlan::new(&p).aggregate_prefix, 1);
    check(&p, b"");
}

#[test]
fn unified_results_share_normal_source_scalar_and_aggregate_inbox() {
    let p = crate::lower_source_with_options(
        "struct P { cell a; cell b; cell c; } cell[32] g;\n         P pair(cell n){P p;p.a=n;p.b=g[n];p.c=255;return p;}\n         cell scalar(cell n){return g[n];} void empty(){g[1]=17;}\n         void recurse(cell n){P p=pair(n);output(p.a);output(p.b);output(p.c);\n           output(scalar(n));empty();if(n){recurse(n-1);}output(p.a);}\n         void main(){g[0]=1;g[1]=255;recurse(1);}",
        crate::ContinuationOptimizationOptions { inline_functions: false, ..Default::default() },
    ).unwrap().0;
    let plan = return_buffer::ReturnBufferPlan::new(&p);
    assert_eq!(plan.aggregate_prefix, 0);
    assert!(plan.zero_callees.is_empty());
    check(&p, b"");
    // Return forwarding spans multiple chunks of reversed result lanes.
    let p = crate::lower_source_with_options(
        "cell g; cell[33] make(cell x){cell[33] v;v[0]=x;v[15]=255;v[16]=17;v[32]=x+1;g=x;return v;}
         cell[33] recurse(cell n){if(n){return recurse(n-1);}return make(255);}
         void main(){cell[33] v=recurse(2);output(v[0]);output(v[15]);output(v[16]);output(v[32]);}",
        crate::ContinuationOptimizationOptions { inline_functions: false, ..Default::default() },
    ).unwrap().0;
    check(&p, b"");
}

#[test]
fn portal_staging_preserves_value_and_shared_void_returns_preserve_other_callers_outbox() {
    let main = FunctionId::new(0);
    let helper = FunctionId::new(1);
    let void = FunctionId::new(2);
    let slot = Address::Frame(FrameSlot::new(0));
    let element = Address::ArrayElement {
        array: AggregateRegion::Outbox,
        index: 0,
    };
    let global = AggregateRegion::Global(GlobalId::new(0));
    let p = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::array(GlobalId::new(0), 32)],
        vec![
            FunctionDescriptor::new(main, vec![], 1, ValueType::Void, id(1)),
            FunctionDescriptor::new_aggregates(
                helper,
                vec![],
                0,
                vec![],
                1,
                ValueType::Void,
                id(10),
            ),
            FunctionDescriptor::new_aggregates(void, vec![], 0, vec![], 2, ValueType::Void, id(12)),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![
                    FrameInstruction::Set {
                        dst: Address::AbiValue,
                        value: 77,
                    },
                    FrameInstruction::Set {
                        dst: slot,
                        value: 3,
                    },
                    FrameInstruction::Set {
                        dst: Address::ArrayElement {
                            array: global,
                            index: 3,
                        },
                        value: 255,
                    },
                ],
                Terminator::ArrayLoad {
                    array: global,
                    index: slot,
                    destination: slot,
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![
                    FrameInstruction::Output {
                        src: Address::AbiValue,
                    },
                    FrameInstruction::Output { src: slot },
                ],
                Terminator::Call {
                    callee: void,
                    arguments: vec![],
                    return_to: id(3),
                },
            ),
            Continuation::new(
                id(3),
                main,
                vec![FrameInstruction::Output {
                    src: Address::AbiValue,
                }],
                Terminator::Call {
                    callee: helper,
                    arguments: vec![],
                    return_to: id(4),
                },
            ),
            Continuation::new(id(4), main, vec![], Terminator::Halt),
            Continuation::new(
                id(10),
                helper,
                vec![FrameInstruction::Set {
                    dst: element,
                    value: 55,
                }],
                Terminator::Call {
                    callee: void,
                    arguments: vec![],
                    return_to: id(11),
                },
            ),
            Continuation::new(
                id(11),
                helper,
                vec![FrameInstruction::Output { src: element }],
                Terminator::Return { value: None },
            ),
            Continuation::new(id(12), void, vec![], Terminator::Return { value: None }),
        ],
    )
    .unwrap();
    let plan = return_buffer::ReturnBufferPlan::new(&p);
    assert_eq!(plan.aggregate_prefix, 1);
    assert!(plan.scalar_functions.contains(&helper));
    assert_eq!(plan.outbox_cells.get(&void).copied().unwrap_or(0), 0);
    check(&p, b"");
}

#[test]
fn retired_value_header_lane_holds_a_local_across_store_only_portals() {
    let main = FunctionId::new(0);
    let slot = |i| Address::Frame(FrameSlot::new(i));
    let global = AggregateRegion::Global(GlobalId::new(0));
    let p = ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::array(GlobalId::new(0), 32)],
        vec![FunctionDescriptor::new(
            main,
            vec![],
            15,
            ValueType::Void,
            id(1),
        )],
        vec![
            Continuation::new(
                id(1),
                main,
                (0..15)
                    .map(|i| FrameInstruction::Set {
                        dst: slot(i),
                        value: i as u8 + 1,
                    })
                    .collect(),
                Terminator::ArrayStore {
                    array: global,
                    index: slot(0),
                    value: slot(14),
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                (0..15)
                    .map(|i| FrameInstruction::Output { src: slot(i) })
                    .collect(),
                Terminator::Halt,
            ),
        ],
    )
    .unwrap();
    check(&p, b"");
}

#[test]
fn frontier_padding_parameters_do_not_alias_argument_copy_scratch() {
    let main = FunctionId::new(0);
    let callee = FunctionId::new(1);
    let slot = |i| Address::Frame(FrameSlot::new(i));
    let program = ContinuationProgram::new(
        main,
        vec![
            FunctionDescriptor::new(main, vec![], 12, ValueType::Void, id(1)),
            FunctionDescriptor::new(
                callee,
                vec![FrameSlot::new(10), FrameSlot::new(11)],
                12,
                ValueType::Cell,
                id(3),
            ),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![FrameInstruction::Set {
                    dst: slot(11),
                    value: 255,
                }],
                Terminator::Call {
                    callee,
                    arguments: vec![ValueOperand::Cell(slot(11)); 2],
                    return_to: id(2),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![
                    FrameInstruction::Output { src: slot(11) },
                    FrameInstruction::Output {
                        src: Address::AbiValue,
                    },
                ],
                Terminator::Halt,
            ),
            Continuation::new(
                id(3),
                callee,
                vec![FrameInstruction::Output { src: slot(10) }],
                Terminator::Return {
                    value: Some(ValueOperand::Cell(slot(11))),
                },
            ),
        ],
    )
    .unwrap();
    check(&program, b"");
}
