//! Preserve the meaning of boolean tests before copy/value-placement passes.
//! This is also applied to already allocated/imported CIR: adjacent tests are
//! safe to normalize without changing cell identities or control-flow edges.
use crate::{Continuation, ContinuationProgram, FrameInstruction as I, SourceSpan};
use std::borrow::Cow;

fn constants(branch: &I) -> Option<(crate::Address, u8, u8)> {
    let I::Branch {
        then_body,
        else_body,
        ..
    } = branch
    else {
        return None;
    };
    match (then_body.as_slice(), else_body.as_slice()) {
        ([I::Set { dst: a, value: t }], [I::Set { dst: b, value: f }]) if a == b => {
            Some((*a, *t, *f))
        }
        _ => None,
    }
}

fn body(
    input: &[I],
    sources: &[Option<SourceSpan>],
    fallback: Option<SourceSpan>,
    changed: &mut bool,
) -> Vec<(I, Option<SourceSpan>)> {
    let source = |i: usize| sources.get(i).copied().flatten().or(fallback);
    let mut output = Vec::new();
    let mut i = 0;
    while i < input.len() {
        if let I::Copy { src, dst } = input[i] {
            let (adjustment, branch) = match input.get(i + 1) {
                Some(I::AddConst { dst: a, value })
                    if *a == dst
                        && *value != 0
                        && source(i).map(|s| s.file_id) == source(i + 1).map(|s| s.file_id) =>
                {
                    (*value, i + 2)
                }
                _ => (0, i + 1),
            };
            if let Some(I::Nonzero {
                src: tested,
                dst: result,
                adjustment: bias,
                true_value,
                false_value,
            }) = input.get(branch)
                && *tested == dst
                && (*result == dst
                    || matches!(input.get(branch+1),Some(I::Set {dst: cleared,value:0}) if *cleared==dst))
            {
                // Constant transfer folding can expose an affine input after
                // boolean recognition. Keep the offset in the predicate;
                // materializing a numeric temporary would lose the old cheap
                // preserving test. Only overwrite/discarded temporaries qualify.
                *changed = true;
                output.push((
                    I::Nonzero {
                        src,
                        dst: *result,
                        adjustment: adjustment.wrapping_add(*bias),
                        true_value: *true_value,
                        false_value: *false_value,
                    },
                    source(i),
                ));
                i = branch + 1;
                continue;
            }
            if let Some(b @ I::Branch { condition, .. }) = input.get(branch)
                && *condition == dst
            {
                *changed = true;
                if let Some((result, t, f)) = constants(b) {
                    if result != dst {
                        output.push((
                            I::Nonzero {
                                src,
                                dst: result,
                                adjustment,
                                true_value: t,
                                false_value: f,
                            },
                            source(i),
                        ));
                    }
                    // Branch consumes its guard, even when the source or a
                    // constant-setting arm aliases that guard.
                    output.push((I::Set { dst, value: 0 }, source(branch)));
                    i = branch + 1;
                } else {
                    output.push((
                        I::Nonzero {
                            src,
                            dst,
                            adjustment,
                            true_value: 1,
                            false_value: 0,
                        },
                        source(i),
                    ));
                    i = branch;
                }
                continue;
            }
        }
        let rewritten = match &input[i] {
            b @ I::Branch {
                condition,
                then_body,
                else_body,
            } => {
                if let Some((dst, t, f)) = constants(b) {
                    *changed = true;
                    if dst != *condition {
                        output.push((
                            I::Nonzero {
                                src: *condition,
                                dst,
                                adjustment: 0,
                                true_value: t,
                                false_value: f,
                            },
                            source(i),
                        ));
                    }
                    I::Set {
                        dst: *condition,
                        value: 0,
                    }
                } else {
                    I::Branch {
                        condition: *condition,
                        then_body: body(then_body, &[], source(i), changed)
                            .into_iter()
                            .map(|(i, _)| i)
                            .collect(),
                        else_body: body(else_body, &[], source(i), changed)
                            .into_iter()
                            .map(|(i, _)| i)
                            .collect(),
                    }
                }
            }
            I::Loop {
                condition,
                body: inner,
            } => I::Loop {
                condition: *condition,
                body: body(inner, &[], source(i), changed)
                    .into_iter()
                    .map(|(i, _)| i)
                    .collect(),
            },
            op => op.clone(),
        };
        output.push((rewritten, source(i)));
        i += 1;
    }
    output
}

