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
    check_bf(&cir, input, expected);
}

fn check_bf(cir: &bf_compiler::ContinuationProgram, input: &[u8], expected: &[u8]) {
    for nibble in [false, true] {
        for compare in [false, true] {
            for anchor_bank in [false, true] {
                let bf = optimize_bf(
                    &lower_continuations_with_codegen_options(
                        cir,
                        AbiCodegenOptions {
                            uniform_frames: true,
                            anchor_bank,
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
                        "nibble={nibble}, compare={compare}, anchor={anchor_bank}, rle={rle}"
                    );
                    if let Some(previous) = count {
                        assert_eq!(previous, run.stats.executed_rle_instructions);
                    }
                    count = Some(run.stats.executed_rle_instructions);
                }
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

#[test]
fn uniform_wide_requests_preserve_every_byte_and_live_indices() {
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for value in 0..=u8::MAX {
        let bank = value & 1;
        let page = value;
        let slot = value.wrapping_mul(7);
        let bytes = [value, value.wrapping_add(1), 255 - value];
        input.extend([1, bank, page, slot]);
        input.extend(bytes);
        expected.extend(bytes);
        expected.extend([bank, page, slot]);
    }
    input.push(0);
    check(
        "cell[2][256][256] arena;void main(){cell go=input();while(go){cell b=input();cell p=input();cell s=input();cell[3] bytes;bytes[0]=input();bytes[1]=input();bytes[2]=input();store(arena[b][p][s],bytes);bytes[0]=9;bytes[1]=9;bytes[2]=9;load(bytes,arena[b][p][s]);output(bytes[0]);output(bytes[1]);output(bytes[2]);output(b);output(p);output(s);go=input();}}",
        &input,
        &expected,
    );
}

#[test]
fn uniform_pooled_bulk_bounds_reject_the_whole_span_and_keep_neighbours() {
    let source = "cell[32][256][256] arena;cell[256] neighbour;void main(){cell go=input();while(go){cell b=input();cell p=input();cell s=input();arena[31][255][255]=91;arena[0][0][0]=92;neighbour[0]=93;cell[3] bytes;bytes[0]=1;bytes[1]=2;bytes[2]=3;store(arena[b][p][s],bytes);load(bytes,arena[b][p][s]);output(bytes[0]);output(bytes[1]);output(bytes[2]);output(b);output(p);output(s);output(arena[31][255][255]);output(arena[0][0][0]);output(neighbour[0]);go=input();}}";
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for (b, p, s) in [
        (0, 0, 0),
        (0, 255, 255),
        (1, 0, 0),
        (31, 255, 252),
        (31, 255, 253),
        (31, 255, 254),
        (31, 255, 255),
        (32, 0, 0),
        (255, 255, 255),
    ] {
        input.extend([1, b, p, s]);
        let index = (usize::from(b) << 16) | (usize::from(p) << 8) | usize::from(s);
        let valid = index <= 0x1ffffd;
        expected.extend(if valid { [1, 2, 3] } else { [0, 0, 0] });
        expected.extend([
            b,
            p,
            s,
            if index == 0x1ffffd { 3 } else { 91 },
            if index == 0 { 1 } else { 92 },
            93,
        ]);
    }
    input.push(0);
    // The CIR VM reports an error on an invalid span; BF portals retain their
    // existing zero-read/no-write contract and must not touch a pooled neighbour.
    let cir = lower_source_with_options(
        source,
        ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    check_bf(&cir, &input, &expected);
}

#[test]
fn uniform_anchor_phases_survive_recursive_global_and_portal_accesses() {
    let mut input = Vec::new();
    let mut expected = Vec::new();
    let initial = 247_u8;
    for depth in [0_u8, 1, 2, 14, 15, 16, 17, 30, 31, 32, 33, 63, 64] {
        input.extend([1, initial, depth]);
        for level in (0..depth).rev() {
            let saved = initial.wrapping_add(level);
            expected.extend([saved, saved]);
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
