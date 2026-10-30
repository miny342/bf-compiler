//! Whole-request transport must preserve snapshot and public offset semantics.
use super::*;

fn program(width: usize, index: usize, offset_alias: bool) -> ContinuationProgram {
    let main = FunctionId::new(0);
    let global = AggregateRegion::Global(GlobalId::new(0));
    let local = AggregateRegion::Frame(crate::FrameAggregateId::new(0));
    let at = |array, index| Address::ArrayElement { array, index };
    let offset = if offset_alias {
        LogicalOffset::new(at(local, 0), at(local, 1))
    } else {
        LogicalOffset::new(
            Address::Frame(FrameSlot::new(0)),
            Address::Frame(FrameSlot::new(1)),
        )
    };
    let reset = || {
        vec![
            FrameInstruction::Set {
                dst: offset.low,
                value: index as u8,
            },
            FrameInstruction::Set {
                dst: offset.high,
                value: (index >> 8) as u8,
            },
        ]
    };
    let observe = || {
        let mut body = vec![
            FrameInstruction::Output { src: offset.low },
            FrameInstruction::Output { src: offset.high },
        ];
        body.extend(
            (index - 1..=index + width).map(|i| FrameInstruction::Output { src: at(global, i) }),
        );
        body
    };
    let mut nodes = Vec::new();
    for round in 0..2u16 {
        let base = 1 + round * 3;
        let mut init = reset();
        if round == 0 {
            init.extend((index - 1..=index + width).enumerate().map(|(i, n)| {
                FrameInstruction::Set {
                    dst: at(global, n),
                    value: [0, 255, 17, 211, 1, 107][i % 6],
                }
            }));
            init.extend((0..width).map(|i| FrameInstruction::Set {
                dst: at(local, i),
                value: 93,
            }));
            // Initializing the local also changed aliased offset lanes.
            init.extend(reset());
        }
        nodes.push(Continuation::new(
            id(base),
            main,
            init,
            Terminator::AggregateStore {
                destination: global,
                offset,
                source: ValueOperand::Aggregate {
                    region: global,
                    offset: index - 1,
                    cells: width,
                },
                cells: width,
                return_to: id(base + 1),
            },
        ));
        let mut body = observe();
        body.extend(reset());
        nodes.push(Continuation::new(
            id(base + 1),
            main,
            body,
            Terminator::AggregateLoad {
                source: global,
                offset,
                destination: ValueOperand::Aggregate {
                    region: global,
                    offset: index + 1,
                    cells: width,
                },
                cells: width,
                return_to: id(base + 2),
            },
        ));
        let mut body = observe();
        body.extend(reset());
        nodes.push(Continuation::new(
            id(base + 2),
            main,
            body,
            Terminator::AggregateLoad {
                source: global,
                offset,
                destination: ValueOperand::Aggregate {
                    region: local,
                    offset: 0,
                    cells: width,
                },
                cells: width,
                return_to: id(if round == 0 { 4 } else { 7 }),
            },
        ));
    }
    let mut body = observe();
    body.extend((0..width).map(|i| FrameInstruction::Output { src: at(local, i) }));
    // Mix scalar and aggregate helpers for this same array.
    body.extend(reset());
    nodes.push(Continuation::new(
        id(7),
        main,
        body,
        Terminator::AggregateLoad {
            source: global,
            offset,
            destination: ValueOperand::Cell(Address::Frame(FrameSlot::new(2))),
            cells: 1,
            return_to: id(8),
        },
    ));
    nodes.push(Continuation::new(
        id(8),
        main,
        vec![FrameInstruction::Output {
            src: Address::Frame(FrameSlot::new(2)),
        }],
        Terminator::Halt,
    ));
    ContinuationProgram::new_with_globals(
        main,
        vec![crate::GlobalDescriptor::aggregate(
            GlobalId::new(0),
            (index + width + 1).max(512),
        )],
        vec![FunctionDescriptor::new_aggregates(
            main,
            vec![],
            3,
            vec![crate::FrameAggregateDescriptor::new(
                crate::FrameAggregateId::new(0),
                width,
            )],
            0,
            ValueType::Void,
            id(1),
        )],
        nodes,
    )
    .unwrap()
}

