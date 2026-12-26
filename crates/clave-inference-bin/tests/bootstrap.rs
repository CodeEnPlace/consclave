//! The mind bootstrap exercised against a real kernel and the real binary: no stubs, no helper wrappers.
//!
//! Assertions never assume a quiet transcript. Once the driver's scheduler is hooked up it may append after the
//! startup entry at any moment, so these tests locate the startup entry and check it rather than pinning the
//! transcript's length or its exact text.
use clave_kernel_lib::{
    Kernel, bind_endpoint_with_relay, key,
    wire::{self, Op},
};
use clave_lang::{Value, read};
use iroh::{Endpoint, endpoint::Connection, endpoint::presets};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::{Child, Command},
    task::LocalSet,
    time::timeout,
};

/// Read one value back from the kernel as the test's own client.
// r[verify minds.provider]
async fn query(conn: &Connection, form: &str) -> String {
    String::from_utf8(wire::once(conn, Op::Query, form.as_bytes()).await.unwrap()).unwrap()
}

/// Evaluate one mutating form as the test's own client.
// r[verify minds.provider]
async fn eval(conn: &Connection, form: &str) -> Result<String, String> {
    wire::once(conn, Op::Eval, form.as_bytes())
        .await
        .map(|bytes| String::from_utf8(bytes).unwrap())
}

/// Spawn the binary on the given identity files without waiting for readiness.
// r[verify minds.provider]
fn spawn(peer: &str, state: &Path, identities: &[&str]) -> Child {
    let mut command = Command::new(env!("CARGO_BIN_EXE_clave-inference"));
    command
        .env("CLAVE_PEER", peer)
        .env("CLAVE_RELAY_URL", "file:///invalid-environment-relay")
        .args(["--relay-url", "http://127.0.0.1:9"])
        .arg("--state")
        .arg(state);
    for identity in identities {
        command.args(["--identity", identity]);
    }
    command
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap()
}

/// Read one readiness line per identity from a spawned process.
// r[verify minds.provider]
async fn readiness(process: &mut Child, minds: usize) -> Vec<String> {
    let mut lines = BufReader::new(process.stdout.take().unwrap()).lines();
    let mut seen = Vec::new();
    for _ in 0..minds {
        seen.push(
            timeout(Duration::from_secs(20), lines.next_line())
                .await
                .expect("readiness line timed out")
                .unwrap()
                .expect("process exited before reporting readiness"),
        );
    }
    seen
}

/// Start the binary and read its readiness lines.
// r[verify minds.provider]
async fn start(peer: &str, state: &Path, identities: &[&str]) -> (Child, Vec<String>) {
    let mut process = spawn(peer, state, identities);
    let lines = readiness(&mut process, identities.len().max(1)).await;
    (process, lines)
}

/// The hex mind ID an identity file produces.
// r[verify minds.provider]
fn id(state: &Path, slot: &str) -> String {
    key(&state.join(slot)).unwrap().public().to_string()
}

/// The transcript's single startup entry, as (id, data), with everything the scheduler may have appended ignored.
// r[verify minds.startup]
async fn startup_entry(conn: &Connection, mind: &str) -> (String, clave_lang::Object) {
    let transcript = query(conn, &format!("(get (get minds \"{mind}\") 'transcript)")).await;
    let Value::List(entries) = read(&transcript).unwrap() else {
        panic!("transcript is not a list: {transcript}");
    };
    let mut found = Vec::new();
    for value in &entries {
        let Value::List(entry) = value else {
            panic!("entry is not a list: {transcript}");
        };
        assert_eq!(entry.len(), 4, "malformed entry in {transcript}");
        let Some(Value::String(entry_id)) = entry.get(0) else {
            panic!("entry id is not a string: {transcript}");
        };
        assert_eq!(entry_id.len(), 8, "{transcript}");
        assert!(
            entry_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "{transcript}"
        );
        // The driver reads this slot as epoch milliseconds; a formatted string there makes a mind never run.
        let Some(Value::Number(at)) = entry.get(1) else {
            panic!("entry time is not a number: {transcript}");
        };
        assert!(at.into_inner() > 1.7e12, "{at} is not epoch milliseconds");
        if entry.get(2) == Some(&Value::sym("startup")) {
            let Some(Value::Map(data)) = entry.get(3) else {
                panic!("entry data is not a map: {transcript}");
            };
            found.push((entry_id.clone(), data.clone()));
        }
    }
    assert_eq!(found.len(), 1, "expected one startup entry in {transcript}");
    found.pop().unwrap()
}

