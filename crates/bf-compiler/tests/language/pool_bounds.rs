use bf_compiler::{
    AbiCodegenOptions, ContinuationOptimizationOptions, lower_continuations_with_codegen_options,
    lower_source_with_options, optimize_bf, run_continuations_with_io,
};
use bf_interpreter::{RunOptions, run_with_options};

#[test]
fn unchecked_pool_preserves_valid_calls_aggregates_and_cross_bank_spans() {
    assert!(AbiCodegenOptions::default().pool_bounds_checks);
    let source = "struct Id{cell b;cell p;cell s;}struct P{cell a;cell b;cell c;}
        cell[2][256][256] arena;cell[5] small;
        void put(Id id,P p){store(arena[id.b][id.p][id.s],p);}
        P get(Id id){P p;load(p,arena[id.b][id.p][id.s]);return p;}
        void main(){cell go=input();while(go){Id id=Id{b:input(),p:input(),s:input()};
        P a=P{a:1,b:0,c:255};put(id,a);P p=get(id);cell i=4;small[i]=77;
        output(p.a);output(p.b);output(p.c);output(id.b);output(id.p);output(id.s);
        output(small[i]);output(a.c);go=input();}}";
    let cir = lower_source_with_options(
        source,
        ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    let mut input = Vec::new();
    for (b, p, s) in [
        (0, 0, 0),
        (0, 255, 254),
        (0, 255, 255),
        (1, 0, 0),
        (1, 255, 253),
    ] {
        input.extend([1, b, p, s]);
    }
    input.push(0);
    let mut expected = Vec::new();
    run_continuations_with_io(
        &cir,
        &mut input.as_slice(),
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for (uniform_frames, static_frames, region_emission) in [
        (true, false, false),
        (false, false, false),
        (false, true, true),
    ] {
        for nibble_transfer in [false, true] {
            for pool_bounds_checks in [true, false] {
                let bf = optimize_bf(
                    &lower_continuations_with_codegen_options(
                        &cir,
                        AbiCodegenOptions {
                            pool_bounds_checks,
                            uniform_frames,
                            static_frames,
                            region_emission,
                            nibble_transfer,
                            left_stack: true,
                            unlimited_tape: true,
                            ..Default::default()
                        },
                    )
                    .unwrap(),
                );
                let mut code = Vec::new();
                bf.write_compressed_source(&mut code).unwrap();
                let mut count = None;
                for disabled in [false, true] {
                    let result = run_with_options(
                        &code,
                        &input,
                        RunOptions {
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
                        "uniform={uniform_frames} static={static_frames} nibble={nibble_transfer} checks={pool_bounds_checks} RLE={disabled}"
                    );
                    if let Some(previous) = count {
                        assert_eq!(previous, result.stats.executed_rle_instructions);
                    }
                    count = Some(result.stats.executed_rle_instructions);
                }
            }
        }
    }
}