#[test]
fn aggregate_portal_preserves_overlaps_offsets_and_page_boundaries() {
    for (width, index) in [
        (2, 15),
        (3, 255),
        (3, 32766),
        (8, 252),
        (16, 4095),
        (17, 255),
        (33, 240),
        (64, 65536 - 65),
        (65, 255),
    ] {
        let program = program(width, index, false);
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &program,
            &mut &b""[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        for nibble_transfer in [false, true] {
            let options = AbiCodegenOptions {
                array_portal: true,
                nibble_transfer,
                anchor_bank: nibble_transfer,
                unlimited_tape: true,
                ..Default::default()
            };
            let bf = lower_continuations_with_codegen_options(&program, options).unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            let run = bf_interpreter::run_with_options(
                &source,
                b"",
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                run.output, expected,
                "width={width}, index={index}, bits={nibble_transfer}"
            );
        }
    }
}

#[test]
fn packed_global_pages_mix_scalar_accesses_and_large_aggregate_fallback() {
    let source = r"
struct Wide { cell[256] bytes; cell tail; }
Wide[2] records;
cell marker;
void visit(cell depth, cell index, cell slot) {
    Wide local;
    local.bytes[0] = depth;
    local.bytes[15] = 255;
    local.bytes[16] = 17;
    local.bytes[255] = 211;
    local.tail = depth + 31;
    records[index] = local;
    records[index].bytes[slot] = depth + 1;
    if (depth) { visit(depth - 1, 1 - index, slot); }
    Wide result = records[index];
    output(result.bytes[0]); output(result.bytes[15]);
    output(result.bytes[16]); output(result.bytes[255]); output(result.tail);
    output(local.bytes[15]); output(local.bytes[255]); output(local.tail);
    marker += 1;
}
void main() { cell slot = input(); visit(1, 0, slot); output(marker); }
";
    let program = crate::lower_source(source).unwrap();
    for slot in [0, 15, 16, 254, 255] {
        let input = [slot];
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &program,
            &mut &input[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        for nibble_transfer in [false, true] {
            for static_frames in [false, true] {
                let bf = lower_continuations_with_codegen_options(
                    &program,
                    AbiCodegenOptions {
                        array_portal: true,
                        nibble_transfer,
                        anchor_bank: nibble_transfer,
                        static_frames,
                        unlimited_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                let mut source = Vec::new();
                bf.write_compressed_source(&mut source).unwrap();
                let run = bf_interpreter::run_with_options(
                    &source,
                    &input,
                    bf_interpreter::RunOptions {
                        unbounded_tape: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    run.output, expected,
                    "slot={slot}, nibble={nibble_transfer}, static={static_frames}"
                );
            }
        }
    }
}

#[test]
fn aggregate_portal_matches_rle_counters_and_output_offset_aliases() {
    for alias in [false, true] {
        let program = program(3, 255, alias);
        let plan = array_portal::Plan::new(&program, true, true, false).unwrap();
        if alias && !plan.accessors.iter().any(|a| a.width > 1) {
            continue;
        }
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &program,
            &mut &b""[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        let bf = lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                array_portal: true,
                nibble_transfer: true,
                anchor_bank: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut source = Vec::new();
        bf.write_compressed_source(&mut source).unwrap();
        let mut counts = None;
        for disabled in [false, true] {
            let run = bf_interpreter::run_with_options(
                &source,
                b"",
                bf_interpreter::RunOptions {
                    collect_stats: true,
                    disable_clear: disabled,
                    disable_transfer: disabled,
                    disable_scan: disabled,
                    disable_countdown: disabled,
                    disable_remote_transfer: disabled,
                    disable_compare: disabled,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(run.output, expected, "alias={alias}, RLE={disabled}");
            let current = (
                run.stats.executed_rle_instructions,
                run.stats.executed_instructions,
            );
            if let Some(previous) = counts {
                assert_eq!(current, previous);
            }
            counts = Some(current);
        }
    }
}

#[test]
fn aggregate_portal_dynamic_callers_keep_recursive_locals_and_returns() {
    let program = crate::lower_source(
        r"
        struct Triple { cell a; cell b; cell c; }
        Triple[256] nodes;
        cell rec(cell depth) {
            cell index = input();
            Triple v;
            v.a = input(); v.b = input(); v.c = input();
            nodes[index] = v;
            if (depth) { output(rec(depth-1)); }
            Triple r = nodes[index];
            output(r.a); output(r.b); output(r.c);
            output(v.a); output(v.b); output(v.c);
            return index;
        }
        void main() { output(rec(2)); }
    ",
    )
    .unwrap();
    let input = [85, 0, 255, 17, 170, 255, 1, 211, 255, 107, 16, 0];
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &program,
        &mut &input[..],
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for static_frames in [false, true] {
        for nibble_transfer in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &program,
                AbiCodegenOptions {
                    array_portal: true,
                    static_frames,
                    nibble_transfer,
                    anchor_bank: nibble_transfer,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            let run =
                bf_interpreter::run_with_options(&source, &input, Default::default()).unwrap();
            assert_eq!(
                run.output, expected,
                "fixed={static_frames}, bits={nibble_transfer}"
            );
        }
    }
}

#[test]
fn aggregate_portal_shares_an_array_with_other_widths_and_preserves_result_lanes() {
    let original = program(8, 255, false);
    let mut nodes = original.continuations().to_vec();
    for node in &mut nodes {
        let mut terminal = node.terminator().clone();
        // Retain width eight on the other requests and width one at the end.
        if node.id() == id(2)
            && let Terminator::AggregateLoad {
                cells, destination, ..
            } = &mut terminal
        {
            *cells = 3;
            if let ValueOperand::Aggregate { cells, .. } = destination {
                *cells = 3;
            }
        }
        let mut body = node.body().to_vec();
        if node.id() == id(1) {
            body.push(FrameInstruction::Set {
                dst: Address::AbiValue,
                value: 53,
            });
            body.push(FrameInstruction::Set {
                dst: Address::ArrayElement {
                    array: AggregateRegion::Outbox,
                    index: 0,
                },
                value: 107,
            });
        }
        body.push(FrameInstruction::Output {
            src: Address::AbiValue,
        });
        body.push(FrameInstruction::Output {
            src: Address::ArrayElement {
                array: AggregateRegion::Outbox,
                index: 0,
            },
        });
        *node = Continuation::new(node.id(), node.function(), body, terminal);
    }
    let f = original.function(original.main()).unwrap();
    let program = ContinuationProgram::new_with_globals(
        original.main(),
        original.globals().to_vec(),
        vec![FunctionDescriptor::new_aggregates(
            f.id(),
            vec![],
            f.frame_slots(),
            f.frame_aggregates().to_vec(),
            1,
            f.return_type(),
            f.entry(),
        )],
        nodes,
    )
    .unwrap();
    let mut expected = Vec::new();
    crate::run_continuations_with_io(
        &program,
        &mut &b""[..],
        &mut expected,
        Default::default(),
        |_| {},
    )
    .unwrap();
    for nibble_transfer in [false, true] {
        let bf = lower_continuations_with_codegen_options(
            &program,
            AbiCodegenOptions {
                array_portal: true,
                nibble_transfer,
                anchor_bank: nibble_transfer,
                ..Default::default()
            },
        )
        .unwrap();
        let mut source = Vec::new();
        bf.write_compressed_source(&mut source).unwrap();
        let run = bf_interpreter::run_with_options(&source, b"", Default::default()).unwrap();
        assert_eq!(run.output, expected, "bits={nibble_transfer}");
    }
}

#[test]
fn retained_sixteen_bit_cursor_slide_increment_covers_every_nonoverflowing_value() {
    let program = crate::lower_source("void main() {}").unwrap();
    let config = AbiConfig::default().with_array_portal_root_buffer(96);
    let layouts = build_layouts(&program, config).unwrap();
    let storage = StaticLayout::new(config, program.globals()).unwrap();
    let portal = PortalPlan::new(&program).unwrap();
    let mut e = AbiEmitter::new(
        &program,
        &layouts,
        &storage,
        &portal,
        config,
        ProfileGranularity::Abi,
    );
    e.nibble_transfer = true;
    e.move_to(200);
    e.position = 0;
    let cursor = e.array_iterative_root_start();
    e.set(cursor - 1, 53);
    e.set(cursor + 17, 107);
    e.move_to(0);
    e.emit_operation(AnnotatedBfOperation::Input);
    let body = e.capture_infallible(|e| {
        e.array_iterative_increment();
        for bit in 0..16 {
            e.move_to(cursor + 1 + bit);
            e.emit_operation(AnnotatedBfOperation::Output);
        }
        for cell in [cursor - 1, cursor, cursor + 17] {
            e.move_to(cell);
            e.emit_operation(AnnotatedBfOperation::Output);
        }
        e.move_to(0);
        e.emit_operation(AnnotatedBfOperation::Input);
    });
    e.emit_loop(body);
    let source = optimize_annotated_bf(&AnnotatedBfProgram::new(e.output, e.sites)).to_source();
    let mut input = vec![1; 65535];
    input.push(0);
    let mut expected = Vec::new();
    for value in 1..=65535u32 {
        expected.extend((0..16).map(|bit| ((value >> bit) & 1) as u8));
        expected.extend([53, 0, 107]);
    }
    let mut counts = None;
    for disabled in [false, true] {
        let run = bf_interpreter::run_with_options(
            source.as_bytes(),
            &input,
            bf_interpreter::RunOptions {
                collect_stats: true,
                disable_clear: disabled,
                disable_transfer: disabled,
                disable_scan: disabled,
                disable_countdown: disabled,
                disable_remote_transfer: disabled,
                disable_compare: disabled,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(run.output, expected, "RLE={disabled}");
        let current = (
            run.stats.executed_rle_instructions,
            run.stats.executed_instructions,
        );
        if let Some(previous) = counts {
            assert_eq!(current, previous);
        }
        counts = Some(current);
    }
}

#[test]
fn aggregate_portal_slide_cursors_cover_borrowed_bits_and_page_sentinels() {
    // Width eight borrows the consumed slot bits, width nine uses separate
    // markers. Starting at slot 255 forces the two-loop page-boundary path.
    for (width, index) in [
        (7, 240),
        (8, 248),
        (8, 255),
        (9, 255),
        (16, 255),
        (17, 4095),
        (32, 65536 - 33),
        (33, 4095),
        (64, 65536 - 257),
    ] {
        let p = program(width, index, false);
        let mut expected = Vec::new();
        crate::run_continuations_with_io(
            &p,
            &mut &b""[..],
            &mut expected,
            Default::default(),
            |_| {},
        )
        .unwrap();
        for nibble_transfer in [false, true] {
            let bf = lower_continuations_with_codegen_options(
                &p,
                AbiCodegenOptions {
                    array_portal: true,
                    nibble_transfer,
                    anchor_bank: true,
                    unlimited_tape: true,
                    ..Default::default()
                },
            )
            .unwrap();
            let mut source = Vec::new();
            bf.write_compressed_source(&mut source).unwrap();
            let result = bf_interpreter::run_with_options(
                &source,
                b"",
                bf_interpreter::RunOptions {
                    unbounded_tape: true,
                    collect_stats: true,
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(
                result.output, expected,
                "width={width}, index={index}, nibble={nibble_transfer}"
            );
            if nibble_transfer && matches!(width, 8 | 9 | 33) {
                let rle = bf_interpreter::run_with_options(
                    &source,
                    b"",
                    bf_interpreter::RunOptions {
                        unbounded_tape: true,
                        collect_stats: true,
                        disable_clear: true,
                        disable_transfer: true,
                        disable_scan: true,
                        disable_countdown: true,
                        disable_remote_transfer: true,
                        disable_compare: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(rle.output, expected);
                assert_eq!(
                    rle.stats.executed_rle_instructions,
                    result.stats.executed_rle_instructions
                );
                assert_eq!(
                    rle.stats.executed_instructions,
                    result.stats.executed_instructions
                );
            }
        }
    }
}
