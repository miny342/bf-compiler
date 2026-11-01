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
    for cells in [16, 17, 24, 31, 32, 48, 63, 64, 96, 128, 255, 256, 512] {
        for (nibble, compare, anchor) in [
            (false, false, false),
            (true, false, false),
            (true, true, false),
            (true, true, true),
        ] {
            let bf = optimize_bf(
                &lower_continuations_with_config_and_codegen_options(
                    &cir,
                    AbiConfig::new(cells).unwrap(),
                    AbiCodegenOptions {
                        left_stack: true,
                        static_frames: false,
                        region_emission: false,
                        nibble_transfer: nibble,
                        inplace_compare: compare,
                        anchor_bank: anchor,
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
                    "cells={cells}, nibble={nibble}, compare={compare}, anchor={anchor}, rle={rle}"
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
fn partial_chunks_at_page_boundaries_do_not_overlap_following_local_regions() {
    check(
        "struct P{cell a;cell b;cell c;}void main(){cell[2][256] local;P p=P{a:7,b:8,c:9};cell page=input();cell slot=input();local[page][slot]=255;output(local[page][slot]);output(p.a);output(p.b);output(p.c);}",
        &[1, 255],
        &[255, 7, 8, 9],
    );
}

#[test]
fn packed_fields_survive_recursive_calls_truth_tests_and_aggregate_returns() {
    check(
        "struct P{cell a;cell b;cell c;}P f(P p,cell n){P q=p;if(n){q=f(q,n-1);}q.a+=1;if(q.b){q.c+=1;}return q;}void main(){P a=P{a:250,b:255,c:1};P b=f(a,3);output(a.a);output(a.b);output(a.c);output(b.a);output(b.b);output(b.c);}",
        &[],
        &[250, 255, 1, 254, 255, 5],
    );
}

#[test]
fn shared_resume_outboxes_preserve_live_arguments_and_mixed_result_widths() {
    check(
        "struct W{cell[33] a;}W wide(cell x){W w;w.a[0]=x;w.a[16]=x+1;w.a[32]=x+2;return w;}cell small(cell x){return x+3;}void main(){cell x=input();W a=wide(x);output(a.a[0]);output(a.a[16]);output(a.a[32]);output(small(x));W b=wide(x+7);output(a.a[0]);output(a.a[32]);output(b.a[0]);output(b.a[16]);output(b.a[32]);output(x);}",
        &[251],
        &[251, 252, 253, 254, 251, 253, 2, 3, 4, 251],
    );
}

#[test]
fn packed_local_selectors_keep_neighbouring_values_across_calls() {
    check(
        "cell f(cell n){cell left=37;cell[3] a;cell[7] b;cell right=251;cell i=input();cell j=input();a[i]=255;b[j]=128;if(n){output(f(n-1));}output(a[i]);output(b[j]);output(left);output(right);return a[i]+b[j];}void main(){output(f(2));}",
        &[2, 6, 1, 5, 0, 0],
        &[
            255, 128, 37, 251, 127, 255, 128, 37, 251, 127, 255, 128, 37, 251, 127,
        ],
    );
}

#[test]
fn single_page_selectors_follow_split_fields_and_clear_reused_arrays() {
    check(
        "void f(cell i){cell marker=37;cell[123] a;a[i]=255;output(a[i]);output(a[0]);output(a[122]);output(marker);}void main(){f(input());f(input());f(input());}",
        &[0, 17, 122],
        &[255, 255, 0, 37, 255, 0, 0, 37, 255, 0, 255, 37],
    );
}

#[test]
fn resume_comparison_banks_preserve_calls_and_repeated_borrow_tests() {
    check(
        "cell f(cell a,cell b,cell n){cell x=a<b;cell y=a>b;if(n){output(f(a,b,n-1));}output(x);output(y);output(a);output(b);return x+y+y;}void main(){cell a=input();cell b=input();output(f(a,b,2));a=input();b=input();output(f(a,b,1));}",
        &[255, 1, 0, 255],
        &[
            0, 1, 255, 1, 2, 0, 1, 255, 1, 2, 0, 1, 255, 1, 2, 1, 0, 0, 255, 1, 1, 0, 0, 255, 1,
        ],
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
        unlimited_tape: false,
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

#[test]
fn wide_stack_chunks_preserve_anchor_phases_across_deep_recursion() {
    let mut input = Vec::new();
    let mut expected = Vec::new();
    let initial = 247_u8;
    for depth in [0_u8, 1, 14, 15, 16, 17, 30, 31, 32, 33, 63, 64] {
        input.extend([1, initial, depth]);
        for level in (0..depth).rev() {
            let value = initial.wrapping_add(level);
            expected.extend([value, value]);
        }
        expected.extend([
            initial.wrapping_add(depth.wrapping_mul(2)).wrapping_add(1),
            initial.wrapping_add(depth).wrapping_add(1),
        ]);
    }
    input.push(0);
    check(
        "cell g;cell[2][256] arena;cell f(cell n){cell saved=g;arena[1][n]=saved;g+=1;if(n){cell r=f(n-1);output(saved);output(arena[1][n]);return r+1;}return g;}void main(){cell go=input();while(go){g=input();output(f(input()));output(g);go=input();}}",
        &input,
        &expected,
    );
}
