use std::{fs, process::Command};

// r[verify server.identity]
#[test]
fn damaged_identity_is_reported_and_preserved() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let identity = state.with_added_extension("key");
    fs::write(&identity, b"damaged").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_clave"))
        .arg("serve")
        .arg(&state)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("identity key"));
    assert_eq!(fs::read(identity).unwrap(), b"damaged");
}
