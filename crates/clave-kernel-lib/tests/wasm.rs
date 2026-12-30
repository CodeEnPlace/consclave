use clave_kernel_lib::{
    Kernel, upload,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::{path::Path, process::Command};
use tokio::task::LocalSet;

// r[verify wasm.call]
#[tokio::test(flavor = "current_thread")]
async fn rust_guest_calls_cross_the_blob_and_lisp_wire() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let target = manifest.join("../../target/wasm-guest-test");
    let status = Command::new(env!("CARGO"))
        .current_dir(manifest)
        .args([
            "build",
            "--release",
            "--locked",
            "-p",
            "clave-wasm",
            "--example",
            "guest",
        ])
        .args(["--target", "wasm32-unknown-unknown", "--target-dir"])
        .arg(&target)
        .status()
        .unwrap();
    assert!(status.success(), "guest compilation failed: {status}");
    let guest = target.join("wasm32-unknown-unknown/release/examples/guest.wasm");

    LocalSet::new().run_until(async {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, kernel.addr()).await.unwrap();
        let binary = client.connect(kernel.addr(), wire::BLOB_ALPN).await.unwrap();
        let module = upload(&binary, &guest).await.unwrap();
        let definitions = format!(
            r#"(do (let module #blob:{:016x})
                   (let grep (fn (needle text) (wasm/call module "grep" (list text needle))))
                   (let ferns (grep "fern"))
                   true)"#,
            u64::from_be_bytes(module)
        );
        assert_eq!(wire::once(&conn, Op::Eval, definitions.as_bytes()).await.unwrap(), b"true");
        for (call, result) in [
            (r#"(clave/is-pure (wasm/call module "calls" ()))"#, "true"),
            (r#"(ferns "ash\nfern α\r\nfern α\n")"#, r#"("fern α" "fern α")"#),
            (r#"(wasm/call module "collatz" (list (+ 25 2)))"#, "111"),
            (r#"(wasm/call module "args" (list '(+ 1 2)))"#, "(+ 1 2)"),
            (r#"(= (wasm/call module "args" (list (set {} '(a b) module))) (set {} '(a b) module))"#, "true"),
            (r#"(wasm/call module "calls" ())"#, "1"),
            (r#"(wasm/call module "calls" ())"#, "1"),
        ] {
            let reply = wire::once(&conn, Op::Query, call.as_bytes()).await.unwrap();
            assert_eq!(reply, result.as_bytes(), "{call}");
        }
        for (export, args, detail) in [
            ("missing", "()", "missing"),
            ("grep", "(list 5 7)", "string"),
            ("grep", "(list \"fern\")", "2"),
            ("collatz", "(list -2)", "u64"),
            ("collatz", "(list 1.5)", "u64"),
            ("collatz", "(list 0)", "positive"),
            ("spin", "()", "fuel"),
        ] {
            let source = format!(r#"(wasm/call module "{export}" {args})"#);
            let fault = wire::once(&conn, Op::Query, source.as_bytes()).await.unwrap_err();
            assert!(fault.contains(export) && fault.to_lowercase().contains(detail), "{source}: {fault}");
        }
        wire::once(&conn, Op::Eval, b"(do (let guarded {a 1}) (lock guarded a))").await.unwrap();
        for args in ["(list guarded)", "(list +)", "7"] {
            let source = format!(r#"(wasm/call module "args" {args})"#);
            assert!(wire::once(&conn, Op::Query, source.as_bytes()).await.is_err(), "{source}");
        }
        let malformed = wire::once(&binary, Op::BlobPut, b"plain bytes").await.unwrap();
        let handle = u64::from_be_bytes(malformed.try_into().unwrap());
        let call = format!(r#"(wasm/call #blob:{handle:016x} "args" ())"#);
        assert!(wire::once(&conn, Op::Query, call.as_bytes()).await.is_err());
        kernel.shutdown().await.unwrap();
        let resumed = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let conn = wire::connect(&client, resumed.addr()).await.unwrap();
        assert_eq!(wire::once(&conn, Op::Query, br#"(ferns "fern")"#).await.unwrap(), br#"("fern")"#);
        resumed.shutdown().await.unwrap();
    }).await;
}
