use bf_compiler::{
    AbiCodegenOptions, ContinuationOptimizationOptions, lower_continuations_with_codegen_options,
    lower_source_with_options, optimize_bf,
};
use bf_interpreter::{ProgressOptions, RunOptions, run_with_options};
use std::{sync::Arc, time::Duration};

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
    let mut vm_output = Vec::new();
    bf_compiler::run_continuations_with_io(
        &cir,
        &mut &input[..],
        &mut vm_output,
        Default::default(),
        |_| {},
    )
    .unwrap();
    assert_eq!(vm_output, expected, "CIR oracle");
    for nibble in [false, true] {
        for compare in [false, true] {
            let bf = optimize_bf(
                &lower_continuations_with_codegen_options(
                    &cir,
                    AbiCodegenOptions {
                        uniform_frames: true,
                        unlimited_tape: true,
                        stack_cells: 8192,
                        nibble_transfer: nibble,
                        inplace_compare: compare,
                        ..Default::default()
                    },
                )
                .unwrap(),
            );
            let mut code = Vec::new();
            bf.write_compressed_source(&mut code).unwrap();
            let mut count = None;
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
                        progress: Some(ProgressOptions {
                            interval: Some(Duration::from_millis(50)),
                            interrupted: || false,
                            callback: Arc::new(|p| {
                                assert!(
                                    p.elapsed < Duration::from_secs(5),
                                    "uniform frames did not terminate: {p:?}"
                                )
                            }),
                        }),
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    run.output, expected,
                    "nibble={nibble}, compare={compare}, rle={rle}"
                );
                if let Some(previous) = count {
                    assert_eq!(previous, run.stats.executed_rle_instructions);
                }
                count = Some(run.stats.executed_rle_instructions);
            }
        }
    }
}

#[test]
fn uniform_calls_recursion_and_scalar_globals() {
    check(
        "cell g;cell f(cell n){if(n){g+=n;return f(n-1)+n;}return g;}void main(){g=input();output(f(3));output(g);}",
        &[5],
        &[17, 11],
    );
}

#[test]
fn uniform_loops_and_comparisons() {
    check(
        "void main(){cell a=input();cell b=input();while(a<b){output(a);a+=1;}if(a==b){output(65);}output(a>b);}",
        &[2, 5],
        &[2, 3, 4, 65, 0],
    );
}

#[test]
fn uniform_local_and_global_arrays() {
    check(
        "cell[2][256][256] arena;void main(){cell[33] local;cell i=input();local[i]=255;arena[1][3][i]=local[i];output(arena[1][3][i]);output(local[i]);output(local[0]);}",
        &[32],
        &[255, 255, 0],
    );
}

#[test]
fn uniform_local_aggregate_arguments_and_results() {
    check(
        "struct P{cell a;cell b;cell c;}P f(P p){p.b+=1;return p;}void main(){P[17] local;cell i=input();local[i]=P{a:127,b:255,c:1};P p=f(local[i]);output(p.a);output(p.b);output(p.c);output(local[i].b);}",
        &[16],
        &[127, 0, 1, 255],
    );
}

#[test]
fn uniform_repeated_mixed_width_returns_and_global_copies() {
    check(
        "struct P{cell[33] a;cell last;}P make(P p){p.last+=1;return p;}cell g;cell f(cell x){g=x;return g+1;}void main(){P p=P{last:70};p.a[0]=65;p.a[32]=90;cell n=3;while(n){p=make(p);output(f(n));output(p.a[0]);output(p.a[32]);output(p.last);n-=1;}}",
        b"",
        &[4, 65, 90, 71, 3, 65, 90, 72, 2, 65, 90, 73],
    );
}

#[test]
fn uniform_global_bulk_load_and_store_cross_pages() {
    check(
        "cell[2][256] arena;void main(){cell[3] bytes;bytes[0]=input();bytes[1]=input();bytes[2]=input();cell p=input();cell s=input();store(arena[p][s],bytes);bytes[0]=9;bytes[1]=9;bytes[2]=9;load(bytes,arena[p][s]);output(bytes[0]);output(bytes[1]);output(bytes[2]);output(p);output(s);}",
        &[0, 255, 127, 0, 255],
        &[0, 255, 127, 0, 255],
    );
}
