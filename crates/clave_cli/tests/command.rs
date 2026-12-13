use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn invoke(prelude: &Path, scripts: &[&Path]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_clave"));
    cmd.arg("--prelude").arg(prelude);
    for script in scripts {
        cmd.arg("--script").arg(script);
    }
    cmd.output().unwrap()
}

fn directory(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("clave-cli-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

// r[verify cli.files] r[verify cli.prelude] r[verify cli.script] r[verify cli.output]
#[test]
fn each_script_reads_the_last_committed_root() {
    let dir = directory("sequence");
    let files = ["prelude", "a", "b", "c"].map(|s| dir.join(s));
    for (path, source) in files
        .iter()
        .zip(["(let x 0)", "(let x 1)", "(let x 2)", "x"])
    {
        fs::write(path, source).unwrap();
    }
    let run = invoke(&files[0], &[&files[1], &files[2], &files[3]]);
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"2\n");
    fs::remove_dir_all(dir).unwrap();
}

// r[verify cli.abort] r[verify cli.script] r[verify cli.output]
#[test]
fn abort_reports_the_offending_file_and_skips_later_files() {
    let dir = directory("abort");
    let prelude = dir.join("prelude");
    let invalid = dir.join("invalid");
    let absent = dir.join("should-never-be-opened");
    fs::write(&prelude, "true").unwrap();
    for text in ["", "(let x 1) x", "(nand \"bad\" true)"] {
        fs::write(&invalid, text).unwrap();
        let run = invoke(&prelude, &[&invalid, &absent]);
        assert!(!run.status.success());
        assert!(run.stdout.is_empty());
        let stderr = String::from_utf8(run.stderr).unwrap();
        assert!(stderr.contains(invalid.to_str().unwrap()), "{stderr}");
        assert!(!stderr.contains(absent.to_str().unwrap()));
    }
    fs::remove_dir_all(dir).unwrap();
}

// r[verify function.tail] r[verify cli.output]
#[test]
fn shipped_example_runs_with_the_shipped_prelude() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let run = invoke(
        &root.join("prelude.clave"),
        &[&root.join("examples/countdown.clave")],
    );
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    assert_eq!(run.stdout, b"50005000\n");
}

// r[verify limits.evaluation-depth]
#[test]
fn non_tail_recursion_exits_with_a_language_fault() {
    let dir = directory("nesting");
    let prelude = dir.join("prelude");
    let script = dir.join("script");
    fs::write(&prelude, "(let loop (fn () (- 1 (loop))))").unwrap();
    fs::write(&script, "(loop)").unwrap();
    let run = invoke(&prelude, &[&script]);
    fs::remove_dir_all(dir).unwrap();

    let stderr = String::from_utf8_lossy(&run.stderr);
    assert_eq!(run.status.code(), Some(1), "{stderr}");
    assert!(run.stdout.is_empty());
    assert!(
        stderr.contains(r#"(error "evaluation nesting limit exceeded")"#),
        "{stderr}"
    );
}
