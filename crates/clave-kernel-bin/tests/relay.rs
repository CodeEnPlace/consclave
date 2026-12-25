use std::process::Command;

// r[verify server.relay]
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

// r[verify server.relay]
#[test]
fn the_environment_supplies_the_home_relay_when_no_flag_does() {
    let run = |environment: Option<&str>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_clave-kernel-bin"));
        match environment {
            Some(value) => command.env("CLAVE_RELAY_URL", value),
            None => command.env_remove("CLAVE_RELAY_URL"),
        };
        command
            .args(["blob-get", "unused", "bad-hash", "unused"])
            .output()
            .unwrap()
    };

    for rejected in ["file:///invalid-environment-relay", "ws://relay.invalid"] {
        let output = run(Some(rejected));
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            "CLAVE_RELAY_URL must be an HTTP or HTTPS URL with a host",
            "{rejected}"
        );
    }

    // Both an accepted environment relay and the iroh defaults reach blob ID validation.
    for accepted in [Some("https://relay.invalid"), None] {
        let output = run(accepted);
        assert!(!output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stderr).trim(),
            "expected 16 hex digits",
            "{accepted:?}"
        );
    }
}
