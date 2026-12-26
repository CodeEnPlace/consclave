//! Registry discovery through the running inferer's public interface.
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

// r[verify minds.discovery]
// r[verify minds.provider]
#[tokio::test(flavor = "current_thread")]
async fn only_registry_ids_start_minds_and_invalid_entries_do_not_block_discovery() {
    LocalSet::new()
        .run_until(async {
            let store = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            key(&state.path().join("unused.key")).unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path())
                .await
                .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let connection = wire::connect(&client, addr).await.unwrap();
            let mut inferer = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
                .arg("--peer")
                .arg(peer)
                .arg("--state")
                .arg(state.path())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(inferer.stdout.take().unwrap()).lines();
            assert_eq!(
                timeout(Duration::from_secs(12), lines.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("ready")
            );
            assert_eq!(
                wire::once(&connection, Op::Query, b"(keys minds)")
                    .await
                    .unwrap(),
                b"()"
            );
            wire::once(
                &connection,
                Op::Eval,
                br#"(begin (let minds (assoc (assoc minds "../escape" {}) "z4v1x0j7" {})) true)"#,
            )
            .await
            .unwrap();
            assert_eq!(
                timeout(Duration::from_secs(12), lines.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("z4v1x0j7 minds/z4v1x0j7/invocation")
            );
            assert_eq!(
                wire::once(&connection, Op::Query, br#"(get minds "../escape")"#)
                    .await
                    .unwrap(),
                b"{}"
            );
            inferer.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify minds.discovery]
// r[verify minds.scheduler]
// r[verify minds.tool]
#[tokio::test(flavor = "current_thread")]
async fn inserting_a_registry_entry_from_a_mind_starts_the_child_without_a_client_wakeup() {
    LocalSet::new()
        .run_until(async {
            let store = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path())
                .await
                .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, addr).await.unwrap();
            wire::once(
                &conn,
                Op::Eval,
                br#"(begin
            (let minds/default-model '(test tool none)
                 minds/AGENTS.md (fn (id) (if (= id "r5h6b3qm")
                    "(begin (let minds (assoc minds \"p7a6w2dk\" {})) true)"
                    "(+ 19 23)"))
                 minds {"r5h6b3qm" {}}) true)"#,
            )
            .await
            .unwrap();
            let mut inferer = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
                .arg("--peer")
                .arg(peer)
                .arg("--state")
                .arg(state.path())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(inferer.stdout.take().unwrap()).lines();
            timeout(Duration::from_secs(18), async {
                for expected in [
                    "ready",
                    "r5h6b3qm minds/r5h6b3qm/invocation",
                    "p7a6w2dk minds/p7a6w2dk/invocation",
                ] {
                    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(expected));
                }
                let mut answers = wire::request(
                    &conn,
                    Op::Watch,
                    br#"(get (get minds "p7a6w2dk") 'transcript)"#,
                )
                .await
                .unwrap();
                while let wire::Frame::Sample(data) = wire::frame(&mut answers).await.unwrap() {
                    if String::from_utf8(data)
                        .unwrap()
                        .contains(r#"role assistant text "42""#)
                    {
                        return;
                    }
                }
                panic!("child transcript subscription closed");
            })
            .await
            .expect("child failed to start and answer on its own");
            inferer.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify minds.discovery]
// r[verify minds.provider]
#[tokio::test(flavor = "current_thread")]
async fn an_existing_public_key_registry_entry_resumes_from_its_previously_named_file() {
    LocalSet::new().run_until(async {
        let store = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let old_key = state.path().join("original-custom.key");
        let actor = clave_kernel_lib::bind_endpoint_with_relay(Some(&old_key),None).await.unwrap();
        let id = actor.id();
        let conn = wire::connect(&actor, addr.clone()).await.unwrap();
        let form = format!(r#"(begin (let minds '{{"{id}" {{model (test echo none) transcript ()}}}}) (lock minds "{id}") true)"#);
        wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap();
        actor.close().await;
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, addr).await.unwrap();
        let mut inferer = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
            .arg("--peer").arg(peer).arg("--state").arg(state.path())
            .stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(inferer.stdout.take().unwrap()).lines();
        timeout(Duration::from_secs(15),async {
            assert_eq!(lines.next_line().await.unwrap().as_deref(),Some("ready"));
            assert_eq!(lines.next_line().await.unwrap().unwrap(),format!("{id} minds/{id}/invocation"));
        }).await.unwrap();
        let form = format!(r#"(list (get (get minds "{id}") 'endpoint) (get (get minds "{id}") 'transcript) (clave/locked-by minds "{id}"))"#);
        assert_eq!(wire::once(&conn, Op::Query, form.as_bytes()).await.unwrap(), format!(r#"("{id}" () "{id}")"#).as_bytes());
        inferer.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    }).await;
}
