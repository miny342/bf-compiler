//! Explicit artifact export for scripts/portal-profile; excluded from normal runs.
use super::support::transport_fixture;
use super::*;
use std::{fs, io::Write, path::Path};

#[test]
#[ignore = "exports benchmark artifacts only when explicitly requested"]
fn export_portal_transport_fixtures() {
    let root =
        std::env::var_os("BFC_PORTAL_PROBE_OUTPUT").expect("BFC_PORTAL_PROBE_OUTPUT required");
    let root = Path::new(&root).canonicalize().unwrap();
    let tmp = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tmp")
        .canonicalize()
        .unwrap();
    assert!(
        root.starts_with(tmp),
        "artifacts must be under repository tmp"
    );
    let nibble_transfer = match std::env::var("BFC_PORTAL_NIBBLE_TRANSFER").as_deref() {
        Ok("1") => true,
        Err(std::env::VarError::NotPresent) | Ok("0") => false,
        _ => panic!("BFC_PORTAL_NIBBLE_TRANSFER must be 0 or 1"),
    };
    for padding in [16, 256, 65280] {
        let (artifact, chunks) = transport_fixture(padding, nibble_transfer);
        for (suffix, contents) in [
            ("bf", artifact.source),
            ("bfmap.json", artifact.map.to_json_pretty().unwrap()),
            (
                "fixture.json",
                serde_json::json!({"kind":"transport", "padding_cells":padding,
                "stack_chunks":chunks, "request_bytes":7, "nibble_transfer":nibble_transfer,
                "note":"controlled request bytes; no dispatcher or accessor"})
                .to_string(),
            ),
        ] {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join(format!("transport-{padding}.{suffix}")))
                .unwrap();
            file.write_all(contents.as_bytes()).unwrap();
        }
    }
}

#[test]
#[ignore = "exports bit decomposition split benchmarks only when explicitly requested"]
fn export_bit_decomposition_split_fixtures() {
    let root = std::env::var_os("BFC_BIT_SPLIT_OUTPUT").expect("BFC_BIT_SPLIT_OUTPUT required");
    let root = Path::new(&root).canonicalize().unwrap();
    let tmp = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tmp")
        .canonicalize()
        .unwrap();
    assert!(
        root.starts_with(tmp),
        "artifacts must be under repository tmp"
    );
    let program = crate::lower_source("void main() {}").unwrap();
    let config = AbiConfig::default();
    let layouts = build_layouts(&program, config).unwrap();
    let storage = StaticLayout::new(config, program.globals()).unwrap();
    let portal = PortalPlan::new(&program).unwrap();
    let mut rows = Vec::new();
    for first in [3, 19, 101, 1025] {
        for split in 0..=8 {
            let mut e = AbiEmitter::new(
                &program,
                &layouts,
                &storage,
                &portal,
                config,
                ProfileGranularity::Abi,
            );
            if split == 0 {
                e.decompose_zeroed_bits(0, first, 8);
            } else {
                e.decompose_unrolled_bits(0, first, first - 1, 8, split);
            }
            let bf =
                optimize_annotated_bf(&AnnotatedBfProgram::new(e.output, e.sites)).into_plain();
            let stem = format!("{first}-{split}-core");
            fs::write(root.join(format!("{stem}.bf")), bf.to_source()).unwrap();
            let mut compact = Vec::new();
            bf.write_compressed_source(&mut compact).unwrap();
            fs::write(root.join(format!("{stem}.bfrle")), &compact).unwrap();
            rows.push(serde_json::json!({"first":first,"lower_bits":split,
                "upper_bits":8-split,"plain_bytes":bf.source_len(),
                "compressed_bytes":compact.len(),
                "note":if split==0 {"reference bit flips"} else {"unrolled case tables"}}));
        }
    }
    fs::write(
        root.join("sizes.json"),
        serde_json::to_string_pretty(&rows).unwrap(),
    )
    .unwrap();

    // Compare the originally proposed runtime upper counter separately from
    // the production emitter's statically known upper-bit updates.
    let scan_root = root.join("scan");
    fs::create_dir_all(&scan_root).unwrap();
    let mut rows = Vec::new();
    for first in [3, 19, 101, 1025] {
        for split in 1..=8 {
            let mut e = AbiEmitter::new(
                &program,
                &layouts,
                &storage,
                &portal,
                config,
                ProfileGranularity::Abi,
            );
            emit_scan_upper_bit_cases(&mut e, first, split);
            let bf =
                optimize_annotated_bf(&AnnotatedBfProgram::new(e.output, e.sites)).into_plain();
            let stem = format!("{first}-{split}-core");
            fs::write(scan_root.join(format!("{stem}.bf")), bf.to_source()).unwrap();
            let mut compact = Vec::new();
            bf.write_compressed_source(&mut compact).unwrap();
            fs::write(scan_root.join(format!("{stem}.bfrle")), &compact).unwrap();
            rows.push(serde_json::json!({"first":first,"lower_bits":split,
                "upper_bits":8-split,"plain_bytes":bf.source_len(),
                "compressed_bytes":compact.len(),"note":"runtime upper slide counter"}));
        }
    }
    fs::write(
        scan_root.join("sizes.json"),
        serde_json::to_string_pretty(&rows).unwrap(),
    )
    .unwrap();
}

fn emit_scan_upper_bit_cases(e: &mut AbiEmitter<'_>, first: isize, split: usize) {
    fn table(e: &mut AbiEmitter<'_>, first: isize, split: usize, value: usize) {
        let flag = first - 1;
        if value < 255 {
            let child = e.capture_infallible(|e| {
                e.adjust(255);
                table(e, first, split, value + 1);
            });
            e.emit_loop(child);
        }
        if value == 0 {
            return;
        }
        e.move_to(flag);
        let case = e.capture_infallible(|e| {
            e.adjust(255);
            for bit in 0..split {
                if value & (1 << bit) != 0 {
                    e.move_to(first + bit as isize);
                    e.adjust(1);
                }
            }
            e.move_to(flag);
        });
        e.emit_loop(case);
        if value.is_multiple_of(1 << split) {
            if split == 7 {
                e.move_to(first + 7);
                e.adjust(1);
            } else {
                let high = first + split as isize + 1;
                e.move_to(high);
                let site = e.current_profile_site();
                e.emit_loop(vec![AnnotatedBfInstruction::new(
                    site,
                    AnnotatedBfOperation::Move(1),
                )]);
                e.adjust(2);
                e.emit_loop(vec![
                    AnnotatedBfInstruction::new(site, AnnotatedBfOperation::Add(255)),
                    AnnotatedBfInstruction::new(site, AnnotatedBfOperation::Move(-1)),
                ]);
                e.position = high - 1;
            }
        }
        e.move_to(0);
    }
    let body = e.capture_infallible(|e| {
        e.move_to(first - 1);
        e.adjust(1);
        e.move_to(0);
        table(e, first, split, 0);
    });
    e.emit_loop(body);
    if split < 7 {
        for bit in split..8 {
            let source = first + bit as isize + 1;
            e.move_static_value(source, source - 1, 1);
        }
    }
}
