use super::*;

#[test]
fn default_left_stack_and_unlimited_tape_have_explicit_opt_outs() {
    let root = test_root().with_file_name(format!("default-stack-tape-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bfc"), "void main(){output(65);}").unwrap();
    fs::write(root.join("main.cir"), cir_fixture()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        let compile = |flags: &[&str]| {
            let mut args = vec!["--compressed-bf"];
            args.extend_from_slice(flags);
            args.extend_from_slice(&input);
            run_bfc(&root, &args)
        };
        let default = compile(&[]);
        assert!(default.status.success(), "{:?}", default.stderr);
        let explicit = compile(&[
            "--enable-left-stack",
            "--unlimited-tape",
            "--disable-uniform-frames",
        ]);
        assert!(explicit.status.success(), "{:?}", explicit.stderr);
        assert_eq!(explicit.stdout, default.stdout);
        let stats = bf_interpreter::run_with_stats(&default.stdout, b"").unwrap();
        // A program without global accesses need not touch the anchor itself.
        assert!(stats.stats.max_pointer > 250 * 1024);
        let limited = compile(&["--limited-tape"]);
        assert!(!limited.status.success());
        let limited = compile(&["--unlimited-tape", "--limited-tape", "--stack-kib=4"]);
        assert!(limited.status.success(), "{:?}", limited.stderr);
        let bounded = bf_interpreter::run_with_options(
            &limited.stdout,
            b"",
            bf_interpreter::RunOptions {
                unbounded_tape: false,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bounded.output, stats.output);
        let restored = compile(&["--limited-tape", "--unlimited-tape"]);
        assert!(restored.status.success(), "{:?}", restored.stderr);
        assert_eq!(restored.stdout, default.stdout);
        let right = compile(&["--disable-left-stack"]);
        assert!(right.status.success(), "{:?}", right.stderr);
        assert_ne!(right.stdout, default.stdout);
        assert_eq!(
            bf_interpreter::run(&right.stdout, b"").unwrap(),
            stats.output
        );
    }
    assert!(run_bfc(&root, &["--run-ir", "main.bfc"]).status.success());
    for flag in ["--limited-tape", "--unlimited-tape", "--enable-left-stack"] {
        let output = run_bfc(&root, &["--run-ir", flag, "main.bfc"]);
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("--run-ir cannot be combined"));
    }
}

#[test]
fn pool_bounds_flags_apply_to_source_and_public_cir_and_can_restore_checks() {
    let root = test_root().with_file_name(format!("pool-bounds-options-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("main.bfc"),
        "cell[5] a;void main(){cell i=input();a[i]=65;output(a[i]);}",
    )
    .unwrap();
    use SelfhostCirInstruction as I;
    let wire = SelfhostCirProgram::new(
        5,
        0,
        vec![SelfhostCirFunction {
            id: 0,
            entry: 1,
            frame_cells: 4,
            return_type: SelfhostCirReturnType::Void,
            parameters: vec![],
        }],
        vec![SelfhostCirContinuation {
            id: 1,
            function: 0,
            instructions: vec![
                I::Input { destination: 0 },
                I::Set {
                    destination: 1,
                    value: 65,
                },
                I::Set {
                    destination: 2,
                    value: 0,
                },
                I::Copy {
                    destination: 3,
                    source: 0,
                },
                I::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Store,
                    data: 1,
                    offset_low: 3,
                    offset_high: 2,
                    base: 0,
                    cells: 5,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                I::Copy {
                    destination: 3,
                    source: 0,
                },
                I::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Load,
                    data: 1,
                    offset_low: 3,
                    offset_high: 2,
                    base: 0,
                    cells: 5,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                I::Output { source: 1 },
            ],
            terminator: SelfhostCirTerminator::Halt,
        }],
    )
    .unwrap();
    fs::write(root.join("main.cir"), wire.encode().unwrap()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        let mut baseline = None;
        let mut unchecked = None;
        for (flags, checked) in [
            (vec![], true),
            (vec!["--enable-pool-bounds-checks"], true),
            (vec!["--disable-pool-bounds-checks"], false),
            (
                vec![
                    "--disable-pool-bounds-checks",
                    "--enable-pool-bounds-checks",
                ],
                true,
            ),
            (
                vec![
                    "--enable-pool-bounds-checks",
                    "--disable-pool-bounds-checks",
                ],
                false,
            ),
        ] {
            let mut args = vec![
                "--enable-uniform-frames",
                "--stack-kib=4",
                "--compressed-bf",
            ];
            args.extend_from_slice(&flags);
            args.extend_from_slice(&input);
            let result = run_bfc(&root, &args);
            assert!(result.status.success(), "{args:?}: {:?}", result.stderr);
            assert_eq!(bf_interpreter::run(&result.stdout, &[4]).unwrap(), b"A");
            if !checked {
                if let Some(unchecked) = &unchecked {
                    assert_eq!(&result.stdout, unchecked);
                } else {
                    unchecked = Some(result.stdout);
                }
            } else {
                assert_eq!(bf_interpreter::run(&result.stdout, &[5]).unwrap(), [0]);
                if let Some(baseline) = &baseline {
                    assert_eq!(&result.stdout, baseline);
                } else {
                    baseline = Some(result.stdout);
                }
            }
        }
        assert_ne!(unchecked, baseline);
    }
    for flag in [
        "--disable-pool-bounds-checks",
        "--enable-pool-bounds-checks",
    ] {
        let result = run_bfc(&root, &["--run-ir", flag, "main.bfc"]);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("--run-ir cannot be combined"));
    }
}