/// One string field of an entry's data map.
// r[verify minds.startup]
fn field(data: &clave_lang::Object, name: &str) -> String {
    match data.entries.get(&Value::sym(name)) {
        Some(Value::String(text)) => text.clone(),
        other => panic!("{name} is not a string: {other:?}"),
    }
}

// r[verify minds.provider]
// r[verify minds.startup]
// r[verify minds.model-change]
// r[verify minds.history-authority]
#[tokio::test(flavor = "current_thread")]
async fn two_minds_share_one_process_and_each_owns_its_record() {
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

            let (mut process, lines) =
                start(&peer, state.path(), &["first.key", "second.key"]).await;
            let first = id(state.path(), "first.key");
            let second = id(state.path(), "second.key");
            assert_ne!(first, second);
            // r[verify minds.provider] the readiness line is the mind ID and its invocation binding.
            assert_eq!(lines[0], format!("{first} minds/{first}/invocation"));
            assert_eq!(lines[1], format!("{second} minds/{second}/invocation"));

            for mind in [&first, &second] {
                // r[verify minds.history-authority] each record in the shared map is locked to its own mind.
                assert_eq!(
                    query(&conn, &format!("(clave/locked-by minds \"{mind}\")")).await,
                    format!("\"{mind}\"")
                );
                // r[verify minds.model-change] the inherited ceiling and the editable requested model.
                assert_eq!(
                    query(&conn, &format!("(get minds/ceilings \"{mind}\")")).await,
                    "(test echo none)"
                );
                assert_eq!(
                    query(&conn, &format!("(get (get minds \"{mind}\") 'model)")).await,
                    "(test echo none)"
                );
            }
            assert_eq!(
                query(&conn, "minds/default-model").await,
                "(test echo none)"
            );

            // r[verify minds.startup] both prompts captured as non-empty strings.
            let (entry_id, data) = startup_entry(&conn, &first).await;
            assert!(!field(&data, "system").is_empty());
            assert!(!field(&data, "context").is_empty());

            // r[verify minds.startup] a restart on the same identities re-attaches and re-prompts nobody: the
            // same single startup entry, same ID, same captured text.
            let duplicate = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
                .args(["--peer", &peer, "--identity", "first.key", "--state"])
                .arg(state.path())
                .kill_on_drop(true)
                .output();
            let duplicate = timeout(Duration::from_secs(5), duplicate)
                .await
                .unwrap()
                .unwrap();
            assert!(!duplicate.status.success());
            assert!(String::from_utf8_lossy(&duplicate.stderr).contains("identity file"));
            process.kill().await.unwrap();
            let (mut again, second_run) =
                start(&peer, state.path(), &["first.key", "second.key"]).await;
            assert_eq!(second_run, lines);
            let (restarted_id, restarted) = startup_entry(&conn, &first).await;
            assert_eq!(restarted_id, entry_id);
            assert_eq!(field(&restarted, "system"), field(&data, "system"));
            assert_eq!(field(&restarted, "context"), field(&data, "context"));
            // r[verify minds.model-change] the default and both ceilings survive the restart.
            assert_eq!(
                query(&conn, "minds/default-model").await,
                "(test echo none)"
            );
            for mind in [&first, &second] {
                assert_eq!(
                    query(&conn, &format!("(get minds/ceilings \"{mind}\")")).await,
                    "(test echo none)"
                );
            }

            again.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify minds.model-change]
#[tokio::test(flavor = "current_thread")]
async fn a_mind_cannot_change_its_ceiling_and_an_admin_can() {
    LocalSet::new()
        .run_until(async {
            let store = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path())
                .await
                .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());

            let (mut process, _) = start(&peer, state.path(), &["mind.key"]).await;
            let mind = id(state.path(), "mind.key");
            let raise = format!(
                "(begin (let minds/ceilings (assoc minds/ceilings \"{mind}\" (quote (test echo low)))) 'ok)"
            );

            // The ceiling entry was written and locked by a throwaway key, so the mind itself is refused.
            let as_mind = bind_endpoint_with_relay(
                Some(&state.path().join("mind.key")),
                Some("http://127.0.0.1:9"),
            )
            .await
            .unwrap();
            let mind_conn = wire::connect(&as_mind, kernel.addr()).await.unwrap();
            let refusal = eval(&mind_conn, &raise)
                .await
                .expect_err("a mind must not change its own ceiling");
            assert!(refusal.contains("key locked by"), "{refusal}");
            as_mind.close().await;

            // A kernel admin is allowed. r[locks.admin] lets any authenticated writer create the registry.
            let admin = Endpoint::bind(presets::N0).await.unwrap();
            let admin_conn = wire::connect(&admin, kernel.addr()).await.unwrap();
            eval(
                &admin_conn,
                &format!(
                    "(begin (let clave/admin-keys (quote (\"{}\"))) (lock clave/admin-keys) 'ok)",
                    admin.id()
                ),
            )
            .await
            .unwrap();
            eval(&admin_conn, &raise).await.unwrap();
            assert_eq!(
                query(&admin_conn, &format!("(get minds/ceilings \"{mind}\")")).await,
                "(test echo low)"
            );

            process.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify minds.model-change]
