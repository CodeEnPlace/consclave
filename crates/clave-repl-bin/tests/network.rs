use clave_kernel_lib::Kernel;
use iroh::{Endpoint, endpoint::presets};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    task::LocalSet,
    time::timeout,
};

// r[verify cli.form]
// r[verify repl.mode]
// r[verify cli.output]
// r[verify server.relay]
#[tokio::test(flavor = "current_thread")]
async fn cli_shares_state_streams_updates_and_rejects_query_writes() {
    LocalSet::new()
        .run_until(async {
            let directory = tempfile::tempdir().unwrap();
            let identity = directory.path().join("alice.key");
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, directory.path()).await.unwrap();
            let addr = kernel.addr();
            let peer = format!(
                "{}@{}",
                addr.id,
                addr.ip_addrs().next().expect("direct address")
            );

            let client = |mode: &str, form: &str| {
                let mut command = Command::new(env!("CARGO_BIN_EXE_clave-repl"));
                command
                    .env("CLAVE_PEER", &peer)
                    .env("CLAVE_IDENTITY", &identity)
                    .args([mode, form])
                    .kill_on_drop(true);
                command
            };

            let invalid_relay = client("query", "42")
                .env("CLAVE_RELAY_URL", "file:///relay")
                .output()
                .await
                .unwrap();
            assert!(!invalid_relay.status.success());
            assert!(
                String::from_utf8(invalid_relay.stderr)
                    .unwrap()
                    .contains("CLAVE_RELAY_URL")
            );

            let explicit_relay = client("query", "42")
                .env("CLAVE_RELAY_URL", "file:///invalid-environment-relay")
                .args(["--relay-url", "http://127.0.0.1:9"])
                .output()
                .await
                .unwrap();
            assert!(
                explicit_relay.status.success(),
                "{}",
                String::from_utf8_lossy(&explicit_relay.stderr)
            );
            assert_eq!(explicit_relay.stdout, b"42\n");

            // The identity file is the client's persistent key: a second run reuses it rather than rewriting one.
            let persisted = std::fs::read(&identity).unwrap();
            assert!(!persisted.is_empty());
            let reused = client("query", "42").output().await.unwrap();
            assert!(
                reused.status.success(),
                "{}",
                String::from_utf8_lossy(&reused.stderr)
            );
            assert_eq!(std::fs::read(&identity).unwrap(), persisted);

            let initial = client("mutation", "(begin (let counter 1) (lock counter) counter)")
                .output()
                .await
                .unwrap();
            assert!(
                initial.status.success(),
                "{}",
                String::from_utf8_lossy(&initial.stderr)
            );
            assert_eq!(initial.stdout, b"1\n");

            let mut watch = client("subscription", "counter")
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut samples = BufReader::new(watch.stdout.take().unwrap()).lines();
            assert_eq!(
                timeout(Duration::from_secs(15), samples.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("1")
            );

            let failed = client("query", "(begin (let counter 99) counter)")
                .output()
                .await
                .unwrap();
            assert!(!failed.status.success());
            assert!(failed.stdout.is_empty());
            assert!(!failed.stderr.is_empty());
            let fault = timeout(
                Duration::from_secs(15),
                client("subscription", "missing").output(),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(fault.status.code(), Some(1));
            assert!(fault.stdout.is_empty());
            assert_eq!(fault.stderr, b"unbound symbol missing\n");

            let literal = client("query", r#"'(error "data")"#)
                .output()
                .await
                .unwrap();
            assert!(
                literal.status.success(),
                "{}",
                String::from_utf8_lossy(&literal.stderr)
            );
            assert_eq!(literal.stdout, b"(error \"data\")\n");
            assert!(literal.stderr.is_empty());

            let query = client("query", "counter").output().await.unwrap();
            assert!(
                query.status.success(),
                "{}",
                String::from_utf8_lossy(&query.stderr)
            );
            assert_eq!(query.stdout, b"1\n");

            let update = client("mutation", "(begin (let counter 2) counter)")
                .output()
                .await
                .unwrap();
            assert!(
                update.status.success(),
                "{}",
                String::from_utf8_lossy(&update.stderr)
            );
            assert_eq!(update.stdout, b"2\n");
            assert_eq!(
                timeout(Duration::from_secs(15), samples.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("2")
            );
            watch.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}
