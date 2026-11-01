use bf_compiler::{
    AbiCodegenOptions, ContinuationOptimizationOptions, lower_continuations_with_codegen_options,
    lower_source_with_options,
};
use bf_interpreter::{ProgressOptions, RunOptions, run_with_options};
use std::{sync::Arc, time::Duration};

fn check(source: &str, input: &[u8], expected: &[u8]) {
    check_with_portal(source, input, expected, true);
}

fn check_with_portal(source: &str, input: &[u8], expected: &[u8], array_portal: bool) {
    let program = lower_source_with_options(
        source,
        ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    for static_frames in [false, true] {
        for triple in [false, true] {
            for region_emission in [false, true] {
                let program = lower_continuations_with_codegen_options(
                    &program,
                    AbiCodegenOptions {
                        left_stack: true,
                        array_portal,
                        stack_cells: 4096,
                        static_frames,
                        region_emission,
                        nibble_transfer: triple,
                        anchor_bank: triple,
                        inplace_compare: triple,
                        unlimited_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut bf = Vec::new();
                program.write_compressed_source(&mut bf).unwrap();
                let mut native_rle_count = None;
                for rle in [false, true] {
                    let run = run_with_options(
                        &bf,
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
                                        p.elapsed < Duration::from_secs(10),
                                        "left stack did not terminate: {p:?}"
                                    )
                                }),
                            }),
                            ..Default::default()
                        },
                    )
                    .unwrap();
                    assert_eq!(
                        run.output, expected,
                        "static={static_frames} triple={triple} regions={region_emission} RLE only={rle}"
                    );
                    if let Some(native) = native_rle_count {
                        assert_eq!(native, run.stats.executed_rle_instructions);
                    } else {
                        native_rle_count = Some(run.stats.executed_rle_instructions);
                    }
                }
            }
        }
    }
}

#[test]
fn packed_single_page_local_arrays_work_in_fixed_and_dynamic_contexts() {
    check(
        "cell g;void f(cell i){cell marker=9;cell[7] a;a[i]=255;g+=1;output(a[i]);output(marker);output(g);}void main(){g=3;f(6);f(0);}",
        &[],
        &[255, 9, 4, 255, 9, 5],
    );
}

#[test]
fn left_stack_rejects_byte_pc_and_insufficient_reservation() {
    let program = lower_source_with_options("void main(){output(65);}", Default::default())
        .unwrap()
        .0;
    for options in [
        AbiCodegenOptions {
            left_stack: true,
            bit_pc: false,
            unlimited_tape: true,
            ..Default::default()
        },
        AbiCodegenOptions {
            left_stack: true,
            stack_cells: 1,
            static_frames: false,
            unlimited_tape: true,
            ..Default::default()
        },
        AbiCodegenOptions {
            left_stack: true,
            unlimited_tape: false,
            ..Default::default()
        },
    ] {
        assert!(lower_continuations_with_codegen_options(&program, options).is_err());
    }
}

#[test]
fn left_scalar_body_and_loop() {
    check(
        "void main(){cell n=input();while(n){output(n);n-=1;}output(42);}",
        b"\x03",
        b"\x03\x02\x01*",
    );
}

#[test]
fn left_recursive_calls_preserve_values_and_return_packets() {
    check(
        "cell f(cell n){if(n){return f(n-1)+n;}return 0;}
           void main(){output(f(input()));output(f(2));}",
        b"\x04",
        b"\x0a\x03",
    );
}

#[test]
fn left_global_scalar_navigation() {
    check(
        "cell g;cell f(cell n){if(n){g+=n;return f(n-1);}return g;}
           void main(){g=input();output(f(3));output(g);}",
        b"\x05",
        b"\x0b\x0b",
    );
}

#[test]
fn left_global_scalar_and_constant_field_copies_preserve_sources() {
    check(
        "struct S{cell value;}S g;cell scalar;
         cell f(){cell x=g.value;cell y=scalar;output(x);output(y);
           output(g.value);return x+y;}
         void main(){cell i=4;while(i){g.value=input();scalar=input();
           output(f());output(scalar);output(g.value);i-=1;}}",
        &[0, 255, 1, 127, 127, 1, 255, 0],
        &[
            0, 255, 0, 255, 255, 0, 1, 127, 1, 128, 127, 1, 127, 1, 127, 128, 1, 127, 255, 0, 255,
            255, 0, 255,
        ],
    );
}

#[test]
fn left_static_to_static_copies_preserve_snapshot_and_shared_scratch() {
    check(
        "cell a;cell b;struct S{cell x;cell y;}S first;S second;
         void main(){cell n=4;while(n){a=input();b=a;first.x=a;first.y=a+1;
           second=first;first.x=0;output(a);output(b);output(second.x);
           output(second.y);n-=1;}}",
        &[0, 1, 127, 255],
        &[0, 0, 0, 1, 1, 1, 1, 2, 127, 127, 127, 128, 255, 255, 255, 0],
    );
}

#[test]
fn left_mixed_frame_sizes_and_aggregate_returns() {
    let mut source = String::from("cell f(cell x){return x+1;}void main(){");
    for i in 0..33 {
        source.push_str(&format!("cell v{i}=input();"));
    }
    source.push_str("cell y=f(6);");
    for i in 0..33 {
        source.push_str(&format!("output(v{i});"));
    }
    source.push_str("output(y);}");
    let data = (0..33).map(|v| v as u8 + 1).collect::<Vec<_>>();
    let mut expected = data.clone();
    expected.push(7);
    check(&source, &data, &expected);
    check(
        "struct P{cell[33] a;cell last;}P make(P p){p.last+=1;return p;}
           void main(){P p=P{last:70};p.a[0]=65;p.a[32]=90;p=make(p);
             output(p.a[0]);output(p.a[32]);output(p.last);}",
        b"",
        b"AZG",
    );
}

