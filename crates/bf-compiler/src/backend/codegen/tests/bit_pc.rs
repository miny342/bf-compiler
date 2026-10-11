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
    for regions in [false, true] {
        for extras in [false, true] {
            let options = AbiCodegenOptions {
                bit_pc: true,
                static_frames: false,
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
                "regions={regions} extras={extras}"
            );
            if !regions && !extras {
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

#[test]
fn recursive_calls_and_consumed_resume_packets() {
    check(&recursive_countdown_program(), b"");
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
fn bit_pc_requires_dynamic_frames_for_now() {
    let program = crate::lower_source("void main() {}").unwrap();
    assert_eq!(
        lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                bit_pc: true,
                ..Default::default()
            }
        )
        .unwrap_err(),
        AbiCodegenError::BitPcWithStaticFrames
    );
}

#[test]
fn all_sixteen_bits_and_maximum_continuation_code_execute() {
    let main = FunctionId::new(0);
    let function = FunctionDescriptor::new(main, vec![], 1, ValueType::Void, id(1));
    let cs = (1..=u16::MAX)
        .map(|value| {
            Continuation::new(
                id(value),
                main,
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
                } else {
                    vec![]
                },
                if value == 1 {
                    Terminator::Goto {
                        target: id(u16::MAX),
                    }
                } else {
                    Terminator::Halt
                },
            )
        })
        .collect();
    let program = ContinuationProgram::new(main, vec![function], cs).unwrap();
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
    assert_eq!(run(&compressed, b"").unwrap(), b"Z");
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
        b"Z"
    );
}
