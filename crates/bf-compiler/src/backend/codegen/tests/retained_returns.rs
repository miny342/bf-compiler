//! Returned aggregate leaves must survive only until immediate resume consumption.
use super::*;

#[test]
fn retained_aggregate_arrays_cross_chunks_and_leave_polling_cells_zero() {
    use FrameInstruction as I;
    let main = FunctionId::new(0);
    let f = FunctionId::new(1);
    let a = crate::FrameAggregateId::new(0);
    let region = AggregateRegion::Frame(a);
    let at = |index| Address::ArrayElement {
        array: region,
        index,
    };
    let guard = Address::Frame(FrameSlot::new(0));
    let mut observe = vec![I::AggregateCopy {
        src: AggregateRegion::Outbox,
        dst: region,
        cells: 33,
    }];
    observe.extend((0..33).map(|i| I::Output { src: at(i) }));
    let p = ContinuationProgram::new(
        main,
        vec![
            FunctionDescriptor::new_aggregates(
                main,
                vec![],
                1,
                vec![crate::FrameAggregateDescriptor::new(a, 33)],
                33,
                ValueType::Void,
                id(1),
            ),
            FunctionDescriptor::new_aggregates(
                f,
                vec![],
                0,
                vec![crate::FrameAggregateDescriptor::new(a, 33)],
                0,
                ValueType::Array(33),
                id(5),
            ),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![I::Input { dst: guard }],
                Terminator::Branch {
                    condition: guard,
                    then_target: id(2),
                    else_target: id(3),
                },
            ),
            Continuation::new(
                id(2),
                main,
                vec![],
                Terminator::Call {
                    callee: f,
                    arguments: vec![],
                    return_to: id(4),
                },
            ),
            Continuation::new(id(3), main, vec![], Terminator::Halt),
            Continuation::new(id(4), main, observe, Terminator::Goto { target: id(1) }),
            Continuation::new(
                id(5),
                f,
                (0..33).map(|i| I::Input { dst: at(i) }).collect(),
                Terminator::Return {
                    value: Some(ValueOperand::Array(region)),
                },
            ),
        ],
    )
    .unwrap();
    let mut input = Vec::new();
    let mut expected = Vec::new();
    for value in [0u8, 1, 127, 128, 254, 255] {
        input.push(1);
        for i in 0..33 {
            let byte = value.wrapping_add(i);
            input.push(byte);
            expected.push(byte);
        }
    }
    input.push(0);
    for width in [16, 24, 32, 64] {
        let a = lower_continuations_annotated_with_options(
            &p,
            AbiConfig::new(width).unwrap(),
            ProfileGranularity::Continuation,
            AbiCodegenOptions {
                left_stack: true,
                static_frames: false,
                region_emission: false,
                unlimited_tape: true,
                nibble_transfer: true,
                ..Default::default()
            },
        )
        .unwrap();
        let artifact = optimize_annotated_bf(&a).profile_artifact(true);
        assert!(
            artifact
                .map
                .sites
                .iter()
                .any(|s| s.attributes.contains_key("retained_aggregate_callees"))
        );
        for rle in [false, true] {
            let r = bf_interpreter::run_with_options(
                artifact.source.as_bytes(),
                &input,
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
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
            assert_eq!(r.output, expected, "D{width} RLE={rle}");
        }
    }
}

