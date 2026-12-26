use std::process::Command;

// r[verify tui.transport]
#[test]
fn help_exposes_peer_and_caller_identity() {
    let output = Command::new(env!("CARGO_BIN_EXE_clave"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.contains("Usage: clave "), "{help}");
    for flag in ["--peer", "--identity", "--relay-url"] {
        assert!(help.contains(flag), "{help}");
    }
}

// r[verify tui.transport]
#[test]
fn a_malformed_peer_exits_before_taking_the_terminal() {
    let output = Command::new(env!("CARGO_BIN_EXE_clave"))
        .args(["--peer", "invalid"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}
