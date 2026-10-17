use super::*;
use crate::backend::layout_plan::build_layouts;

#[test]
fn packet_markers_transfer_all_byte_values_both_directions_and_restore_zero_guards() {
    let p = crate::lower_source("void main() {}").unwrap();
    let config = AbiConfig::default();
    let layouts = build_layouts(&p, config).unwrap();
    let storage = StaticLayout::new(config, p.globals()).unwrap();
    let portal = PortalPlan::new(&p).unwrap();
    for width in [1, 20, 31, 37, 50, 98] {
        for reverse in [false, true] {
            let mut e = AbiEmitter::new(
                &p,
                &layouts,
                &storage,
                &portal,
                config,
                ProfileGranularity::Abi,
            );
            let (near, far) = (200, 66_000);
            let (src, dst) = if reverse { (far, near) } else { (near, far) };
            let marker = src + width as isize + 4;
            let canaries = [
                (src - 1, 53),
                (src + width as isize + 1, 107),
                (dst - 1, 61),
                (dst + width as isize + 1, 93),
                (marker - 1, 17),
                (marker + width as isize + 1, 211),
            ];
            for (pos, value) in canaries {
                e.set(pos, value);
            }
            e.move_to(0);
            e.emit_operation(AnnotatedBfOperation::Input);
            let body = e.capture_infallible(|e| {
                for i in 0..width {
                    e.move_to(src + i as isize);
                    e.emit_operation(AnnotatedBfOperation::Input);
                }
                e.slide_array_packet_from_markers(src, dst, marker, width);
                for i in 0..width {
                    for pos in [dst + i as isize, src + i as isize, marker + i as isize] {
                        e.move_to(pos);
                        e.emit_operation(AnnotatedBfOperation::Output);
                    }
                }
                for (pos, _) in canaries {
                    e.move_to(pos);
                    e.emit_operation(AnnotatedBfOperation::Output);
                }
                for pos in [
                    src + width as isize,
                    dst + width as isize,
                    marker + width as isize,
                ] {
                    e.move_to(pos);
                    e.emit_operation(AnnotatedBfOperation::Output);
                }
                // Clear the delivered packet for the next request. The source,
                // source sentinel and all marker cells are already zero.
                for i in 0..width {
                    e.clear(dst + i as isize);
                }
                e.move_to(0);
                e.emit_operation(AnnotatedBfOperation::Input);
            });
            e.emit_loop(body);
            let bf = optimize_annotated_bf(&AnnotatedBfProgram::new(e.output, e.sites));
            let mut compressed = Vec::new();
            bf.into_plain()
                .write_compressed_source(&mut compressed)
                .unwrap();
            let mut input = Vec::new();
            let mut expected = Vec::new();
            for value in 0..=255u8 {
                input.push(1);
                for i in 0..width {
                    let byte = value.wrapping_add((i * 17) as u8);
                    input.push(byte);
                    expected.extend([byte, 0, 0]);
                }
                expected.extend(canaries.map(|(_, v)| v));
                expected.extend([0, 0, 0]);
            }
            input.push(0);
            // Loop movement is dynamic: counters must still agree with plain
            // RLE execution, including 0/255 data and repeated requests.
            let mut counts = None;
            for rle in [false, true] {
                let run = bf_interpreter::run_with_options(
                    &compressed,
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
                    run.output, expected,
                    "width={width}, reverse={reverse}, rle={rle}"
                );
                let current = (
                    run.stats.executed_rle_instructions,
                    run.stats.executed_instructions,
                );
                if let Some(previous) = counts {
                    assert_eq!(previous, current);
                }
                counts = Some(current);
            }
        }
    }
}
