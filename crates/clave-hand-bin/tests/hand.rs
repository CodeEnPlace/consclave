use clave_kernel_lib::{
    Kernel, key,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    task::LocalSet,
    time::timeout,
};

#[tokio::test(flavor = "current_thread")]
async fn hand_registers_one_callable_and_serves_metadata() {
    LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let directory = tempfile::tempdir().unwrap();
            let identity = directory.path().join("hand.key");
            let kernel = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                state.path(),
                None,
            )
            .await
            .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, addr).await.unwrap();
            let mut hand = Command::new(env!("CARGO_BIN_EXE_clave-hand"))
                .env("CLAVE_PEER", peer)
                .env("CLAVE_IDENTITY", &identity)
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(hand.stdout.take().unwrap()).lines();
            let name = timeout(Duration::from_secs(15), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let suffix = name.strip_prefix("hand/").unwrap();
            assert_eq!(suffix.len(), 8);
            assert!(suffix.bytes().all(|b| b.is_ascii_alphanumeric()));
            assert_eq!(
                wire::once(
                    &conn,
                    Op::Query,
                    format!("(clave/is-external {name})").as_bytes()
                )
                .await
                .unwrap(),
                b"true"
            );
            assert_eq!(
                wire::once(&conn, Op::Eval, format!("({name} 'version)").as_bytes())
                    .await
                    .unwrap(),
                b"1"
            );
            let expected = format!("\"{}\"", key(&identity).unwrap().public());
            assert_eq!(
                wire::once(&conn, Op::Eval, format!("({name} 'public-key)").as_bytes())
                    .await
                    .unwrap(),
                expected.as_bytes()
            );
            assert!(
                wire::once(&conn, Op::Eval, format!("({name} 'unknown)").as_bytes())
                    .await
                    .is_err()
            );
            hand.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}