pub(crate) fn recognize_nodes(nodes: Vec<Continuation>) -> Vec<Continuation> {
    let mut changed = false;
    nodes
        .into_iter()
        .map(|c| {
            let ops = body(c.body(), c.body_sources(), c.primary_source(), &mut changed);
            let (instructions, sources) = ops.into_iter().unzip();
            Continuation::new(c.id(), c.function(), instructions, c.terminator().clone())
                .with_source_spans(sources, c.terminator_source())
        })
        .collect()
}

pub(crate) fn recognize(program: &ContinuationProgram) -> Cow<'_, ContinuationProgram> {
    let mut changed = false;
    let nodes = program
        .continuations()
        .iter()
        .map(|c| {
            let ops = body(c.body(), c.body_sources(), c.primary_source(), &mut changed);
            let (instructions, sources) = ops.into_iter().unzip();
            Continuation::new(c.id(), c.function(), instructions, c.terminator().clone())
                .with_source_spans(sources, c.terminator_source())
        })
        .collect();
    if !changed {
        return Cow::Borrowed(program);
    }
    Cow::Owned(
        ContinuationProgram::new_with_globals(
            program.main(),
            program.globals().to_vec(),
            program.functions().to_vec(),
            nodes,
        )
        .expect("predicate recognition preserves validated addresses and edges")
        .with_source_files(program.source_files().to_vec()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AbiCodegenOptions, Address, AggregateRegion, ContinuationId, FrameAggregateDescriptor,
        FrameAggregateId, FrameSlot, FunctionDescriptor, FunctionId, GlobalDescriptor, GlobalId,
        ProfileGranularity, Terminator, ValueType,
        lower_continuations_with_profile_and_codegen_options, optimize_annotated_bf,
        run_continuations_with_io,
    };
    fn slot(n: usize) -> Address {
        Address::Frame(FrameSlot::new(n))
    }
    fn id(n: u16) -> ContinuationId {
        ContinuationId::new(n).unwrap()
    }
    fn program(body: Vec<I>) -> ContinuationProgram {
        let f = FunctionId::new(0);
        ContinuationProgram::new_with_globals(
            f,
            vec![GlobalDescriptor::cell(GlobalId::new(0))],
            vec![FunctionDescriptor::new_aggregates(
                f,
                vec![],
                6,
                vec![FrameAggregateDescriptor::new(FrameAggregateId::new(0), 3)],
                0,
                ValueType::Void,
                id(1),
            )],
            vec![Continuation::new(id(1), f, body, Terminator::Halt)],
        )
        .unwrap()
    }
    fn vm(p: &ContinuationProgram, input: &[u8]) -> Vec<u8> {
        let mut output = Vec::new();
        run_continuations_with_io(p, &mut &input[..], &mut output, Default::default(), |_| {})
            .unwrap();
        output
    }
    fn options() -> [AbiCodegenOptions; 4] {
        [
            AbiCodegenOptions::default(),
            AbiCodegenOptions {
                nibble_transfer: true,
                inplace_compare: true,
                anchor_bank: true,
                static_frames: false,
                region_emission: false,
                ..Default::default()
            },
            AbiCodegenOptions {
                left_stack: false,
                bit_pc: false,
                ..Default::default()
            },
            AbiCodegenOptions {
                uniform_frames: true,
                nibble_transfer: true,
                inplace_compare: true,
                ..Default::default()
            },
        ]
    }
    #[test]
    fn explicit_nonzero_preserves_snapshots_wrapping_and_aliases_in_vm_and_bf() {
        for (src, alias) in [
            (slot(0), false),
            (slot(0), true),
            (Address::Global(GlobalId::new(0)), false),
            (Address::Global(GlobalId::new(0)), true),
            (
                Address::ArrayElement {
                    array: AggregateRegion::Frame(FrameAggregateId::new(0)),
                    index: 1,
                },
                false,
            ),
        ] {
            let dst = if alias { src } else { slot(1) };
            for adjustment in [0, 1, 128, 255] {
                for (t, f) in [(1, 0), (0, 1), (17, 255)] {
                    let mut inner = vec![
                        I::Input { dst: src },
                        I::Nonzero {
                            src,
                            dst,
                            adjustment,
                            true_value: t,
                            false_value: f,
                        },
                        I::Output { src },
                        I::Output { src: dst },
                    ];
                    if src == slot(0) {
                        inner.push(I::Compare {
                            left: src,
                            right: slot(2),
                            dst: slot(3),
                            true_value: 1,
                            false_value: 0,
                        });
                    }
                    inner.push(I::Input { dst: slot(4) });
                    let p = program(vec![
                        I::Input { dst: slot(4) },
                        I::Loop {
                            condition: slot(4),
                            body: inner,
                        },
                    ]);
                    let mut input = Vec::new();
                    let mut expected = Vec::new();
                    for v in 0..=255u8 {
                        input.extend([1, v]);
                        let r = if v.wrapping_add(adjustment) != 0 {
                            t
                        } else {
                            f
                        };
                        expected.extend([if alias { r } else { v }, r]);
                    }
                    input.push(0);
                    assert_eq!(vm(&p, &input), expected);
                    for o in options() {
                        let bf = optimize_annotated_bf(
                            &lower_continuations_with_profile_and_codegen_options(
                                &p,
                                ProfileGranularity::Abi,
                                o,
                            )
                            .unwrap(),
                        );
                        let mut source = Vec::new();
                        bf.into_plain()
                            .write_compressed_source(&mut source)
                            .unwrap();
                        assert_eq!(
                            bf_interpreter::run(&source, &input).unwrap(),
                            expected,
                            "src={src:?}, alias={alias}, offset={adjustment}, values={t}/{f}, options={o:?}"
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn legacy_branch_shapes_are_normalized_without_changing_guard_aliasing() {
        for condition in [slot(0), slot(1)] {
            for adjustment in [0, 1, 255] {
                let mut body = vec![
                    I::Input { dst: slot(0) },
                    I::Set {
                        dst: slot(1),
                        value: 89,
                    },
                    I::Copy {
                        src: slot(0),
                        dst: condition,
                    },
                ];
                if adjustment != 0 {
                    body.push(I::AddConst {
                        dst: condition,
                        value: adjustment,
                    });
                }
                body.extend([
                    I::Branch {
                        condition,
                        then_body: vec![I::Output { src: slot(0) }],
                        else_body: vec![I::Output { src: slot(1) }],
                    },
                    I::Output { src: slot(0) },
                    I::Output { src: slot(1) },
                ]);
                let p = program(body);
                let q = recognize(&p);
                assert!(
                    q.continuations()[0]
                        .body()
                        .iter()
                        .any(|i| matches!(i, I::Nonzero { .. }))
                );
                assert_eq!(recognize(&q).as_ref(), q.as_ref());
                for value in 0..=255u8 {
                    assert_eq!(vm(&p, &[value]), vm(&q, &[value]));
                }
                for o in options() {
                    let artifact = lower_continuations_with_profile_and_codegen_options(
                        &p,
                        ProfileGranularity::Instruction,
                        o,
                    )
                    .unwrap();
                    assert!(
                        !artifact
                            .sites()
                            .records()
                            .iter()
                            .any(|s| s.stable_key.starts_with("abi.frame.truth_"))
                    );
                    let bf = optimize_annotated_bf(&artifact).into_plain().to_source();
                    for v in [0, 1, 127, 128, 254, 255] {
                        assert_eq!(
                            bf_interpreter::run(bf.as_bytes(), &[v]).unwrap(),
                            vm(&p, &[v])
                        );
                    }
                }
            }
        }
    }
    #[test]
    fn constant_arms_and_consumed_guards_keep_all_alias_cases() {
        for source in [slot(0), slot(1)] {
            for condition in [slot(0), slot(1)] {
                for dst in [slot(0), slot(1), slot(2)] {
                    for adjustment in [0, 255] {
                        let p = program(vec![
                            I::Input { dst: slot(0) },
                            I::Input { dst: slot(1) },
                            I::Copy {
                                src: source,
                                dst: condition,
                            },
                            I::AddConst {
                                dst: condition,
                                value: adjustment,
                            },
                            I::Branch {
                                condition,
                                then_body: vec![I::Set { dst, value: 17 }],
                                else_body: vec![I::Set { dst, value: 91 }],
                            },
                            I::Output { src: slot(0) },
                            I::Output { src: slot(1) },
                            I::Output { src: slot(2) },
                        ]);
                        let q = recognize(&p);
                        for a in 0..=255u8 {
                            assert_eq!(
                                vm(&p, &[a, a.wrapping_mul(13)]),
                                vm(&q, &[a, a.wrapping_mul(13)])
                            );
                        }
                    }
                }
            }
        }
    }
    #[test]
    fn affine_predicate_inputs_fold_only_when_the_numeric_temporary_is_discarded() {
        for result in [slot(0), slot(1), slot(2)] {
            for discard in [false, true] {
                for (offset, bias) in [(1u8, 255u8), (255, 1), (127, 128)] {
                    let mut ops = vec![
                        I::Input { dst: slot(0) },
                        I::Copy {
                            src: slot(0),
                            dst: slot(1),
                        },
                        I::AddConst {
                            dst: slot(1),
                            value: offset,
                        },
                        I::Nonzero {
                            src: slot(1),
                            dst: result,
                            adjustment: bias,
                            true_value: 17,
                            false_value: 255,
                        },
                    ];
                    if discard {
                        ops.push(I::Set {
                            dst: slot(1),
                            value: 0,
                        });
                    }
                    ops.extend([
                        I::Output { src: slot(0) },
                        I::Output { src: slot(1) },
                        I::Output { src: slot(2) },
                    ]);
                    let p = program(ops);
                    let q = recognize(&p);
                    let folded = !q.continuations()[0]
                        .body()
                        .iter()
                        .any(|i| matches!(i, I::Copy { .. }));
                    assert_eq!(folded, result == slot(1) || discard);
                    for v in 0..=255u8 {
                        assert_eq!(vm(&p, &[v]), vm(&q, &[v]));
                    }
                }
            }
        }
    }

    #[test]
    fn source_pipeline_keeps_predicates_distinct_from_copies() {
        let p = crate::lower_source(
            "void main(){cell a=input();cell b=input();if(a){output(b);}output(a);output(!b);}",
        )
        .unwrap();
        fn visit(xs: &[I]) -> bool {
            xs.iter().any(|i| match i {
                I::Nonzero { .. } => true,
                I::Loop { body, .. } => visit(body),
                I::Branch {
                    then_body,
                    else_body,
                    ..
                } => visit(then_body) || visit(else_body),
                _ => false,
            })
        }
        assert!(p.continuations().iter().any(|c| visit(c.body())));
        for input in [[0, 0], [0, 255], [1, 0], [255, 1]] {
            let bf = crate::compile_continuations(&p).unwrap();
            assert_eq!(
                bf_interpreter::run(bf.as_bytes(), &input).unwrap(),
                vm(&p, &input)
            );
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use crate::*;
    #[test]
    fn public_booleanize_and_not_remain_explicit_and_execute_all_bytes() {
        use SelfhostCirInstruction as I;
        let wire = SelfhostCirProgram::new(
            0,
            0,
            vec![SelfhostCirFunction {
                id: 0,
                entry: 1,
                frame_cells: 1,
                return_type: SelfhostCirReturnType::Void,
                parameters: vec![],
            }],
            vec![SelfhostCirContinuation {
                id: 1,
                function: 0,
                instructions: vec![
                    I::Input { destination: 0 },
                    I::Unary {
                        op: SelfhostCirUnaryOp::Booleanize,
                        destination: 0,
                    },
                    I::Output { source: 0 },
                    I::Unary {
                        op: SelfhostCirUnaryOp::Not,
                        destination: 0,
                    },
                    I::Output { source: 0 },
                ],
                terminator: SelfhostCirTerminator::Halt,
            }],
        )
        .unwrap();
        let wire = SelfhostCirProgram::decode(&wire.encode().unwrap()).unwrap();
        let p = lower_selfhost_cir(&wire).unwrap();
        assert!(
            p.continuations()
                .iter()
                .flat_map(|c| c.body())
                .any(|i| matches!(i, FrameInstruction::Nonzero { .. }))
        );
        let bf = compile_continuations(&p).unwrap();
        for v in 0..=255u8 {
            let expected = if v == 0 { [0, 1] } else { [1, 0] };
            assert_eq!(bf_interpreter::run(bf.as_bytes(), &[v]).unwrap(), expected);
            let mut out = Vec::new();
            run_continuations_with_io(&p, &mut &[v][..], &mut out, Default::default(), |_| {})
                .unwrap();
            assert_eq!(out, expected);
        }
    }
}