#[test]
fn left_fixed_global_calls() {
    check(
        "cell g;cell f(cell n){g+=n;return g;}
           void main(){g=5;output(f(3));output(f(2));}",
        b"",
        b"\x08\x0a",
    );
}

#[test]
fn left_region_terminal_selection_preserves_outgoing_packets() {
    check(
        "cell g; cell a(cell n){g+=1;return n+1;}
           cell b(cell n){g+=2;return n+2;}
           cell f(cell n){if(n==1){return a(n);}else{return b(n);}}
           void main(){output(f(input()));output(f(input()));output(g);}",
        &[1, 3],
        &[2, 5, 3],
    );
}

#[test]
fn left_global_and_local_array_portals() {
    check(
        "cell[256] g;cell read(cell i){return g[i];}
           void main(){cell i=input();g[i]=input();output(read(i));cell[32] a;
             a[i]=9;output(a[i]);}",
        b"\x1fA",
        b"A\x09",
    );
}

#[test]
fn left_legacy_portal_opt_out_preserves_scalar_and_aggregate_values() {
    check_with_portal(
        "struct P{cell a;cell b;cell c;}P[128] g;
         void main(){cell i=input();g[i]=P{a:65,c:90};P p=g[i];
           output(p.a);output(p.c);cell[32] local;local[3]=7;output(local[3]);}",
        &[127],
        b"AZ\x07",
        false,
    );
}

#[test]
fn left_local_multi_page_and_global_aggregate_portals() {
    check(
        "struct P{cell a;cell b;cell c;}P[128] g;
           void main(){cell i=input();g[i]=P{a:65,c:90};P p=g[i];
             output(p.a);output(p.b);output(p.c);cell[2][256] a;
             a[1][i]=77;output(a[1][i]);}",
        b"\x7f",
        b"A\0ZM",
    );
}

#[test]
fn left_global_bulk_portal_buffers_cross_chunk_and_page_boundaries() {
    for width in [17, 33, 64] {
        let source = format!(
            "struct P{{cell[{width}] a;}}P[8] g;
             void main(){{cell i=input();P p;p.a[0]=65;p.a[{}]=90;g[i]=p;
               P q=g[i];output(q.a[0]);output(q.a[{}]);output(p.a[0]);}}",
            width - 1,
            width - 1,
        );
        check(&source, &[7], b"AZA");
    }
}

#[test]
fn left_wide_global_portal() {
    check(
        "cell[2][256][256] g;cell read(cell b,cell p,cell s){return g[b][p][s];}
           void main(){cell b=input();cell p=input();cell s=input();g[b][p][s]=input();
             output(read(b,p,s));g[0][0][0]=9;output(g[0][0][0]);}",
        b"\x01\xff\xffA",
        b"A\x09",
    );
}

#[test]
fn left_pool_bounds_preserve_neighboring_objects() {
    for i in [2, 3, 255] {
        check(
            "cell[3] a;cell[3] b;void main(){cell i=input();a[0]=65;b[0]=90;
             a[i]=7;output(a[0]);output(b[0]);output(a[i]);}",
            &[i],
            &[65, 90, if i < 3 { 7 } else { 0 }],
        );
    }
    check(
        "cell[2][150] a;cell[3] b;void main(){cell i=input();cell j=input();
           b[0]=90;a[i][j]=7;output(a[i][j]);output(b[0]);}",
        &[255, 255],
        &[0, 90],
    );
}

#[test]
fn left_pool_heap_base_and_static_operands_share_the_same_payload() {
    check(
        "cell[2][256][256] a;cell[2][256][256] b;cell[17] small;
         void main(){cell n=input();cell p=input();cell s=input();
           a[n][p][s]=65;b[n][p][s]=90;small[16]=7;
           output(a[n][p][s]);output(b[n][p][s]);output(small[16]);}",
        &[1, 255, 255],
        b"AZ\x07",
    );
}

#[test]
fn left_portal_staging_preserves_live_caller_slots() {
    let mut source = String::from("cell[256] g;void main(){");
    for i in 0..33 {
        source.push_str(&format!("cell v{i}=input();"));
    }
    source.push_str("cell i=input();g[i]=65;output(i);output(g[i]);");
    for i in 0..33 {
        source.push_str(&format!("output(v{i});"));
    }
    source.push('}');
    let mut input = (0..33).map(|v| v as u8 + 1).collect::<Vec<_>>();
    input.push(31);
    let mut expected = vec![31, 65];
    expected.extend_from_slice(&input[..33]);
    check(&source, &input, &expected);
}

#[test]
fn left_nibble_portals_and_transport_free_leaf_results_use_the_same_caller_prefix() {
    check(
        "struct P{cell a;cell b;cell c;}cell[2][256][256] arena;
         P make(cell n){return P{a:n,b:n+1,c:n+2};}
         cell bump(cell n){return n+3;}
         void main(){cell bank=input();cell n=input();arena[bank][0][0]=n;
           P p=make(n);output(p.a);output(p.b);output(p.c);output(bump(n));
           output(arena[bank][0][0]);}",
        &[1, 255],
        &[255, 0, 1, 2, 255],
    );
}
