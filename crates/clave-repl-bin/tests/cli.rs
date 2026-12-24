use std::process::Command;

#[test]
fn help_lists_the_three_modes_and_peer_setting() {
    let out = Command::new(env!("CARGO_BIN_EXE_clave-repl"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for option in [
        "query",
        "mutation",
        "subscription",
        "CLAVE_PEER",
        "CLAVE_IDENTITY",
    ] {
        assert!(text.contains(option), "{text}");
    }
}

#[test]
fn missing_peer_exits_with_an_error_on_stderr() {
    let out = Command::new(env!("CARGO_BIN_EXE_clave-repl"))
        .env_remove("CLAVE_PEER")
        .args(["query", "42"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8(out.stderr).unwrap().contains("--peer"));
}