#[test]
fn retained_aggregate_subranges_do_not_overwrite_another_return_leaf() {
    use FrameInstruction as I;
    let main = FunctionId::new(0);
    let f = FunctionId::new(1);
    let a = crate::FrameAggregateId::new(0);
    let region = AggregateRegion::Frame(a);
    let at = |index| Address::ArrayElement {
        array: region,
        index,
    };
    let slot = |i| Address::Frame(FrameSlot::new(i));
    let mut read = vec![I::Input { dst: slot(1) }];
    read.extend((0..4).map(|i| I::Input { dst: at(i) }));
    let mut observe = vec![I::AggregateCopy {
        src: AggregateRegion::Outbox,
        dst: region,
        cells: 3,
    }];
    observe.extend((0..3).map(|i| I::Output { src: at(i) }));
    let p = ContinuationProgram::new(
        main,
        vec![
            FunctionDescriptor::new_aggregates(
                main,
                vec![],
                2,
                vec![crate::FrameAggregateDescriptor::new(a, 4)],
                3,
                ValueType::Void,
                id(1),
            ),
            FunctionDescriptor::new_aggregates(
                f,
                vec![
                    ParameterLocation::Aggregate(a),
                    ParameterLocation::Cell(FrameSlot::new(0)),
                ],
                1,
                vec![crate::FrameAggregateDescriptor::new(a, 4)],
                0,
                ValueType::Aggregate { cells: 3 },
                id(5),
            ),
        ],
        vec![
            Continuation::new(
                id(1),
                main,
                vec![I::Input { dst: slot(0) }],
                Terminator::Branch {
                    condition: slot(0),
                    then_target: id(2),
                    else_target: id(3),
                },
            ),
            Continuation::new(
                id(2),
                main,
                read,
                Terminator::Call {
                    callee: f,
                    arguments: vec![
                        ValueOperand::aggregate(region, 4),
                        ValueOperand::Cell(slot(1)),
                    ],
                    return_to: id(4),
                },
            ),
            Continuation::new(id(3), main, vec![], Terminator::Halt),
            Continuation::new(id(4), main, observe, Terminator::Goto { target: id(1) }),
            Continuation::new(
                id(5),
                f,
                vec![],
                Terminator::Branch {
                    condition: slot(0),
                    then_target: id(6),
                    else_target: id(7),
                },
            ),
            Continuation::new(
                id(6),
                f,
                vec![],
                Terminator::Return {
                    value: Some(ValueOperand::Aggregate {
                        region,
                        offset: 1,
                        cells: 3,
                    }),
                },
            ),
            Continuation::new(
                id(7),
                f,
                vec![],
                Terminator::Return {
                    value: Some(ValueOperand::aggregate(region, 3)),
                },
            ),
        ],
    )
    .unwrap();
    let mut input = Vec::new();
    for value in 0..=255u8 {
        for condition in [0, 1] {
            input.extend([
                1,
                condition,
                value,
                value ^ 137,
                value.wrapping_add(71),
                value.wrapping_neg(),
            ]);
        }
    }
    input.push(0);
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &p,
        &mut input.as_slice(),
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for width in [16, 24, 32, 64] {
        let a = lower_continuations_annotated_with_options(
            &p,
            AbiConfig::new(width).unwrap(),
            ProfileGranularity::Continuation,
            AbiCodegenOptions {
                left_stack: true,
                static_frames: false,
                region_emission: false,
                unlimited_tape: true,
                nibble_transfer: true,
                ..Default::default()
            },
        )
        .unwrap();
        let artifact = optimize_annotated_bf(&a).profile_artifact(true);
        assert!(artifact.map.sites.iter().any(|s| {
            s.attributes
                .get("retained_aggregate_leaves")
                .is_some_and(|n| n == "2")
        }));
        for rle in [false, true] {
            let actual = bf_interpreter::run_with_options(
                artifact.source.as_bytes(),
                &input,
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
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
            assert_eq!(actual.output, expected, "D{width} RLE={rle}");
        }
    }
}

#[test]
fn retained_aggregate_results_cover_forwarding_recursion_and_both_portal_guards() {
    let source = "
        struct T {cell a;cell b;cell c;}
        cell[256] g;
        T step(T x) {x.a+=3;x.b+=1;return x;}
        T wrapped(T x) {return step(x);}
        T recurse(T x,cell n) {if(n){x=recurse(x,n-1);x.b+=1;}return x;}
        T read_global(cell i) {T x;x.a=g[i];x.b=g[i+1];x.c=g[i+2];return x;}
        void main() {
            cell[256] local;
            cell again=input();
            while(again) {
                T x;x.a=input();x.b=input();x.c=input();cell n=input();cell i=x.a;
                T y=recurse(wrapped(x),n);
                g[i]=y.a;g[i+1]=y.b;g[i+2]=y.c;
                T z=read_global(i);
                output(z.a);output(z.b);output(z.c);
                local[i]=z.a;output(local[i]);
                again=input();
            }
        }";
    let p = crate::lower_source_with_options(
        source,
        crate::ContinuationOptimizationOptions {
            inline_functions: false,
            ..Default::default()
        },
    )
    .unwrap()
    .0;
    let mut input = Vec::new();
    for value in 0..=255u8 {
        input.extend([1, value, value.wrapping_neg(), value ^ 165, value % 4]);
    }
    input.push(0);
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &p,
        &mut input.as_slice(),
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for width in [16, 24, 32, 64] {
        for nibble in [false, true] {
            let a = lower_continuations_annotated_with_options(
                &p,
                AbiConfig::new(width).unwrap(),
                ProfileGranularity::Continuation,
                AbiCodegenOptions {
                    left_stack: true,
                    static_frames: false,
                    region_emission: false,
                    unlimited_tape: true,
                    nibble_transfer: nibble,
                    inplace_compare: true,
                    anchor_bank: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let artifact = optimize_annotated_bf(&a).profile_artifact(true);
            assert_eq!(
                nibble || std::env::var("BFC_EVAL_CALLEE_AGGREGATES").as_deref() == Ok("1"),
                artifact
                    .map
                    .sites
                    .iter()
                    .any(|s| s.attributes.contains_key("retained_aggregate_callees"))
            );
            let mut logical_rle = None;
            for rle_only in [false, true] {
                let r = bf_interpreter::run_with_options(
                    artifact.source.as_bytes(),
                    &input,
                    bf_interpreter::RunOptions {
                        unbounded_tape: true,
                        collect_stats: true,
                        disable_clear: rle_only,
                        disable_scan: rle_only,
                        disable_transfer: rle_only,
                        disable_countdown: rle_only,
                        disable_remote_transfer: rle_only,
                        disable_compare: rle_only,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    r.output, expected,
                    "D{width} nibble={nibble} RLE-only={rle_only}"
                );
                let count = r.stats.executed_rle_instructions;
                assert_eq!(*logical_rle.get_or_insert(count), count);
            }
        }
    }
}