// r[verify minds.startup]
#[tokio::test(flavor = "current_thread")]
async fn preconfigured_defaults_and_prompts_are_kept_and_protected() {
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

            // A deployment configures its own default and its own prompt functions, all unlocked.
            eval(
                &conn,
                "(begin (let minds/default-model (quote (test echo low))) 'ok)",
            )
            .await
            .unwrap();
            eval(
                &conn,
                "(begin (let minds/SYSTEM.md (fn (mind) (print (list (quote system) mind)))) 'ok)",
            )
            .await
            .unwrap();
            eval(
                &conn,
                "(begin (let minds/AGENTS.md (fn (mind) (print (list (quote context) mind)))) 'ok)",
            )
            .await
            .unwrap();
            assert_eq!(
                query(&conn, "(clave/locked-by minds/default-model)").await,
                "false"
            );

            let (mut process, _) = start(&peer, state.path(), &["mind.key"]).await;
            let mind = id(state.path(), "mind.key");

            // The configured value stands, and the bootstrap has protected it rather than leaving it editable.
            assert_eq!(query(&conn, "minds/default-model").await, "(test echo low)");
            let holder = query(&conn, "(clave/locked-by minds/default-model)").await;
            assert_ne!(
                holder, "false",
                "a preconfigured default must not stay unlocked"
            );
            assert_ne!(
                holder,
                format!("\"{mind}\""),
                "the mind must not own the default"
            );
            assert_ne!(
                holder,
                format!("\"{}\"", client.id()),
                "nor the configuring client"
            );
            assert_eq!(
                eval(
                    &conn,
                    "(begin (let minds/default-model (quote (test echo none))) 'ok)"
                )
                .await
                .expect_err("the protected default must refuse an ordinary writer"),
                format!("key locked by {}", holder.trim_matches('"'))
            );

            // r[verify minds.model-change] the new mind inherits the configured default, not the catalog's.
            assert_eq!(
                query(&conn, &format!("(get minds/ceilings \"{mind}\")")).await,
                "(test echo low)"
            );

            // r[verify minds.startup] the prompt functions were called with this mind's ID and stay unlocked.
            let (_, data) = startup_entry(&conn, &mind).await;
            assert_eq!(field(&data, "system"), format!("(system \"{mind}\")"));
            assert_eq!(field(&data, "context"), format!("(context \"{mind}\")"));
            assert_eq!(
                query(&conn, "(clave/locked-by minds/SYSTEM.md)").await,
                "false"
            );
            assert_eq!(
                query(&conn, "(clave/locked-by minds/AGENTS.md)").await,
                "false"
            );

            process.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify minds.model-change]
#[tokio::test(flavor = "current_thread")]
async fn concurrent_first_boot_agrees_on_one_default() {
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

            // Two processes race to initialize the same fresh kernel. Neither may fail.
            let mut one = spawn(&peer, state.path(), &["one.key"]);
            let mut two = spawn(&peer, state.path(), &["two.key"]);
            let first = readiness(&mut one, 1).await;
            let second = readiness(&mut two, 1).await;

            let one_id = id(state.path(), "one.key");
            let two_id = id(state.path(), "two.key");
            assert_eq!(first[0], format!("{one_id} minds/{one_id}/invocation"));
            assert_eq!(second[0], format!("{two_id} minds/{two_id}/invocation"));

            // One default, locked once, and a ceiling and locked record for each mind.
            assert_eq!(
                query(&conn, "minds/default-model").await,
                "(test echo none)"
            );
            assert_ne!(
                query(&conn, "(clave/locked-by minds/default-model)").await,
                "false"
            );
            for mind in [&one_id, &two_id] {
                assert_eq!(
                    query(&conn, &format!("(get minds/ceilings \"{mind}\")")).await,
                    "(test echo none)"
                );
                assert_eq!(
                    query(&conn, &format!("(clave/locked-by minds \"{mind}\")")).await,
                    format!("\"{mind}\"")
                );
            }

            one.kill().await.unwrap();
            two.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}
