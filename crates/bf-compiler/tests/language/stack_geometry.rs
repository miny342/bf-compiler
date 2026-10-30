use bf_compiler::{
    AbiCodegenOptions, AbiConfig, ContinuationOptimizationOptions,
    lower_continuations_with_config_and_codegen_options, lower_source_with_options, optimize_bf,
};
use bf_interpreter::{RunOptions, run_with_options};

fn check(source: &str, input: &[u8], expected: &[u8]) {
    let cir = lower_source_with_options(
        source,
        ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    for cells in [16, 17, 32, 64, 96, 128, 255, 256, 512] {
        for nibble in [false, true] {
            let bf = optimize_bf(
                &lower_continuations_with_config_and_codegen_options(
                    &cir,
                    AbiConfig::new(cells).unwrap(),
                    AbiCodegenOptions {
                        left_stack: true,
                        static_frames: false,
                        region_emission: false,
                        nibble_transfer: nibble,
                        unlimited_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap(),
            );
            let mut code = Vec::new();
            bf.write_compressed_source(&mut code).unwrap();
            let mut counts = None;
            for rle in [false, true] {
                let run = run_with_options(
                    &code,
                    input,
                    RunOptions {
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
                    run.output, expected,
                    "cells={cells}, nibble={nibble}, rle={rle}"
                );
                if let Some(previous) = counts {
                    assert_eq!(previous, run.stats.executed_rle_instructions);
                }
                counts = Some(run.stats.executed_rle_instructions);
            }
        }
    }
}

#[test]
fn wide_stack_chunks_preserve_recursion_and_scalar_globals() {
    check(
        "cell g;cell f(cell n){if(n){g+=n;return f(n-1)+n;}return g;}void main(){g=input();output(f(3));output(g);}",
        &[5],
        &[17, 11],
    );
}

#[test]
fn wide_stack_chunks_keep_local_and_global_portal_geometry_separate() {
    check(
        "cell[2][256][256] arena;void main(){cell[33] local;cell i=input();local[i]=255;arena[1][3][i]=local[i];output(arena[1][3][i]);output(local[i]);output(local[0]);}",
        &[32],
        &[255, 255, 0],
    );
}

#[test]
fn wide_stack_chunks_preserve_aggregate_arguments_results_and_local_fallback() {
    check(
        "struct P{cell a;cell b;cell c;}P f(P p){p.b+=1;return p;}void main(){P[17] local;cell i=input();local[i]=P{a:127,b:255,c:1};P p=f(local[i]);output(p.a);output(p.b);output(p.c);output(local[i].b);}",
        &[16],
        &[127, 0, 1, 255],
    );
}

#[test]
fn unlimited_tape_also_removes_the_old_per_function_frame_capacity_limit() {
    use bf_compiler::{
        Address, Continuation, ContinuationId, ContinuationProgram, FrameInstruction, FrameSlot,
        FunctionDescriptor, FunctionId, Terminator, ValueType,
    };
    let main = FunctionId::new(0);
    let entry = ContinuationId::new(1).unwrap();
    let value = Address::Frame(FrameSlot::new(39_999));
    let cir = ContinuationProgram::new(
        main,
        vec![FunctionDescriptor::new(
            main,
            vec![],
            40_000,
            ValueType::Void,
            entry,
        )],
        vec![Continuation::new(
            entry,
            main,
            vec![
                FrameInstruction::Set {
                    dst: value,
                    value: 65,
                },
                FrameInstruction::Output { src: value },
            ],
            Terminator::Halt,
        )],
    )
    .unwrap();
    let options = AbiCodegenOptions {
        left_stack: false,
        static_frames: false,
        region_emission: false,
        ..Default::default()
    };
    assert!(matches!(
        lower_continuations_with_config_and_codegen_options(
            &cir,
            AbiConfig::new(256).unwrap(),
            options
        ),
        Err(bf_compiler::AbiCodegenError::Layout(
            bf_compiler::FrameLayoutError::FrameTooLarge { .. }
        ))
    ));
    let bf = optimize_bf(
        &lower_continuations_with_config_and_codegen_options(
            &cir,
            AbiConfig::new(256).unwrap(),
            AbiCodegenOptions {
                unlimited_tape: true,
                ..options
            },
        )
        .unwrap(),
    );
    let mut code = Vec::new();
    bf.write_compressed_source(&mut code).unwrap();
    assert_eq!(
        run_with_options(
            &code,
            b"",
            RunOptions {
                unbounded_tape: true,
                ..Default::default()
            }
        )
        .unwrap()
        .output,
        b"A"
    );
}
