use super::*;

#[test]
fn wide_payload_slide_preserves_data_canaries_and_drains_borrowed_bits() {
    let program = crate::lower_source("cell[2][256][256] g; void main() {}").unwrap();
    for compact in [false, true] {
        let config = AbiConfig::default()
            .with_array_portal(true)
            .with_array_portal_buffer(64)
            .with_wide_portal_header(compact);
        let layouts = crate::backend::layout_plan::build_layouts(&program, config).unwrap();
        let storage = StaticLayout::new_unbounded(config, program.globals()).unwrap();
        let portal = PortalPlan::new(&program).unwrap();
        // Width 8 uses every borrowed bit and the dedicated zero sentinel;
        // width 9 deliberately exercises the unchanged unrolled fallback.
        for width in [2, 3, 8, 9] {
            for slot in [0, 15, 255] {
                for operation in [Operation::Load, Operation::Store] {
                    let mut e = AbiEmitter::new(
                        &program,
                        &layouts,
                        &storage,
                        &portal,
                        config,
                        ProfileGranularity::Abi,
                    );
                    e.wide_payload_slide = true;
                    let target = |index| {
                        aggregate_element_physical_offset(index, config).unwrap() as isize
                            + config.wide_portal_bias()
                    };
                    let canaries = [(target(slot) - 1, 53), (target(slot + width), 107)];
                    for (cell, value) in canaries {
                        e.set(cell, value);
                    }
                    let a = Accessor {
                        entry: program.functions()[0].entry(),
                        function: program.main(),
                        region: GlobalId::new(0),
                        operation,
                        cells: 131072,
                        width,
                    };
                    e.move_to(0);
                    e.emit_operation(AnnotatedBfOperation::Input);
                    let body = e.capture_infallible(|e| {
                        for i in 0..width {
                            e.move_to(target(slot + i));
                            e.emit_operation(AnnotatedBfOperation::Input);
                            if operation == Operation::Store {
                                e.move_to(DATA + i as isize);
                                e.emit_operation(AnnotatedBfOperation::Input);
                            }
                        }
                        e.wide_payload(a, slot).unwrap();
                        for i in 0..width {
                            for cell in [
                                target(slot + i),
                                DATA + i as isize,
                                DATA + width as isize + i as isize,
                            ] {
                                e.move_to(cell);
                                e.emit_operation(AnnotatedBfOperation::Output);
                            }
                            e.clear(DATA + width as isize + i as isize);
                        }
                        // Observe without clearing: repeated requests must not
                        // leave markers, restore bytes, or a dirty sentinel.
                        for cell in (BITS..=BIT_ZERO).chain([RESTORE]) {
                            e.move_to(cell);
                            e.emit_operation(AnnotatedBfOperation::Output);
                        }
                        for (cell, _) in canaries {
                            e.move_to(cell);
                            e.emit_operation(AnnotatedBfOperation::Output);
                        }
                        e.move_to(0);
                        e.emit_operation(AnnotatedBfOperation::Input);
                    });
                    e.emit_loop(body);
                    let bf = optimize_annotated_bf(&AnnotatedBfProgram::new(e.output, e.sites));
                    let mut code = Vec::new();
                    bf.into_plain().write_compressed_source(&mut code).unwrap();
                    let mut input = Vec::new();
                    let mut expected = Vec::new();
                    for value in [0u8, 1, 16, 127, 255] {
                        input.push(1);
                        for i in 0..width {
                            let old = value.wrapping_add((i * 17) as u8);
                            let new = value.rotate_left(1).wrapping_add((i * 7) as u8);
                            input.push(old);
                            expected.extend(if operation == Operation::Load {
                                [old, 0, old]
                            } else {
                                input.push(new);
                                [new, 0, 0]
                            });
                        }
                        expected.extend([0; (BIT_ZERO - BITS + 2) as usize]);
                        expected.extend(canaries.map(|(_, value)| value));
                    }
                    input.push(0);
                    let mut count = None;
                    for rle in [false, true] {
                        let result = bf_interpreter::run_with_options(
                            &code,
                            &input,
                            bf_interpreter::RunOptions {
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
                            result.output,
                            expected,
                            "compact={compact} width={width} slot={slot} read={} RLE={rle}",
                            operation == Operation::Load
                        );
                        let current = (
                            result.stats.executed_instructions,
                            result.stats.executed_rle_instructions,
                        );
                        if let Some(previous) = count {
                            assert_eq!(previous, current);
                        }
                        count = Some(current);
                    }
                }
            }
        }
    }
}