#[test]
fn uniform_frames_support_source_and_public_cir() {
    let root = test_root().with_file_name(format!("uniform-frame-options-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("main.bfc"),
        "cell f(cell x){return x+1;}void main(){output(f(64));}",
    )
    .unwrap();
    fs::write(root.join("main.cir"), cir_fixture()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        for anchor_bank in [false, true] {
            let mut args = vec![
                "--enable-uniform-frames",
                "--stack-kib=4",
                "--compressed-bf",
            ];
            if anchor_bank {
                args.push("--enable-anchor-bank");
            }
            args.extend(input.iter().copied());
            let result = run_bfc(&root, &args);
            assert!(result.status.success(), "{:?}", result.stderr);
            assert_eq!(bf_interpreter::run(&result.stdout, b"").unwrap(), b"A");
        }
    }
    let result = run_bfc(&root, &["--run-ir", "--enable-uniform-frames", "main.bfc"]);
    assert!(!result.status.success());
}

#[test]
fn left_stack_options_cover_source_and_public_cir() {
    let root = test_root().with_file_name(format!("left-stack-options-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("main.bfc"),
        "cell[4] g;void main(){cell i=input();g[i]=65;output(g[i]);output(i);}",
    )
    .unwrap();
    use SelfhostCirInstruction as I;
    let wire = SelfhostCirProgram::new(
        4,
        0,
        vec![SelfhostCirFunction {
            id: 0,
            entry: 1,
            frame_cells: 4,
            return_type: SelfhostCirReturnType::Void,
            parameters: vec![],
        }],
        vec![SelfhostCirContinuation {
            id: 1,
            function: 0,
            instructions: vec![
                I::Input { destination: 0 },
                I::Set {
                    destination: 1,
                    value: 65,
                },
                I::Set {
                    destination: 2,
                    value: 0,
                },
                I::Copy {
                    destination: 3,
                    source: 0,
                },
                I::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Store,
                    data: 1,
                    offset_low: 3,
                    offset_high: 2,
                    base: 0,
                    cells: 4,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                I::Set {
                    destination: 1,
                    value: 0,
                },
                I::Copy {
                    destination: 3,
                    source: 0,
                },
                I::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Load,
                    data: 1,
                    offset_low: 3,
                    offset_high: 2,
                    base: 0,
                    cells: 4,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                I::Output { source: 1 },
                I::Output { source: 0 },
            ],
            terminator: SelfhostCirTerminator::Halt,
        }],
    )
    .unwrap();
    fs::write(root.join("main.cir"), wire.encode().unwrap()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        for stack in [vec!["--stack-kib", "4"], vec!["--stack-kib=4"]] {
            for pool in ["--enable-global-pool", "--disable-global-pool"] {
                let mut args = vec!["--enable-left-stack", "--compressed-bf"];
                args.push(pool);
                args.extend_from_slice(&stack);
                args.extend_from_slice(&input);
                let result = run_bfc(&root, &args);
                assert!(result.status.success(), "{args:?}: {:?}", result.stderr);
                assert_eq!(
                    bf_interpreter::run(&result.stdout, &[2]).unwrap(),
                    [65, 2],
                    "{args:?}"
                );
            }
        }
    }
    for flags in [
        vec!["--enable-left-stack", "--disable-bit-pc"],
        vec!["--enable-left-stack", "--limited-tape"], // 256 KiB exceeds the bounded tape.
        vec!["--stack-kib=0"],
        vec!["--stack-kib", "16384"],
    ] {
        let mut args = flags;
        args.push("main.bfc");
        assert!(!run_bfc(&root, &args).status.success(), "{args:?}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn array_portal_defaults_cover_source_cir_aliases_and_legacy_opt_out() {
    let root = test_root().with_file_name(format!("array-portal-default-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bfc"),
        "struct S{cell a;cell b;cell c;} S[16] values; void main(){cell i=input();S s;s.a=input();s.b=0;s.c=255;values[i]=s;S got=values[i];output(got.a);output(got.b);output(got.c);}").unwrap();
    // --cir-input accepts the public selfhost wire format, independently of
    // the compiler's textual --cir-output inspection format.
    use SelfhostCirInstruction as I;
    let wire = SelfhostCirProgram::new(
        48,
        0,
        vec![SelfhostCirFunction {
            id: 0,
            entry: 1,
            frame_cells: 5,
            return_type: SelfhostCirReturnType::Void,
            parameters: vec![],
        }],
        vec![SelfhostCirContinuation {
            id: 1,
            function: 0,
            instructions: vec![
                I::Input { destination: 0 },
                I::Copy {
                    destination: 3,
                    source: 0,
                },
                I::Input { destination: 1 },
                I::Set {
                    destination: 2,
                    value: 0,
                },
                I::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Store,
                    data: 1,
                    offset_low: 0,
                    offset_high: 2,
                    base: 0,
                    cells: 48,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                I::Copy {
                    destination: 0,
                    source: 3,
                },
                I::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Load,
                    data: 1,
                    offset_low: 0,
                    offset_high: 2,
                    base: 0,
                    cells: 48,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                I::Output { source: 1 },
                I::Output { source: 2 },
                I::Set {
                    destination: 4,
                    value: 255,
                },
                I::Output { source: 4 },
            ],
            terminator: SelfhostCirTerminator::Halt,
        }],
    )
    .unwrap();
    fs::write(root.join("main.cir"), wire.encode().unwrap()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        let mut default = None;
        for (selection, new) in [
            (None, true),
            (Some("--enable-array-portal"), true),
            (Some("--experimental-array-portal"), true),
            (Some("--disable-array-portal"), false),
            (Some("--disable-bit-pc"), false),
        ] {
            let mut args = vec![
                "--disable-global-pool",
                "--compressed-bf",
                "--profile-map-output",
                "portal.json",
                "--profile-granularity",
                "abi",
            ];
            args.extend(selection);
            args.extend_from_slice(&input);
            let result = run_bfc(&root, &args);
            assert!(
                result.status.success(),
                "args={args:?}: {:?}",
                result.stderr
            );
            let map = bf_profiling::ProfileMap::from_json(
                &fs::read_to_string(root.join("portal.json")).unwrap(),
            )
            .unwrap();
            map.validate_for_source(&result.stdout).unwrap();
            assert_eq!(
                map.sites
                    .iter()
                    .any(|s| s.stable_key == "abi.portal.scalar.enter"),
                new,
                "args={args:?}"
            );
            assert_eq!(
                bf_interpreter::run(&result.stdout, &[15, 211]).unwrap(),
                [211, 0, 255]
            );
            if new {
                if let Some(expected) = &default {
                    assert_eq!(&result.stdout, expected);
                } else {
                    default = Some(result.stdout);
                }
            }
        }
    }
    assert!(run_bfc(&root, &["--run-ir", "main.bfc"]).status.success());
    assert!(
        !run_bfc(&root, &["--disable-array-portal", "--run-ir", "main.bfc"])
            .status
            .success()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn default_bit_pc_supports_source_public_cir_profiles_and_rle_only() {
    let root = test_root().with_file_name(format!("bit-pc-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("main.bfc"),
        "cell g; void main(){g='A';output(g);}",
    )
    .unwrap();
    fs::write(root.join("main.cir"), cir_fixture()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        for fixed in [false, true] {
            for compressed in [false, true] {
                let mut args = vec![
                    "--profile-map-output",
                    "bits.map.json",
                    "--profile-granularity",
                    "abi",
                ];
                if !fixed {
                    args.push("--disable-static-frames");
                }
                if compressed {
                    args.push("--compressed-bf");
                }
                args.extend_from_slice(&input);
                let result = run_bfc(&root, &args);
                assert!(result.status.success(), "{:?}", result.stderr);
                let map = bf_profiling::ProfileMap::from_json(
                    &fs::read_to_string(root.join("bits.map.json")).unwrap(),
                )
                .unwrap();
                map.validate_for_source(&result.stdout).unwrap();
                assert!(
                    map.sites
                        .iter()
                        .any(|site| site.stable_key == "abi.dispatch.bits")
                );
                assert_eq!(bf_interpreter::run(&result.stdout, b"").unwrap(), b"A");
                assert_eq!(
                    bf_interpreter::run_with_options(
                        &result.stdout,
                        b"",
                        bf_interpreter::RunOptions {
                            disable_clear: true,
                            disable_scan: true,
                            disable_transfer: true,
                            disable_countdown: true,
                            disable_remote_transfer: true,
                            disable_compare: true,
                            ..Default::default()
                        }
                    )
                    .unwrap()
                    .output,
                    b"A"
                );
                let mut explicit = args.clone();
                explicit.insert(0, "--enable-bit-pc");
                assert_eq!(result.stdout, run_bfc(&root, &explicit).stdout);
                explicit[0] = "--experimental-bit-pc";
                assert_eq!(result.stdout, run_bfc(&root, &explicit).stdout);
                let mut byte_args = args.clone();
                byte_args.insert(0, "--disable-bit-pc");
                let byte = run_bfc(&root, &byte_args);
                assert!(byte.status.success(), "{:?}", byte.stderr);
                assert_ne!(result.stdout, byte.stdout);
                assert_eq!(bf_interpreter::run(&byte.stdout, b"").unwrap(), b"A");
            }
        }
    }
    assert!(
        !run_bfc(
            &root,
            &[
                "--experimental-bit-pc",
                "--disable-static-frames",
                "--run-ir",
                "main.bfc",
            ]
        )
        .status
        .success()
    );
    assert!(run_bfc(&root, &["--run-ir", "main.bfc"]).status.success());
    assert!(
        !run_bfc(&root, &["--disable-bit-pc", "--run-ir", "main.bfc"])
            .status
            .success()
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn transport_flags_are_opt_in_for_dynamic_source_cir_and_all_output_formats() {
    use SelfhostCirInstruction as I;
    use bf_compiler::{
        SelfhostCirArrayOp, SelfhostCirBinaryOp, SelfhostCirGlobalOp, SelfhostCirStorage,
    };
    use bf_interpreter::{RunOptions, run_with_options};

    let root = test_root().with_file_name(format!("backend-flags-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("main.bfc"),
        "cell[256] values; cell global; void main(){cell i=input(); \
         global=input(); cell saved=global; global=input(); values[i]=saved; \
         output(values[i]); output(saved); output(global); cell rhs=global; output(saved < rhs);}",
    )
    .unwrap();
    let cir = SelfhostCirProgram::new(
        257,
        0,
        vec![SelfhostCirFunction {
            id: 0,
            entry: 1,
            frame_cells: 6,
            return_type: SelfhostCirReturnType::Void,
            parameters: vec![],
        }],
        vec![SelfhostCirContinuation {
            id: 1,
            function: 0,
            instructions: vec![
                I::Input { destination: 1 },
                I::Copy {
                    destination: 5,
                    source: 1,
                },
                I::Input { destination: 0 },
                I::Global {
                    op: SelfhostCirGlobalOp::Store,
                    data: 0,
                    address: 256,
                },
                I::Global {
                    op: SelfhostCirGlobalOp::Copy,
                    data: 3,
                    address: 256,
                },
                I::Input { destination: 4 },
                I::Global {
                    op: SelfhostCirGlobalOp::Store,
                    data: 4,
                    address: 256,
                },
                I::Set {
                    destination: 2,
                    value: 0,
                },
                // CIR array stores consume data and offset slots.
                I::Copy {
                    destination: 0,
                    source: 3,
                },
                I::Array {
                    op: SelfhostCirArrayOp::Store,
                    data: 0,
                    offset_low: 1,
                    offset_high: 2,
                    base: 0,
                    cells: 256,
                    storage: SelfhostCirStorage::Global,
                },
                I::Copy {
                    destination: 1,
                    source: 5,
                },
                I::Array {
                    op: SelfhostCirArrayOp::Load,
                    data: 0,
                    offset_low: 1,
                    offset_high: 2,
                    base: 0,
                    cells: 256,
                    storage: SelfhostCirStorage::Global,
                },
                I::Output { source: 0 },
                I::Output { source: 3 },
                // CIR global stores consume their data slot; read it back.
                I::Global {
                    op: SelfhostCirGlobalOp::Copy,
                    data: 4,
                    address: 256,
                },
                I::Output { source: 4 },
                I::Copy {
                    destination: 0,
                    source: 3,
                },
                I::Copy {
                    destination: 1,
                    source: 4,
                },
                I::Binary {
                    op: SelfhostCirBinaryOp::Less,
                    destination: 0,
                    source: 1,
                },
                I::Output { source: 0 },
            ],
            terminator: SelfhostCirTerminator::Halt,
        }],
    )
    .unwrap();
    fs::write(root.join("main.cir"), cir.encode().unwrap()).unwrap();
    // Public CIR has a flat aggregate frame. Exercise its portal path with
    // bit PCs as well as source scalars, including byte/page edge values.
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        for extras in [false, true] {
            let mut args = input.clone();
            args.extend([
                "--experimental-bit-pc",
                "--compressed-bf",
                "--profile-map-output",
                "bits-portal.json",
            ]);
            if extras {
                args.extend([
                    "--enable-nibble-transfer",
                    "--enable-inplace-compare",
                    "--enable-anchor-bank",
                ]);
            }
            let bf = run_bfc(&root, &args);
            assert!(bf.status.success(), "{:?}", bf.stderr);
            let map = bf_profiling::ProfileMap::from_json(
                &fs::read_to_string(root.join("bits-portal.json")).unwrap(),
            )
            .unwrap();
            map.validate_for_source(&bf.stdout).unwrap();
            for value in [0, 1, 15, 16, 127, 128, 254, 255] {
                let result = run_with_options(
                    &bf.stdout,
                    &[value, value, 255 - value],
                    RunOptions {
                        disable_clear: true,
                        disable_scan: true,
                        disable_transfer: true,
                        disable_countdown: true,
                        disable_remote_transfer: true,
                        disable_compare: true,
                        ..Default::default()
                    },
                )
                .unwrap();
                assert_eq!(
                    result.output,
                    [value, value, 255 - value, u8::from(value < 255 - value)],
                    "{args:?}"
                );
            }
        }
    }
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        for unbounded in [false, true] {
            let mut identities = Vec::new();
            for flags in 0..8 {
                let nibble = flags & 1 != 0;
                let mut arguments = input.clone();
                arguments.push("--disable-global-pool");
                // These flags specialize dynamic frame/global crossings.
                // Fixed contexts are covered separately below.
                arguments.push("--disable-static-frames");
                if unbounded {
                    arguments.push("--unlimited-tape");
                } else {
                    arguments.extend(["--limited-tape", "--stack-kib=4"]);
                }
                if nibble {
                    arguments.push("--enable-nibble-transfer");
                }
                if flags & 2 != 0 {
                    arguments.push("--enable-inplace-compare");
                }
                if flags & 4 != 0 {
                    arguments.push("--enable-anchor-bank");
                }
                let plain = run_bfc(&root, &arguments);
                assert!(plain.status.success(), "{:?}", plain.stderr);
                let identity = bf_profiling::bf_identity(&plain.stdout);
                identities.push(identity);
                for compressed in [false, true] {
                    let mut args = arguments.clone();
                    if compressed {
                        args.push("--compressed-bf");
                    }
                    let ordinary = run_bfc(&root, &args);
                    assert!(ordinary.status.success(), "{:?}", ordinary.stderr);
                    assert_eq!(bf_profiling::bf_identity(&ordinary.stdout), identity);
                    args.extend(["--profile-map-output", "map.json", "--embed-profile"]);
                    let profiled = run_bfc(&root, &args);
                    assert!(profiled.status.success(), "{:?}", profiled.stderr);
                    assert_eq!(bf_profiling::bf_identity(&profiled.stdout), identity);
                    let map_json = fs::read_to_string(root.join("map.json")).unwrap();
                    assert_eq!(
                        map_json.contains("abi.portal.scalar.index.decompose"),
                        nibble
                    );
                    let map = bf_profiling::ProfileMap::from_json(&map_json).unwrap();
                    map.validate_for_source(&profiled.stdout).unwrap();
                    assert_eq!(
                        bf_profiling::embedded_profile_map(&profiled.stdout).unwrap(),
                        Some(map)
                    );
                    for value in [0, 1, 15, 16, 127, 128, 254, 255] {
                        let mut logical_counts = None;
                        for disable_remote_transfer in [false, true] {
                            let run = run_with_options(
                                &profiled.stdout,
                                &[value, value, 255 - value],
                                RunOptions {
                                    unbounded_tape: unbounded,
                                    collect_stats: true,
                                    disable_remote_transfer,
                                    disable_compare: disable_remote_transfer,
                                    ..RunOptions::default()
                                },
                            )
                            .unwrap();
                            assert_eq!(
                                run.output,
                                [value, value, 255 - value, u8::from(value < 255 - value)],
                                "{args:?}, RT disabled={disable_remote_transfer}"
                            );
                            let counts = (
                                run.stats.executed_instructions,
                                run.stats.executed_rle_instructions,
                            );
                            if let Some(reference) = logical_counts {
                                assert_eq!(
                                    counts, reference,
                                    "native recognition must preserve logical counts: {args:?}"
                                );
                            }
                            logical_counts = Some(counts);
                        }
                    }
                }
            }
            for flags in 0..8 {
                for bit in [1, 2, 4] {
                    // Binary CIR keeps its flat frame as one aggregate;
                    // private scalar guards cannot split that storage.
                    if bit == 2 && input[0] == "--cir-input" {
                        assert_eq!(identities[flags], identities[flags ^ bit]);
                        continue;
                    }
                    assert_ne!(
                        identities[flags],
                        identities[flags ^ bit],
                        "each flag must change generated BF independently: {input:?}, flags={flags}, bit={bit}"
                    );
                }
            }
        }
    }
    for flag in [
        "--enable-nibble-transfer",
        "--enable-inplace-compare",
        "--enable-anchor-bank",
    ] {
        let invalid = run_bfc(&root, &["--run-ir", flag, "main.bfc"]);
        assert!(!invalid.status.success());
        assert!(
            String::from_utf8_lossy(&invalid.stderr).contains("Brainfuck code-generation options")
        );
    }
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        let mut arguments = input;
        arguments.extend([
            "--experimental-static-frames",
            "--enable-anchor-bank",
            "--enable-nibble-transfer",
            "--enable-inplace-compare",
            "--compressed-bf",
            "--profile-map-output",
            "combined.json",
        ]);
        let combined = run_bfc(&root, &arguments);
        assert!(combined.status.success(), "{:?}", combined.stderr);
        let map = bf_profiling::ProfileMap::from_json(
            &fs::read_to_string(root.join("combined.json")).unwrap(),
        )
        .unwrap();
        map.validate_for_source(&combined.stdout).unwrap();
        for value in [0, 1, 127, 255] {
            let run = run_with_options(
                &combined.stdout,
                &[value, value, 255 - value],
                RunOptions::default(),
            )
            .unwrap();
            assert_eq!(
                run.output,
                [value, value, 255 - value, u8::from(value < 255 - value)]
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn fixed_contexts_are_default_for_source_cir_and_preserve_ir_mode() {
    let root = test_root().with_file_name(format!("fixed-default-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bfc"),
        "cell[256] g; cell leaf(cell i) { g[i] = i; return g[i]; } void recurse(cell n) { cell keep = leaf(n); if (n) { recurse(n - 1); } output(keep); } void main() { recurse(input()); }"
    ).unwrap();
    use bf_compiler::{SelfhostCirGlobalOp, SelfhostCirInstruction as I};
    let cir = SelfhostCirProgram::new(
        1,
        0,
        vec![
            SelfhostCirFunction {
                id: 0,
                entry: 1,
                frame_cells: 1,
                return_type: SelfhostCirReturnType::Void,
                parameters: vec![],
            },
            SelfhostCirFunction {
                id: 1,
                entry: 2,
                frame_cells: 1,
                return_type: SelfhostCirReturnType::Void,
                parameters: vec![],
            },
        ],
        vec![
            SelfhostCirContinuation {
                id: 1,
                function: 0,
                instructions: vec![
                    I::Input { destination: 0 },
                    I::Global {
                        op: SelfhostCirGlobalOp::Store,
                        data: 0,
                        address: 0,
                    },
                ],
                terminator: SelfhostCirTerminator::Call {
                    callee: 1,
                    arguments: vec![],
                    return_to: 3,
                },
            },
            SelfhostCirContinuation {
                id: 2,
                function: 1,
                instructions: vec![
                    I::Global {
                        op: SelfhostCirGlobalOp::Copy,
                        data: 0,
                        address: 0,
                    },
                    I::Output { source: 0 },
                ],
                terminator: SelfhostCirTerminator::ReturnVoid,
            },
            SelfhostCirContinuation {
                id: 3,
                function: 0,
                instructions: vec![],
                terminator: SelfhostCirTerminator::Halt,
            },
        ],
    )
    .unwrap();
    fs::write(root.join("main.cir"), cir.encode().unwrap()).unwrap();
    for input in [
        vec!["--disable-function-inline", "main.bfc"],
        vec!["--cir-input", "main.cir"],
    ] {
        for compressed in [false, true] {
            let mut default_identity = None;
            for flag in [
                None,
                Some("--enable-static-frames"),
                Some("--experimental-static-frames"),
                Some("--disable-static-frames"),
            ] {
                let mut args = input.clone();
                if let Some(flag) = flag {
                    args.push(flag);
                }
                if compressed {
                    args.push("--compressed-bf");
                }
                args.extend(["--profile-map-output", "map.json", "--embed-profile"]);
                let bf = run_bfc(&root, &args);
                assert!(bf.status.success(), "{:?}", bf.stderr);
                let identity = bf_profiling::bf_identity(&bf.stdout);
                let map = bf_profiling::ProfileMap::from_json(
                    &fs::read_to_string(root.join("map.json")).unwrap(),
                )
                .unwrap();
                map.validate_for_source(&bf.stdout).unwrap();
                assert_eq!(
                    bf_profiling::embedded_profile_map(&bf.stdout).unwrap(),
                    Some(map.clone())
                );
                let initialization = map
                    .sites
                    .iter()
                    .find(|s| s.stable_key == "abi.initialization")
                    .unwrap();
                if flag == Some("--disable-static-frames") {
                    assert_ne!(Some(identity), default_identity);
                    assert!(!initialization.attributes.contains_key("static_functions"));
                } else {
                    assert!(
                        initialization.attributes["static_functions"]
                            .parse::<usize>()
                            .unwrap()
                            > 0
                    );
                    if let Some(reference) = default_identity {
                        assert_eq!(identity, reference);
                    }
                    default_identity = Some(identity);
                }
                for n in [0, 1, 3] {
                    let result = bf_interpreter::run_with_options(
                        &bf.stdout,
                        &[n],
                        bf_interpreter::RunOptions::default(),
                    )
                    .unwrap();
                    assert_eq!(
                        result.output,
                        if input[0] == "--cir-input" {
                            vec![n]
                        } else {
                            (0..=n).collect::<Vec<_>>()
                        },
                        "{args:?}"
                    );
                }
            }
        }
        let mut args = input.clone();
        args.push("--run-ir");
        let ir = run_bfc_with_stdin(&root, &args, &[3]);
        assert!(ir.status.success(), "{:?}", ir.stderr);
        assert_eq!(
            ir.stdout,
            if input[0] == "--cir-input" {
                vec![3]
            } else {
                vec![0, 1, 2, 3]
            }
        );
        for flag in [
            "--enable-static-frames",
            "--disable-static-frames",
            "--experimental-static-frames",
        ] {
            let mut args = args.clone();
            args.push(flag);
            let invalid = run_bfc(&root, &args);
            assert!(!invalid.status.success());
            assert!(
                String::from_utf8_lossy(&invalid.stderr)
                    .contains("Brainfuck code-generation options")
            );
        }
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn local_control_flow_options_bind_identity_and_preserve_execution() {
    let root = test_root().with_file_name(format!(
        "ir-metrics-local-control-flow-{}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("loop.bfc"),
        // Source loops are structured before either CFG option runs.
        "void main(){cell n=input();while(n != 0){n-=1;output(n+0);}output(n);}",
    )
    .unwrap();
    let baseline = run_bfc_with_stdin(
        &root,
        &["--run-ir", "--ir-metrics", "baseline.json", "loop.bfc"],
        &[3],
    );
    let candidate = run_bfc_with_stdin(
        &root,
        &[
            "--enable-local-control-flow",
            "--run-ir",
            "--ir-metrics",
            "candidate.json",
            "loop.bfc",
        ],
        &[3],
    );
    assert!(baseline.status.success(), "{:?}", baseline.stderr);
    assert!(candidate.status.success(), "{:?}", candidate.stderr);
    assert_eq!(baseline.stdout, [2, 1, 0, 0]);
    assert_eq!(candidate.stdout, baseline.stdout);
    let read = |name| serde_json::from_slice::<Value>(&fs::read(root.join(name)).unwrap()).unwrap();
    let before = read("baseline.json");
    let after = read("candidate.json");
    assert_ne!(before["artifact_identity"], after["artifact_identity"]);
    assert_eq!(after["optimization"]["local_structure"]["loops"], 0);
    assert_eq!(before["run"]["executed_continuations"], 1);
    assert_eq!(after["run"]["executed_continuations"], 1);
    assert_eq!(after["accounting"]["ok"], true);
    assert_eq!(
        after["artifact_identity_definition"]["version"],
        "bfc-ir-artifact-v7"
    );
    let options = &after["measurement_options"]["lowering_options"];
    assert_eq!(options["structure_local_control_flow"], true);
    let id = after["artifact_identity"].as_str().unwrap();
    let mut config = json!({"format": "bfc-ir-phase-config-v1",
        "artifact": {"kind": "source", "id": id, "identity_version": "bfc-ir-artifact-v7",
            "lowering_options": options},
        "chunk_cells": [16], "phases": [{"name": "main", "function_name": "main"}]});
    fs::write(root.join("phase.json"), config.to_string()).unwrap();
    let measured = run_bfc_with_stdin(
        &root,
        &[
            "--enable-local-control-flow",
            "--run-ir",
            "--ir-metrics",
            "phase-metrics.json",
            "--ir-phase-config",
            "phase.json",
            "--ir-artifact-id",
            id,
            "loop.bfc",
        ],
        &[3],
    );
    assert!(measured.status.success(), "{:?}", measured.stderr);
    assert_eq!(measured.stdout, baseline.stdout);
    assert_eq!(read("phase-metrics.json")["accounting"]["ok"], true);
    let stale_option = run_bfc(
        &root,
        &[
            "--run-ir",
            "--ir-metrics",
            "rejected.json",
            "--ir-phase-config",
            "phase.json",
            "--ir-artifact-id",
            id,
            "loop.bfc",
        ],
    );
    assert!(!stale_option.status.success());
    assert!(String::from_utf8_lossy(&stale_option.stderr).contains("actual artifact identity"));
    config["artifact"]["id"] = before["artifact_identity"].clone();
    fs::write(root.join("phase.json"), config.to_string()).unwrap();
    let forged_option = run_bfc(
        &root,
        &[
            "--run-ir",
            "--ir-metrics",
            "rejected.json",
            "--ir-phase-config",
            "phase.json",
            "--ir-artifact-id",
            before["artifact_identity"].as_str().unwrap(),
            "loop.bfc",
        ],
    );
    assert!(!forged_option.status.success());
    assert!(String::from_utf8_lossy(&forged_option.stderr).contains("lowering_options"));
    config["artifact"]["id"] = after["artifact_identity"].clone();
    config["artifact"]["identity_version"] = json!("bfc-ir-artifact-v4");
    fs::write(root.join("phase.json"), config.to_string()).unwrap();
    let stale_version = run_bfc(
        &root,
        &[
            "--enable-local-control-flow",
            "--run-ir",
            "--ir-metrics",
            "rejected.json",
            "--ir-phase-config",
            "phase.json",
            "--ir-artifact-id",
            id,
            "loop.bfc",
        ],
    );
    assert!(!stale_version.status.success());
    assert!(
        String::from_utf8_lossy(&stale_version.stderr).contains("identity_version"),
        "{}",
        String::from_utf8_lossy(&stale_version.stderr)
    );

    fs::write(root.join("input.cir"), cir_fixture()).unwrap();
    for variant in ["baseline", "candidate"] {
        let enabled = if variant == "candidate" {
            "--enable-local-control-flow"
        } else {
            "--disable-local-control-flow"
        };
        let run = run_bfc(
            &root,
            &[
                enabled,
                "--cir-input",
                "input.cir",
                "--run-ir",
                "--ir-metrics",
                &format!("cir-{variant}.json"),
            ],
        );
        assert!(run.status.success(), "{:?}", run.stderr);
        assert_eq!(run.stdout, b"A");
    }
    assert_ne!(
        read("cir-baseline.json")["artifact_identity"],
        read("cir-candidate.json")["artifact_identity"]
    );
    assert_eq!(
        read("cir-candidate.json")["measurement_options"]["lowering_options"]["structure_local_control_flow"],
        true
    );
}

#[test]
fn cir_inline_and_region_defaults_match_explicit_flags_and_preserve_execution() {
    let root = test_root().with_file_name(format!("cir-region-defaults-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bfc"), "void mark(cell n){if(n){output(120);return;}output(121);}void worker(cell n){while(n){output(65);mark(n);output(66);mark(n);output(67);n-=1;}}void main(){worker(2);}").unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_bfc"))
            .current_dir(&root)
            .args(flags)
            .arg("main.bfc")
            .output()
            .unwrap()
    };
    let default = run(&[]);
    assert!(default.status.success(), "{:?}", default.stderr);
    let enabled = run(&["--enable-function-inline", "--enable-region-emission"]);
    assert!(enabled.status.success(), "{:?}", enabled.stderr);
    assert_eq!(default.stdout, enabled.stdout);
    for inline in [
        "--disable-function-inline",
        "--enable-function-inline",
        "--enable-generic-function-inline",
    ] {
        let fused = run(&[inline]);
        let ordinary = run(&[inline, "--disable-region-emission"]);
        for output in [&fused, &ordinary] {
            assert!(output.status.success(), "{:?}", output.stderr);
            assert_eq!(
                bf_interpreter::run(&output.stdout, &[]).unwrap(),
                b"AxBxCAxBxC"
            );
        }
        if inline == "--disable-function-inline" {
            assert_ne!(fused.stdout, ordinary.stdout);
        }
    }
    let baseline = run(&[
        "--disable-function-inline",
        "--run-ir",
        "--ir-metrics",
        "before.json",
    ]);
    let inlined = run(&[
        "--enable-generic-function-inline",
        "--run-ir",
        "--ir-metrics",
        "after.json",
    ]);
    assert!(baseline.status.success());
    assert!(inlined.status.success());
    assert_eq!(baseline.stdout, inlined.stdout);
    let before: Value =
        serde_json::from_slice(&fs::read(root.join("before.json")).unwrap()).unwrap();
    let after: Value = serde_json::from_slice(&fs::read(root.join("after.json")).unwrap()).unwrap();
    assert_ne!(before["artifact_identity"], after["artifact_identity"]);
    assert_eq!(
        after["measurement_options"]["lowering_options"]["inline_functions"],
        true
    );
    assert!(before["run"]["calls"].as_u64().unwrap() > 0);
    assert_eq!(after["run"]["calls"], 0);
}

#[test]
fn forwarding_inline_is_default_and_generic_inline_is_explicit() {
    let root = test_root().with_file_name(format!("forwarding-default-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bfc"), "cell[4] values; cell read(cell n){return values[n];} cell wrap(cell n){return read(n);} void main(){values[2]=65;output(wrap(input()));}").unwrap();
    let run = |flags: &[&str], experiment: bool| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bfc"));
        command.current_dir(&root).args(flags).arg("main.bfc");
        command.env_remove("BFC_EVAL_CLOSED_INLINE");
        command.env_remove("BFC_EVAL_CLOSED_INLINE_WEIGHT");
        command.env_remove("BFC_EVAL_ENTRY_PREFIX");
        if experiment {
            command.env("BFC_EVAL_CLOSED_INLINE", "3");
            command.env("BFC_EVAL_CLOSED_INLINE_WEIGHT", "256");
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{:?}", result.stderr);
        result.stdout
    };
    let default = run(&[], false);
    assert_eq!(default, run(&["--disable-function-inline"], true));
    assert_eq!(
        default,
        run(
            &[
                "--enable-generic-function-inline",
                "--enable-function-inline"
            ],
            false
        )
    );
    let generic = run(&["--enable-generic-function-inline"], false);
    assert_ne!(default, generic);
    assert_eq!(
        generic,
        run(
            &[
                "--enable-function-inline",
                "--enable-generic-function-inline"
            ],
            false
        )
    );
    let disabled = run(&["--disable-function-inline"], false);
    assert_eq!(
        disabled,
        run(
            &[
                "--enable-generic-function-inline",
                "--disable-function-inline"
            ],
            false
        )
    );
    for program in [&default, &generic, &disabled] {
        for (input, expected) in [(0, 0), (2, 65), (3, 0)] {
            assert_eq!(bf_interpreter::run(program, &[input]).unwrap(), [expected]);
        }
    }
    for (flags, name, generic) in [
        (vec![], "forwarding.json", false),
        (
            vec!["--enable-generic-function-inline"],
            "generic.json",
            true,
        ),
    ] {
        let mut flags = flags;
        flags.extend(["--run-ir", "--ir-metrics", name]);
        run(&flags, false);
        let report: Value = serde_json::from_slice(&fs::read(root.join(name)).unwrap()).unwrap();
        assert_eq!(
            report["measurement_options"]["lowering_options"]["generic_function_inline"],
            generic
        );
    }
    let identity = |name| {
        serde_json::from_slice::<Value>(&fs::read(root.join(name)).unwrap()).unwrap()["artifact_identity"].clone()
    };
    assert_ne!(identity("forwarding.json"), identity("generic.json"));
}

#[test]
fn experimental_array_portal_supports_public_cir_and_profile_formats() {
    let root = test_root().with_file_name(format!("array-portal-cli-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("main.bfc"), "cell[17] arena; void main(){cell i=input();cell value=input();arena[i]=value;output(arena[i]);}").unwrap();
    let exported = run_bfc(&root, &["--cir-output", "native.cir.json", "main.bfc"]);
    assert!(exported.status.success(), "{:?}", exported.stderr);
    let public = fs::read(root.join("native.cir.json")).unwrap();
    let binary = SelfhostCirProgram::new(
        17,
        0,
        vec![SelfhostCirFunction {
            id: 0,
            entry: 1,
            frame_cells: 4,
            return_type: SelfhostCirReturnType::Void,
            parameters: vec![],
        }],
        vec![SelfhostCirContinuation {
            id: 1,
            function: 0,
            instructions: vec![
                SelfhostCirInstruction::Input { destination: 0 },
                SelfhostCirInstruction::Copy {
                    destination: 3,
                    source: 0,
                },
                SelfhostCirInstruction::Input { destination: 1 },
                SelfhostCirInstruction::Set {
                    destination: 2,
                    value: 0,
                },
                SelfhostCirInstruction::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Store,
                    data: 1,
                    offset_low: 0,
                    offset_high: 2,
                    base: 0,
                    cells: 17,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                // The public wire store consumes both offset cells.
                SelfhostCirInstruction::Copy {
                    destination: 0,
                    source: 3,
                },
                SelfhostCirInstruction::Array {
                    op: bf_compiler::SelfhostCirArrayOp::Load,
                    data: 1,
                    offset_low: 0,
                    offset_high: 2,
                    base: 0,
                    cells: 17,
                    storage: bf_compiler::SelfhostCirStorage::Global,
                },
                SelfhostCirInstruction::Output { source: 1 },
            ],
            terminator: SelfhostCirTerminator::Halt,
        }],
    )
    .unwrap();
    fs::write(root.join("main.cir"), binary.encode().unwrap()).unwrap();
    for input in [vec!["main.bfc"], vec!["--cir-input", "main.cir"]] {
        for compressed in [false, true] {
            for fixed in [false, true] {
                for nibbles in [false, true] {
                    let mut args = vec![
                        "--disable-global-pool",
                        "--experimental-array-portal",
                        "--profile-map-output",
                        "portal.map.json",
                        "--profile-granularity",
                        "source",
                    ];
                    if compressed {
                        args.push("--compressed-bf");
                    }
                    if !fixed {
                        args.push("--disable-static-frames");
                    }
                    if nibbles {
                        args.extend(["--enable-nibble-transfer", "--enable-anchor-bank"]);
                    }
                    args.extend_from_slice(&input);
                    let result = run_bfc(&root, &args);
                    assert!(result.status.success(), "{:?}", result.stderr);
                    let map = bf_profiling::ProfileMap::from_json(
                        &fs::read_to_string(root.join("portal.map.json")).unwrap(),
                    )
                    .unwrap();
                    map.validate_for_source(&result.stdout).unwrap();
                    assert!(
                        map.sites
                            .iter()
                            .any(|s| s.stable_key == "abi.portal.scalar.enter")
                    );
                    assert_eq!(
                        bf_interpreter::run(&result.stdout, &[16, 255]).unwrap(),
                        &[255],
                        "args={args:?}"
                    );
                }
            }
        }
    }
    let experimental_export = run_bfc(
        &root,
        &[
            "--experimental-array-portal",
            "--cir-output",
            "unchanged.cir",
            "main.bfc",
        ],
    );
    assert!(experimental_export.status.success());
    assert_eq!(fs::read(root.join("unchanged.cir")).unwrap(), public);
    assert!(
        !run_bfc(
            &root,
            &["--experimental-array-portal", "--run-ir", "main.bfc"]
        )
        .status
        .success()
    );
    assert!(
        !run_bfc(
            &root,
            &[
                "--experimental-array-portal",
                "--disable-bit-pc",
                "main.bfc"
            ]
        )
        .status
        .success()
    );
    fs::remove_dir_all(root).unwrap();
}
