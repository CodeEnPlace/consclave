use std::process::Command;

#[test]
fn relay_flag_overrides_environment_and_rejects_unsupported_schemes() {
    let run = |relay, environment: &str| {
        Command::new(env!("CARGO_BIN_EXE_clave-kernel-bin"))
            .env("CLAVE_RELAY_URL", environment)
            .args([
                "blob-get",
                "--relay-url",
                relay,
                "unused",
                "bad-hash",
                "unused",
            ])
            .output()
            .unwrap()
    };

    // Blob ID validation follows endpoint setup and precedes any network request.
    let valid = run("http://127.0.0.1:9", "file:///invalid-environment-relay");
    assert!(!valid.status.success());
    assert_eq!(
        String::from_utf8_lossy(&valid.stderr).trim(),
        "expected 16 hex digits"
    );

    let invalid = run("file:///invalid-flag", "http://127.0.0.1:9");
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    let diagnostic = String::from_utf8(invalid.stderr)
        .unwrap()
        .to_ascii_lowercase();
    assert!(
        diagnostic.contains("relay") && diagnostic.contains("http"),
        "{diagnostic}"
    );
}
