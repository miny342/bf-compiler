use super::*;
use crate::backend::layout_plan::build_layouts;

#[test]
fn aggregate_slide_advances_all_cursors_preserves_canaries_and_exact_rle_counts() {
    let p = crate::lower_source("void main() {}").unwrap();
    let config = AbiConfig::default();
    let layouts = build_layouts(&p, config).unwrap();
    let storage = StaticLayout::new(config, p.globals()).unwrap();
    let portal = PortalPlan::new(&p).unwrap();
    for width in [2, 3, 8, 9, 16, 17, 33, 64] {
        for read in [false, true] {
            let mut e = AbiEmitter::new(
                &p,
                &layouts,
                &storage,
                &portal,
                config,
                ProfileGranularity::Abi,
            );
            let (data, marker, target) = (100, 300, 600);
            let canaries = [
                (data - 1, 53),
                (data + width as isize, 107),
                (marker - 1, 61),
                (marker + width as isize + 1, 93),
                (target - 1, 17),
                (target + width as isize, 211),
            ];
            for (cell, value) in canaries {
                e.set(cell, value);
            }
            e.move_to(0);
            e.emit_operation(AnnotatedBfOperation::Input);
            let body = e.capture_infallible(|e| {
                for i in 0..width {
                    e.move_to(target + i as isize);
                    e.emit_operation(AnnotatedBfOperation::Input);
                    e.clear(data + i as isize);
                    if !read {
                        e.move_to(data + i as isize);
                        e.emit_operation(AnnotatedBfOperation::Input);
                    }
                }
                e.array_slide_segment(marker, data, target, width, read);
                for i in 0..width {
                    for cell in [target + i as isize, data + i as isize, marker + i as isize] {
                        e.move_to(cell);
                        e.emit_operation(AnnotatedBfOperation::Output);
                    }
                }
                for (cell, _) in canaries {
                    e.move_to(cell);
                    e.emit_operation(AnnotatedBfOperation::Output);
                }
                e.move_to(marker + width as isize);
                e.emit_operation(AnnotatedBfOperation::Output);
                e.move_to(0);
                e.emit_operation(AnnotatedBfOperation::Input);
            });
            e.emit_loop(body);
            let bf = optimize_annotated_bf(&AnnotatedBfProgram::new(e.output, e.sites)).to_source();
            let mut input = Vec::new();
            let mut expected = Vec::new();
            for value in 0..=255u8 {
                input.push(1);
                for i in 0..width {
                    let old = value.wrapping_add((i * 17) as u8);
                    let new = value.rotate_left(1).wrapping_add((i * 7) as u8);
                    input.push(old);
                    if !read {
                        input.push(new);
                    }
                    expected.extend(if read { [old, old, 0] } else { [new, 0, 0] });
                }
                expected.extend(canaries.map(|(_, value)| value));
                expected.push(0);
            }
            input.push(0);
            let mut counts = None;
            for rle in [false, true] {
                let result = bf_interpreter::run_with_options(
                    bf.as_bytes(),
                    &input,
                    bf_interpreter::RunOptions {
                        collect_stats: true,
                        disable_clear: rle,
                        disable_transfer: rle,
                        disable_scan: rle,
                        disable_countdown: rle,
                        disable_remote_transfer: rle,
                        disable_compare: rle,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    result.output, expected,
                    "width={width}, read={read}, rle={rle}"
                );
                let current = (
                    result.stats.executed_rle_instructions,
                    result.stats.executed_instructions,
                );
                if let Some(before) = counts {
                    assert_eq!(before, current);
                }
                counts = Some(current);
            }
        }
    }
}

#[test]
fn page_slide_uses_zero_destination_as_guard_and_moves_back_without_scratch() {
    let p = crate::lower_source("void main() {}").unwrap();
    let config = AbiConfig::default();
    let layouts = build_layouts(&p, config).unwrap();
    let storage = StaticLayout::new(config, p.globals()).unwrap();
    let portal = PortalPlan::new(&p).unwrap();
    for width in [2, 3, 4, 8, 9, 16, 17, 33, 64] {
        for delta in [323, 65536] {
            let mut e = AbiEmitter::new(
                &p,
                &layouts,
                &storage,
                &portal,
                config,
                ProfileGranularity::Abi,
            );
            let source = 100;
            let destination = source + delta;
            let canaries = [
                (source - 1, 53),
                (source + width as isize + 1, 107),
                (destination - 1, 61),
                (destination + width as isize + 1, 93),
            ];
            for (cell, value) in canaries {
                e.set(cell, value);
            }
            e.move_to(0);
            e.emit_operation(AnnotatedBfOperation::Input);
            let body = e.capture_infallible(|e| {
                for i in 0..width {
                    e.move_to(source + i as isize);
                    e.emit_operation(AnnotatedBfOperation::Input);
                }
                for (from, to) in [(source, destination), (destination, source)] {
                    e.slide_array_buffer_to_zero(from, to, width);
                    for i in 0..width {
                        for cell in [from + i as isize, to + i as isize] {
                            e.move_to(cell);
                            e.emit_operation(AnnotatedBfOperation::Output);
                        }
                    }
                    for cell in [source + width as isize, destination + width as isize] {
                        e.move_to(cell);
                        e.emit_operation(AnnotatedBfOperation::Output);
                    }
                    for (cell, _) in canaries {
                        e.move_to(cell);
                        e.emit_operation(AnnotatedBfOperation::Output);
                    }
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
            for value in 0..=255u8 {
                input.push(1);
                for i in 0..width {
                    input.push(value.wrapping_add((i * 17) as u8));
                }
                for _ in 0..2 {
                    for i in 0..width {
                        expected.extend([0, value.wrapping_add((i * 17) as u8)]);
                    }
                    expected.extend([0, 0]);
                    expected.extend(canaries.map(|(_, v)| v));
                }
            }
            input.push(0);
            let mut counts = None;
            for rle in [false, true] {
                let result = bf_interpreter::run_with_options(
                    &code,
                    &input,
                    bf_interpreter::RunOptions {
                        unbounded_tape: true,
                        collect_stats: true,
                        disable_clear: rle,
                        disable_transfer: rle,
                        disable_scan: rle,
                        disable_countdown: rle,
                        disable_remote_transfer: rle,
                        disable_compare: rle,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    result.output, expected,
                    "width={width}, delta={delta}, rle={rle}"
                );
                let current = (
                    result.stats.executed_rle_instructions,
                    result.stats.executed_instructions,
                );
                if let Some(before) = counts {
                    assert_eq!(before, current);
                }
                counts = Some(current);
            }
        }
    }
}
