use clave_kernel_lib::{
    bind_endpoint,
    wire::{self, Op},
};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    time::timeout,
};

// r[verify limits.evaluation-depth]
// r[verify kernel.evaluation-stack]
#[tokio::test(flavor = "current_thread")]
async fn serving_kernel_returns_nesting_faults_and_accepts_the_next_request() {
    let dir = tempfile::tempdir().unwrap();
    let mut server = Command::new(env!("CARGO_BIN_EXE_clave-kernel-bin"))
        .arg("serve")
        .arg(dir.path())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    timeout(Duration::from_secs(30), async {
        let mut lines = BufReader::new(server.stdout.take().unwrap()).lines();
        let peer = wire::address(&lines.next_line().await.unwrap().unwrap()).unwrap();
        let endpoint = bind_endpoint(None).await.unwrap();
        let conn = wire::connect(&endpoint, peer).await.unwrap();
        let nested = format!("{}1{}", "(begin ".repeat(128), ")".repeat(128));
        for op in [Op::Query, Op::Eval] {
            assert_eq!(
                wire::once(&conn, op, nested.as_bytes()).await.unwrap_err(),
                "evaluation nesting limit exceeded"
            );
            assert_eq!(wire::once(&conn, op, b"(+ 40 2)").await.unwrap(), b"42");
        }
        endpoint.close().await;
    })
    .await
    .unwrap();
    server.kill().await.unwrap();
}
