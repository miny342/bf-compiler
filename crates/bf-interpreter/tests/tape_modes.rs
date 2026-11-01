use std::{fs, process::Command};

#[test]
fn cli_defaults_to_growing_tape_and_supports_explicit_limits() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tmp")
        .join(format!("interpreter-tape-modes-{}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    let source = root.join("grow.bf");
    fs::write(&source, b"@BFCRLE1;>30007+.<30007.").unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_bf-interpreter"))
            .args(flags)
            .arg(&source)
            .output()
            .unwrap()
    };
    for flags in [vec![], vec!["--limited-tape", "--unlimited-tape"]] {
        let result = run(&flags);
        assert!(result.status.success(), "{:?}", result.stderr);
        assert_eq!(result.stdout, [1, 0]);
    }
    for flags in [
        vec!["--limited-tape"],
        vec!["--unlimited-tape", "--limited-tape"],
    ] {
        let result = run(&flags);
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("right of the tape"));
    }
    fs::remove_file(source).unwrap();
    fs::remove_dir(root).unwrap();
}
