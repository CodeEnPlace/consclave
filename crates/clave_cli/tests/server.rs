use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const CLAVE: &str = env!("CARGO_BIN_EXE_clave");

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(state: &Path) -> (Server, String) {
    start_with(state, Command::new(CLAVE))
}

fn start_with(state: &Path, mut command: Command) -> (Server, String) {
    let mut server = Server(
        command
            .arg("serve")
            .arg(state)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = server.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut peer = String::new();
        BufReader::new(stdout).read_line(&mut peer).unwrap();
        let _ = tx.send(peer);
    });
    let peer = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("server startup");
    assert!(
        !peer.trim().is_empty(),
        "server exited before publishing its ID"
    );
    (server, peer.trim().to_owned())
}

fn run(peer: &str, source: &str) -> Output {
    Command::new(CLAVE)
        .env("CLAVE_PEER", peer)
        .arg("run")
        .arg(source)
        .output()
        .unwrap()
}

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

// r[verify server.transport] r[verify server.session] r[verify server.durability] r[verify server.identity]
#[test]
fn real_clients_share_a_durable_session_and_reconnect_after_server_loss() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("prices.clave");
    let (server, id) = start(&state);
    let lock = File::options()
        .write(true)
        .open(state.with_added_extension("lock"))
        .unwrap();
    assert!(matches!(
        lock.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    success(run(&id, "(let double (fn (x) (* 2 x)))"));
    thread::scope(|threads| {
        let updates: Vec<_> = (0..4)
            .map(|i| {
                let peer = &id;
                threads.spawn(move || success(run(peer, &format!("(let client{i} {i})"))))
            })
            .collect();
        for update in updates {
            update.join().unwrap();
        }
    });
    assert_eq!(
        success(run(&id, "(list client0 client1 client2 client3)")),
        "(0 1 2 3)\n"
    );
    let primary = fs::read(&state).unwrap();
    let mtime = state.metadata().unwrap().modified().unwrap();
    let query = Command::new(CLAVE)
        .env("CLAVE_PEER", "invalid-overridden-id")
        .args(["run", "--peer", &id, "(double 21)"])
        .output()
        .unwrap();
    assert_eq!(success(query), "42\n");
    assert_eq!(
        success(run(&id, "(error \"ordinary\")")),
        "(error \"ordinary\")\n"
    );
    let fault = run(&id, "missing");
    assert!(!fault.status.success());
    assert!(String::from_utf8_lossy(&fault.stderr).contains("(error "));
    assert_eq!(fs::read(&state).unwrap(), primary);
    assert_eq!(state.metadata().unwrap().modified().unwrap(), mtime);
    drop(server);

    let (server, same_id) = start(&state);
    assert_eq!(id, same_id);
    assert_eq!(success(run(&id, "(double 23)")), "46\n");
    drop(server);
    let local = Command::new(CLAVE)
        .arg("probe")
        .arg(&state)
        .arg("(double 25)")
        .output()
        .unwrap();
    assert_eq!(success(local), "50\n");
}

// r[verify server.transport] r[verify server.session]
#[tokio::test]
async fn an_unfinished_request_does_not_hold_the_evaluator() {
    use directories::BaseDirs;
    use iroh::{Endpoint, EndpointAddr, endpoint::presets};

    let dir = tempfile::tempdir().unwrap();
    let (server, peer) = start(&dir.path().join("state"));
    let dirs = BaseDirs::new().unwrap();
    let route_file = dirs
        .runtime_dir()
        .unwrap_or(dirs.cache_dir())
        .join("clave/endpoints")
        .join(&peer);
    let address = fs::read_to_string(route_file)
        .unwrap()
        .lines()
        .map(|line| line.parse().unwrap())
        .fold(
            EndpointAddr::new(peer.parse().unwrap()),
            EndpointAddr::with_ip_addr,
        );
    let client = Endpoint::bind(presets::Minimal).await.unwrap();
    let connection = client.connect(address, b"clave/1").await.unwrap();
    let (mut unfinished, _) = connection.open_bi().await.unwrap();
    unfinished.write_all(b"(let unfinished").await.unwrap();

    let other = peer.clone();
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::task::spawn_blocking(move || run(&other, "(* 6 7)")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(success(result), "42\n");

    drop(unfinished);
    client.close().await;
    drop(server);
}

// r[verify minds.events] r[verify minds.provider] r[verify minds.scheduler]
#[test]
fn server_drains_pending_minds_and_restarts_at_rest() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let seed = r#"(let minds '{
        "abc12345" (("step0001" "2026-01-01T00:00:00Z" configure {provider "test" model "pause-once" thinking_level medium})
                    ("step0002" "2026-01-01T00:00:01Z" statement {role user text "hello"}))
        "abc12346" (("step0003" "2026-01-01T00:00:00Z" configure {provider "other" model "echo" thinking_level low})
                    ("step0004" "2026-01-01T00:00:01Z" statement {role user text "waiting"}))})"#;
    success(
        Command::new(CLAVE)
            .arg("probe")
            .arg(&state)
            .arg(seed)
            .output()
            .unwrap(),
    );
    let (server, peer) = start(&state);
    let history = success(run(&peer, "minds"));
    assert_eq!(history.matches(" usage ").count(), 2);
    assert_eq!(history.matches(" finish ").count(), 2);
    assert!(history.contains("Your mind ID is abc12345."));
    assert!(history.contains("reason pause_turn"));
    assert!(history.contains("reason end_turn"));
    let clave_core::Value::Map(registry) = clave_core::read(&history).unwrap() else {
        panic!("expected minds map")
    };
    let clave_core::Value::List(events) = &registry[&clave_core::Value::String("abc12345".into())]
    else {
        panic!("expected history")
    };
    let mut ids = std::collections::HashSet::new();
    let mut requests = std::collections::HashSet::new();
    let mut active = None;
    for event in events.iter().skip(2) {
        let clave_core::Value::List(fields) = event else {
            panic!("expected event")
        };
        let [
            clave_core::Value::String(id),
            clave_core::Value::String(at),
            clave_core::Value::Symbol(kind),
            clave_core::Value::Map(payload),
        ] = fields.iter().collect::<Vec<_>>()[..]
        else {
            panic!("invalid event envelope")
        };
        assert!(ids.insert(id) && id.len() == 8);
        chrono::DateTime::parse_from_rfc3339(at).unwrap();
        if kind == "startup" {
            continue;
        }
        let request = &payload[&clave_core::Value::sym("request_id")];
        if let Some(expected) = active {
            assert_eq!(request, expected);
        } else {
            assert!(requests.insert(clave_core::print(request)));
        }
        active = (kind != "finish").then_some(request);
        if kind == "statement" {
            assert_eq!(
                payload[&clave_core::Value::sym("text")],
                clave_core::Value::String("hello".into())
            );
        }
    }
    assert!(active.is_none());
    assert_eq!(requests.len(), 2);
    assert!(history.contains("role assistant"));
    assert!(history.contains("micros 0"));
    success(run(&peer, "(let saved minds)"));
    let activate = r#"(let minds (set saved "abc12346" (append (get-or saved "abc12346" '())
        '(("step0005" "2026-01-01T00:00:02Z" configure {provider "test"})))))"#;
    success(run(&peer, activate));
    let completed = success(run(&peer, "minds"));
    assert_eq!(completed.matches(" usage ").count(), 3);
    success(run(&peer, "(gc)"));
    drop(server);
    let (_server, peer) = start(&state);
    assert_eq!(success(run(&peer, "minds")), completed);
}

// r[verify minds.commands]
#[test]
fn prelude_mind_commands_drive_inference() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let (_server, peer) = start(&state);
    success(run(&peer, "(let id (mind/new))"));
    let id = success(run(&peer, "id"));
    assert_eq!(id.trim_matches(|c| c == '"' || c == '\n').len(), 8);
    assert!(success(run(&peer, r#"(mind/send id "hello from Clave")"#)).starts_with("(ok "));
    let history = success(run(&peer, "(get-or minds id '())"));
    assert!(history.contains("model \"echo\""));
    assert!(history.contains(&format!(
        r###"context "Your mind ID is {}.\n\n## Skills\n- clave: info on the clave language""###,
        id.trim().trim_matches('"')
    )));
    assert!(history.contains(r#"role user text "hello from Clave""#));
    assert!(history.contains(r#"role assistant text "hello from Clave""#));
    assert!(history.contains("reason end_turn"));
    assert!(success(run(&peer, r#"(mind/send "notfound" "hello")"#)).starts_with("(error "));
    assert_eq!(success(run(&peer, "(get-or minds id '())")), history);
}

// r[verify minds.startup]
#[test]
fn minds_snapshot_the_system_and_startup_text_at_creation() {
    let dir = tempfile::tempdir().unwrap();
    let (server, peer) = start(&dir.path().join("state"));
    assert_eq!(
        success(run(&peer, "SYSTEM.md")),
        "\"minimal system prompt\"\n"
    );
    assert_eq!(
        success(run(&peer, r#"(mind/on-startup "demo1234")"#)),
        "\"Your mind ID is demo1234.\\n\\n## Skills\\n- clave: info on the clave language\"\n"
    );
    success(run(
        &peer,
        r#"(let id (mind/new) SYSTEM.md "system one" project "follow the tests"
        mind/on-startup (fn (id) project))"#,
    ));
    let initial = success(run(&peer, "(get minds id)"));
    assert!(initial.contains("system \"system one\""));
    assert!(initial.contains("context \"follow the tests\""));
    assert!(!initial.contains(" usage "));
    success(run(&peer, "(let mind/on-startup (fn () 12))"));
    let rejected = run(&peer, "(mind/new)");
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("must return a string"));
    assert_eq!(success(run(&peer, "(length (keys minds))")), "1\n");
    drop(server);
    let (_server, peer) = start(&dir.path().join("state"));
    success(run(&peer, r#"(mind/send id "hello")"#));
    let completed = success(run(&peer, "(get minds id)"));
    assert_eq!(completed.matches(" startup ").count(), 1);
    assert!(completed.contains("reason end_turn"));
}

// r[verify minds.tool]
#[test]
fn clave_calls_commit_in_order_and_replay_results_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let (server, peer) = start(&state);
    success(run(&peer, "(let id (mind/new \"tool\"))"));
    let batch = r#"(calls "(cond ((let x 1) x))" "x" "(cond ((let saved x) (cond ((let x (+ saved 1)) x))))" "x")"#;
    let msg = clave_core::print(&clave_core::Value::String(batch.into()));
    success(run(&peer, &format!("(mind/send id {msg})")));
    assert_eq!(success(run(&peer, "x")), "2\n");
    let history = success(run(&peer, "(get minds id)"));
    assert_eq!(history.matches(" tool_call ").count(), 4);
    assert!(!history.contains(" tool_result ") && !history.contains(" tool_start "));
    let results = "(map (fn (e) (get-or (get-or e 3 {}) 'result false)) (filter (fn (e) (= (get-or e 2 ()) 'tool_call)) (get-or minds id ())))";
    assert_eq!(success(run(&peer, results)).trim(), "(1 1 2 2)");
    assert!(history.contains("text \"1 1 2 2\""));
    // r[verify observation.history] r[verify peek.source]
    let selector = "(do (let history (get-or minds id '()) calls (filter (fn (event) (= (get-or event 2 ()) 'tool_call)) history) payload (get-or (first calls) 3 {})) (get-or payload 'source ()))";
    let guide = "(do (let history (get-or minds id '()) calls (filter (fn (event) (= (get-or event 2 ()) 'tool_call)) history) payload (get-or (first calls) 3 {})) (peek (get-or payload 'source ())))";
    assert_eq!(success(run(&peer, guide)), "1\n");
    success(run(&peer, &format!("(let target {selector})")));
    assert_eq!(success(run(&peer, "(peek target)")), "1\n");
    assert_eq!(success(run(&peer, "(peek (read \"x\"))")), "(ok x)\n");
    drop(server);
    let (_server, peer) = start(&state);
    assert_eq!(
        success(run(&peer, "(peek target)")),
        "(cond ((let x 1) x))\n"
    );
    assert_eq!(success(run(&peer, "(get minds id)")), history);
    success(run(&peer, r#"(mind/send id "x")"#));
    let second = success(run(&peer, "(get minds id)"));
    assert_eq!(second.matches(" tool_call ").count(), 5);
    assert!(second.contains("text \"1 1 2 2\""));
}

// r[verify minds.remote]
fn live_provider(provider: &str, model: &str) {
    let dir = tempfile::tempdir().unwrap();
    let (_server, peer) = start(&dir.path().join("state"));
    let seed = r#"(let SYSTEM.md "Your final answer must include marker ORCHID." mind/on-startup (fn (id) "Use the clave tool to evaluate exactly the symbol fixture-token before answering. Include its returned string in the final reply.") fixture-token "hazel-7359")"#;
    success(run(&peer, seed));
    success(run(
        &peer,
        &format!(r#"(let subject (mind/new "{model}" "{provider}"))"#),
    ));
    success(run(
        &peer,
        r#"(mind/send subject "Follow your setup instructions and report both markers.")"#,
    ));
    let history = success(run(&peer, "(get minds subject)"));
    if let Some((_, failure)) = history.rsplit_once("detail ") {
        panic!(
            "provider failure: {}",
            failure.split("request_id").next().unwrap_or("")
        );
    }
    let call = history.find(" tool_call ").expect("missing tool call");
    let result = history[call..]
        .find(" result ")
        .expect("missing tool result")
        + call;
    let reply = &history[result..];
    assert!(history[..call].contains("(tool_arguments "));
    assert!(reply.contains("(text "));
    assert!(reply.contains("status ok"));
    let answer = reply
        .rsplit_once(" statement ")
        .expect("missing assistant response")
        .1;
    assert!(answer.contains("ORCHID") && answer.contains("hazel-7359"));
    assert!(answer.contains("end_turn"));
}

#[test]
#[ignore = "live paid API; requires OPENAI_API_KEY"]
fn live_oai() {
    live_provider("oai", "gpt-4.1-mini-2025-04-14");
}

#[test]
#[ignore = "live paid API; requires ANTHROPIC_API_KEY"]
fn live_anthropic() {
    live_provider("anthropic", "claude-haiku-4-5-20251001");
}

#[test]
#[ignore = "live paid API; requires MOONSHOT_API_KEY"]
fn live_moonshot() {
    live_provider("moonshot", "kimi-k2.6");
}

// r[verify minds.remote]
#[test]
fn missing_api_key_closes_only_the_affected_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new(CLAVE);
    command.env_remove("OPENAI_API_KEY");
    let (_server, peer) = start_with(&dir.path().join("state"), command);
    success(run(
        &peer,
        r#"(let remote (mind/new "gpt-4.1-mini-2025-04-14" "oai") local (mind/new))"#,
    ));
    success(run(&peer, r#"(mind/send remote "hello")"#));
    let failed = success(run(&peer, "(get minds remote)"));
    assert!(failed.contains("missing OPENAI_API_KEY") && failed.contains("status provider_error"));
    success(run(&peer, r#"(mind/send local "still serving")"#));
    let completed = success(run(&peer, "(get minds local)"));
    assert!(completed.contains("end_turn"));
    assert_eq!(success(run(&peer, "(get minds remote)")), failed);
}

// r[verify minds.streaming]
#[test]
fn streaming_test_provider_checkpoints_before_reply_and_recovers_partial_turn() {
    let dir = tempfile::tempdir().unwrap();
    let primary = dir.path().join("state");
    let (server, peer) = start(&primary);
    success(run(&peer, r#"(let id (mind/new "stream"))"#));
    let client = peer.clone();
    let writer = thread::spawn(move || run(&client, r#"(mind/send id "alpha beta gamma")"#));
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let interrupted = dir.path().join("interrupted");
    loop {
        let state = success(
            Command::new(CLAVE)
                .arg("export")
                .arg(&primary)
                .output()
                .unwrap(),
        );
        if state.contains("\"alpha \"") {
            fs::write(&interrupted, state).unwrap();
            let sample = success(
                Command::new(CLAVE)
                    .arg("probe")
                    .arg(&interrupted)
                    .arg("(get minds id)")
                    .output()
                    .unwrap(),
            );
            if sample.contains("status active") && sample.contains("(text 0) \"alpha \"") {
                break;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no partial checkpoint"
        );
        thread::sleep(Duration::from_millis(10));
    }
    success(writer.join().unwrap());
    // Clients can read the final text sample before the provider commits its finish event.
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    let history = loop {
        let history = success(run(&peer, "(get minds id)"));
        if history.contains("reason end_turn") {
            break history;
        }
        assert!(std::time::Instant::now() < deadline, "{history}");
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(history.matches(" stream ").count(), 1);
    assert!(
        history.contains("(text 0) \"alpha beta gamma\"") && history.contains("status complete")
    );
    let identity = history
        .split_once(" stream ")
        .unwrap()
        .0
        .rsplit_once('(')
        .unwrap()
        .1
        .to_owned();
    let partial = success(
        Command::new(CLAVE)
            .arg("probe")
            .arg(&interrupted)
            .arg("(get minds id)")
            .output()
            .unwrap(),
    );
    assert!(partial.contains(&identity) && partial.contains("status active"));
    assert!(partial.contains("(text 0) \"alpha \""));

    assert!(
        history.contains("reason end_turn")
            && history.contains("role assistant text \"alpha beta gamma\"")
    );
    drop(server);
    let (_server, peer) = start(&interrupted);
    let history = success(run(&peer, "(get minds id)"));
    assert!(history.contains("status interrupted") && history.contains("reason interrupted"));
    assert_eq!(history.matches(" stream ").count(), 1);
    assert!(history.contains(&identity) && history.contains("(text 0) \"alpha \""));
    assert!(!history.contains("role assistant"));
}

#[test]
fn restart_preserves_legacy_fragment_events_and_closes_their_request() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let seed = r#"(let minds '{"legacy01" (
        ("config01" "2026-01-01T00:00:00Z" configure {provider "test" model "echo" thinking_level none})
        ("user0001" "2026-01-01T00:00:01Z" statement {role user text "hello"})
        ("start001" "2026-01-01T00:00:02Z" stream_start {request_id "request1"})
        ("delta001" "2026-01-01T00:00:03Z" stream_delta {request_id "request1" channel text index 0 text "hel"}))})"#;
    success(
        Command::new(CLAVE)
            .arg("probe")
            .arg(&state)
            .arg(seed)
            .output()
            .unwrap(),
    );
    let (_server, peer) = start(&state);
    let history = success(run(&peer, "minds"));
    assert!(history.contains("reason interrupted") && history.contains("text \"hel\""));
    assert_eq!(history.matches(" stream_delta ").count(), 1);
    assert!(!history.contains(" stream "));
}

// r[verify minds.tool-handoff]
#[test]
fn review_recovery_leaves_a_tool_call_without_handoff_idle() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let source = r#"(let minds {"mind0001" (("call0001" "2026-01-01T00:00:00Z" tool_call {tool "clave" request_id "req00001" source "(cond ((let dispatched 27) dispatched))"}))})"#;
    success(
        Command::new(CLAVE)
            .arg("probe")
            .arg(&state)
            .arg(source)
            .output()
            .unwrap(),
    );
    let (_server, peer) = start(&state);
    let reply = run(&peer, "dispatched");
    assert!(
        !reply.status.success(),
        "malformed history ran a tool: {:?}",
        reply.stdout
    );
    assert!(
        String::from_utf8(reply.stderr)
            .unwrap()
            .contains("unbound symbol dispatched")
    );
    let history = success(run(&peer, "(get minds \"mind0001\")"));
    assert!(!history.contains("tool_start"));
}

// r[verify minds.tool-handoff]
#[test]
fn mismatched_and_mixed_tool_batches_do_not_block_an_independent_mind() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let event = |id: &str, kind: &str, data: &str| {
        format!(r#"("{id}" "2026-01-01T00:00:00Z" {kind} {data})"#)
    };
    let configure = event(
        "config01",
        "configure",
        r#"{model "tool" provider "test" thinking_level none}"#,
    );
    let user = event("user0001", "statement", r#"{role user text "go"}"#);
    let call = |id, request| {
        event(
            id,
            "tool_call",
            &format!(
                r#"{{tool "clave" request_id "{request}" source "(cond ((let leaked 99) leaked))"}}"#
            ),
        )
    };
    let finish = event(
        "finish01",
        "finish",
        r#"{reason tool_use request_id "request2"}"#,
    );
    let first = call("call0001", "request1");
    let second = call("call0002", "request2");
    let source = format!(
        r#"(let minds {{"invalid1" ({configure} {user} {first} {finish}) "invalid2" ({configure} {user} {first} {second} {finish})}})"#
    );
    success(
        Command::new(CLAVE)
            .arg("probe")
            .arg(&state)
            .arg(source)
            .output()
            .unwrap(),
    );
    let (_server, peer) = start(&state);
    success(run(&peer, r#"(let independent (mind/new "tool"))"#));
    success(run(
        &peer,
        r#"(mind/send independent "(cond ((let valid-tool true) valid-tool))")"#,
    ));
    assert_eq!(success(run(&peer, "valid-tool")), "true\n");
    assert!(!run(&peer, "leaked").status.success());
}

// r[verify hands.discovery] r[verify hands.registration] r[verify hands.bash]
// r[verify hands.execution] r[verify hands.timeout] r[verify hands.disconnect]
#[test]
fn connected_hand_overlaps_commands_and_preserves_independent_results() {
    let dir = tempfile::tempdir().unwrap();
    let (_core, peer) = start(&dir.path().join("state"));
    assert_eq!(success(run(&peer, "(keys hands)")).trim(), "()");
    let hand_dir = dir.path().join("hand");
    fs::create_dir(&hand_dir).unwrap();
    let slow =
        "printf started; while [ ! -f sibling ]; do sleep 0.1; done; printf overlapped; sleep 60";
    let next = "touch sibling; printf second >&2; exit 7";
    let mut hand = Server(
        Command::new(CLAVE)
            .current_dir(&hand_dir)
            .args(["hand", "--peer", &peer, "--identity"])
            .arg(hand_dir.join("identity"))
            .args(["--allow-command", slow, "--allow-command", next])
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        if success(run(&peer, "(length (keys hands))")).trim() == "1" {
            break;
        }
        assert!(
            hand.0.try_wait().unwrap().is_none(),
            "hand exited before registration"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "hand registration timed out"
        );
    }
    success(run(&peer, "(let hand-id (first (keys hands)))"));
    let submit = format!(r#"(cond ((let pending (bash hand-id "{slow}" 6)) 'submitted))"#);
    assert_eq!(success(run(&peer, &submit)).trim(), "submitted");
    let submit_next = format!(r#"(cond ((let queued (bash hand-id "{next}" 28800)) 'queued))"#);
    assert_eq!(success(run(&peer, &submit_next)).trim(), "queued");
    let preview = success(run(&peer, "(peek pending)"));
    assert!(
        preview.contains("status running") && preview.contains("started"),
        "{preview}"
    );
    let result = success(run(&peer, "pending"));
    assert!(
        result.contains("status timeout") && result.contains("startedoverlapped"),
        "{result}"
    );
    let result = success(run(&peer, "queued"));
    assert!(
        result.contains("status exited")
            && result.contains("exit_code 7")
            && result.contains("second"),
        "{result}"
    );
    let denied = run(&peer, r#"(bash hand-id "printf unapproved")"#);
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("status exited"));
    drop(hand);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while success(run(&peer, "(length (keys hands))")).trim() != "0" {
        assert!(
            std::time::Instant::now() < deadline,
            "disconnected hand remained registered"
        );
    }
}

// r[verify minds.history-authority] r[verify minds.history-edit]
#[test]
fn tool_can_revise_its_history_and_cannot_delete_an_idle_sibling() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let (server, peer) = start(&state);
    success(run(
        &peer,
        r#"(let own (mind/new "tool") sibling (mind/new))"#,
    ));
    let sibling = success(run(&peer, "(get minds sibling)"));
    let edit = r#"(cond ((let patch (do (let h (get-or minds own ()) e (get-or h 2 ())) (set minds own (set h 2 (set e 3 (set (get-or e 3 {}) 'text "corrected")))))) (cond ((let minds patch) 'revised))))"#;
    let forbidden = "(cond ((let patch (del minds sibling)) (cond ((let minds patch) 'removed))))";
    let quote = |text: &str| clave_core::print(&clave_core::Value::String(text.into()));
    let task = format!(
        "(calls {} {} {})",
        quote(edit),
        quote(forbidden),
        quote("42")
    );
    success(run(&peer, &format!("(mind/send own {})", quote(&task))));
    let read_text = "(get-or (get-or (get-or (get-or minds own ()) 2 ()) 3 {}) 'text false)";
    assert_eq!(success(run(&peer, read_text)).trim(), r#""corrected""#);
    let history = success(run(&peer, "(get minds own)"));
    assert_eq!(history.matches(" tool_call ").count(), 3);
    assert_eq!(history.matches("status error").count(), 1);
    assert!(history.contains("reason end_turn"));
    assert_eq!(success(run(&peer, "(get minds sibling)")), sibling);
    drop(server);
    let (_server, peer) = start(&state);
    assert_eq!(success(run(&peer, "(get minds own)")), history);
    assert_eq!(success(run(&peer, "(get minds sibling)")), sibling);
}

// r[verify minds.halt] r[verify minds.halt-dispatch]
#[test]
fn halt_hook_can_rewrite_history_and_continue_once() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    let (server, peer) = start(&state);
    success(run(
        &peer,
        r#"(let id (mind/new "pause-once") other (mind/new))"#,
    ));
    let other = success(run(&peer, "(get minds other)"));
    let hook = r#"(let on-halt (fn (me)
        (let h (get-or minds me ()))
        (let stops (filter (fn (e) (= (get-or (get-or e 3 {}) 'reason false) 'end_turn)) h))
        (cond ((= (length stops) 1)
               (do (mind/replace-history me (filter (fn (e) (not (= (get-or e 2 false) 'usage))) h))
                   (mind/send me "continued")))
              (true ()))))"#;
    success(run(&peer, hook));
    success(run(&peer, r#"(mind/send id "start")"#));
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let history = loop {
        let h = success(run(&peer, "(get minds id)"));
        assert!(!h.contains("halt_error"), "{h}");
        if h.matches("reason end_turn").count() == 2 {
            break h;
        }
        assert!(std::time::Instant::now() < deadline, "{h}");
    };
    assert!(
        history.contains(r#"role assistant text "continued""#),
        "{history}"
    );
    assert!(history.contains("reason pause_turn"), "{history}");
    assert_eq!(history.matches("role user").count(), 2, "{history}");
    assert!(!history.contains("halt_error"), "{history}");
    let first = history.split_once("reason end_turn").unwrap().0;
    assert!(!first.contains(" usage "), "{history}");
    assert_eq!(success(run(&peer, "(get minds other)")), other);
    drop(server);
    let (_server, peer) = start(&state);
    assert_eq!(success(run(&peer, "(get minds id)")), history);
}

// r[verify minds.halt-dispatch]
#[test]
fn failing_halt_hook_preserves_the_provider_stop_and_both_histories() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, peer) = start(&dir.path().join("state"));
    success(run(&peer, r#"(let owner (mind/new) sibling (mind/new))"#));
    let sibling = success(run(&peer, "(get minds sibling)"));
    success(run(
        &peer,
        r#"(let on-halt (fn (id) (mind/send id "should roll back") (mind/replace-history sibling ())))"#,
    ));
    success(run(&peer, r#"(mind/send owner "done")"#));
    let history = success(run(&peer, "(get minds owner)"));
    assert!(
        history.contains("reason end_turn") && history.contains("halt_error"),
        "{history}"
    );
    assert!(!history.contains("should roll back"), "{history}");
    assert_eq!(success(run(&peer, "(get minds sibling)")), sibling);
}

// r[verify server.query] r[verify query.read-only]
#[test]
fn query_multiplexes_live_values_and_closes_only_the_mutating_subscription() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, peer) = start(&dir.path().join("state"));
    success(run(&peer, "(let score 10)"));
    let mut query = Server(
        Command::new(CLAVE)
            .env("CLAVE_PEER", &peer)
            .args([
                "query",
                "score",
                r#"(string-append "two" "\nlines")"#,
                "(cond ((<= 11 score) (let illegal 1)) (true -1))",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let output = query.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            if tx.send(line.unwrap()).is_err() {
                break;
            }
        }
    });
    let mut first: Vec<_> = (0..3)
        .map(|_| rx.recv_timeout(Duration::from_secs(8)).unwrap())
        .collect();
    first.sort();
    assert_eq!(first, [r#""two\nlines""#, "-1", "10"]);
    success(run(&peer, "(let score 11)"));
    let mut second: Vec<_> = (0..2)
        .map(|_| rx.recv_timeout(Duration::from_secs(8)).unwrap())
        .collect();
    second.sort();
    assert_eq!(second, [r#""two\nlines""#, "11"]);
    assert!(!run(&peer, "illegal").status.success());
    success(run(&peer, "(let score 12)"));
    let mut third: Vec<_> = (0..2)
        .map(|_| rx.recv_timeout(Duration::from_secs(8)).unwrap())
        .collect();
    third.sort();
    assert_eq!(third, [r#""two\nlines""#, "12"]);
    let failed = Command::new(CLAVE)
        .args(["query", "--peer", &peer, "(gc)"])
        .output()
        .unwrap();
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    assert!(!failed.stderr.is_empty());
}

// r[verify server.revisions] r[verify server.recovery]
#[test]
fn serve_migrates_a_text_primary_and_keeps_an_independent_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("legacy.clave");
    let original = "'{bindings {answer 42} version 3}";
    fs::write(&file, original).unwrap();
    let (server, peer) = start(&file);
    let exported = success(
        Command::new(CLAVE)
            .arg("export")
            .arg(&file)
            .args(["--revision", "0"])
            .output()
            .unwrap(),
    );
    assert!(exported.contains("answer"));
    let backups = fs::read_dir(file.with_added_extension("snapshots"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(backups.len(), 1);
    assert_eq!(fs::read_to_string(&backups[0]).unwrap(), original);
    assert_eq!(success(run(&peer, "answer")), "42\n");
    drop(server);
    let bytes = fs::read(&file).unwrap();
    assert_eq!(
        success(
            Command::new(CLAVE)
                .arg("export")
                .arg(&file)
                .output()
                .unwrap()
        ),
        exported
    );
    assert_eq!(fs::read(&file).unwrap(), bytes);
    let revisions = success(
        Command::new(CLAVE)
            .arg("revisions")
            .arg(&file)
            .output()
            .unwrap(),
    );
    assert_eq!(revisions.lines().count(), 1);
    assert!(revisions.starts_with("0 ") && revisions.trim_end().ends_with('Z'));
    assert_eq!(
        success(
            Command::new(CLAVE)
                .arg("probe")
                .arg(&file)
                .arg("answer")
                .output()
                .unwrap()
        ),
        "42\n"
    );
}

// r[verify minds.set-model] r[verify minds.model-change]
#[test]
fn model_changes_during_streaming_apply_to_the_next_request_and_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("models.redb");
    let (server, peer) = start(&state);
    success(run(&peer, r#"(let id (mind/new "stream"))"#));
    let prompt = "sample ".repeat(32);
    let statement = format!(r#"(mind/send id "{prompt}")"#);
    let client = peer.clone();
    let writer = thread::spawn(move || success(run(&client, &statement)));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let current = success(run(&peer, "(peek (get-or minds id ()))"));
        if current.contains("status active") {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "missing active stream: {current}"
        );
    }
    let changed = success(run(
        &peer,
        "(mind/record 'set-model id 'test 'echo 'medium)",
    ));
    assert_eq!(changed.trim(), "(ok ())");
    writer.join().unwrap();
    let history = loop {
        let history = success(run(&peer, "(peek (get-or minds id ()))"));
        if history.contains("reason end_turn") {
            break history;
        }
        assert!(std::time::Instant::now() < deadline, "{history}");
    };
    assert!(!history.contains("interrupted") && !history.contains(" thinking "));
    assert_eq!(history.matches(" stream ").count(), 1);
    assert_eq!(history.matches(" configure ").count(), 2);
    assert!(
        history.find("model \"echo\"").unwrap() < history.find("role assistant").unwrap(),
        "{history}"
    );
    assert!(
        success(run(
            &peer,
            "(mind/record 'set-model id 'test 'missing 'none)"
        ))
        .starts_with("(error ")
    );
    assert_eq!(success(run(&peer, "(peek (get-or minds id ()))")), history);
    drop(server);
    let (_server, peer) = start(&state);
    assert_eq!(success(run(&peer, "(peek (get-or minds id ()))")), history);
    success(run(&peer, r#"(mind/send id "next")"#));
    let next = success(run(&peer, "(get-or minds id ())"));
    assert!(next.contains(" thinking ") && next.contains(r#"role assistant text "next""#));
}

// r[verify minds.child]
#[test]
fn a_tool_spawns_children_with_linked_histories_and_independent_inference() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("children.redb");
    let (server, peer) = start(&path);
    success(run(&peer, "(let parent (mind/new \"tool\"))"));
    let parent = success(run(&peer, "parent")).trim().to_owned();
    let batch = r#"(calls "(set-model 'test 'tool 'low)" "(mind/spawn 'test 'echo 'none \"child one ready\")" "(mind/spawn 'test 'echo 'low \"child two ready\")")"#;
    let msg = clave_core::print(&clave_core::Value::String(batch.into()));
    success(run(&peer, &format!("(mind/send parent {msg})")));
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let history = loop {
        let value = success(run(&peer, "(get-or minds parent ())"));
        if value.contains("reason end_turn") {
            break value;
        }
        assert!(std::time::Instant::now() < deadline, "{value}");
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(history.matches(" child_spawn ").count(), 2, "{history}");
    assert_eq!(history.matches(" configure ").count(), 2, "{history}");
    assert_eq!(history.matches(" tool_call ").count(), 3);
    let ids = success(run(
        &peer,
        "(map (fn (e) (get-or (get-or e 3 {}) 'child false)) (filter (fn (e) (= (get-or e 2 ()) 'child_spawn)) (get-or minds parent ())))",
    ));
    let clave_core::Value::List(ids) = clave_core::read(&ids).unwrap() else {
        panic!("expected child IDs")
    };
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    for (id, prompt) in ids.iter().zip(["child one ready", "child two ready"]) {
        let id = clave_core::print(id);
        let child = loop {
            let value = success(run(&peer, &format!("(get-or minds {id} ())")));
            if value.contains("reason end_turn") {
                break value;
            }
            assert!(std::time::Instant::now() < deadline, "{value}");
            thread::sleep(Duration::from_millis(25));
        };
        assert!(child.contains(&format!("parent_id {parent}")), "{child}");
        assert!(
            child.contains(&format!("Your mind ID is {}", id.trim_matches('"'))),
            "{child}"
        );
        assert!(
            child.contains(&format!("role assistant text \"{prompt}\"")),
            "{child}"
        );
    }
    let first = clave_core::print(&ids[0]);
    let second = clave_core::print(&ids[1]);
    let sibling = success(run(&peer, &format!("(get-or minds {second} ())")));
    success(run(
        &peer,
        &format!("(mind/set-model {first} 'test 'tool 'none)"),
    ));
    let quote = |s: &str| clave_core::print(&clave_core::Value::String(s.into()));
    let batch = format!(
        "(calls {} {})",
        quote(&format!("(mind/send {parent} \"edit parent\")")),
        quote(&format!("(mind/send {second} \"edit sibling\")"))
    );
    success(run(
        &peer,
        &format!("(mind/send {first} {})", quote(&batch)),
    ));
    assert_eq!(success(run(&peer, "(get-or minds parent ())")), history);
    assert_eq!(
        success(run(&peer, &format!("(get-or minds {second} ())"))),
        sibling
    );
    let attempted = success(run(&peer, &format!("(get-or minds {first} ())")));
    assert_eq!(attempted.matches("status error").count(), 2, "{attempted}");
    assert_eq!(success(run(&peer, "(length (keys minds))")), "3\n");
    assert_eq!(
        success(run(&peer, "(mind/spawn 'test 'echo 'none)")),
        "(error \"no current mind\")\n"
    );
    drop(server);
    let (_restarted, peer) = start(&path);
    assert_eq!(success(run(&peer, "(get-or minds parent ())")), history);
}

// r[verify minds.model-ratchet]
#[test]
fn tool_and_client_have_different_model_authority_after_reopening_the_same_journal() {
    let directory = tempfile::tempdir().unwrap();
    let state = directory.path().join("authority.redb");
    let (server, peer) = start(&state);
    success(run(&peer, r#"(let parent (mind/new "tool"))"#));
    let prompt = r#"(calls "(set-model 'oai 'gpt-4.1-mini-2025-04-14 'none)" "(mind/spawn 'oai 'gpt-4.1-mini-2025-04-14 'none)" "(mind/new)" "42")"#;
    let prompt = clave_core::print(&clave_core::Value::String(prompt.into()));
    success(run(&peer, &format!("(mind/send parent {prompt})")));
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let history = loop {
        let history = success(run(&peer, "(get-or minds parent ())"));
        if history.contains("reason end_turn") {
            break history;
        }
        assert!(std::time::Instant::now() < deadline, "{history}");
        thread::sleep(Duration::from_millis(25));
    };
    assert_eq!(history.matches(" configure ").count(), 1, "{history}");
    assert_eq!(history.matches(" tool_call ").count(), 4, "{history}");
    assert_eq!(success(run(&peer, "(length (keys minds))")).trim(), "1");
    drop(server);

    let (_server, peer) = start(&state);
    assert_eq!(success(run(&peer, "(get-or minds parent ())")), history);
    let promoted = success(run(
        &peer,
        "(mind/set-model parent 'oai 'gpt-4.1-mini-2025-04-14 'none)",
    ));
    assert_eq!(promoted.trim(), "(ok ())");
    let promoted = success(run(&peer, "(get-or minds parent ())"));
    assert_eq!(promoted.matches(" configure ").count(), 2);
    assert_eq!(
        promoted.matches(" stream ").count(),
        history.matches(" stream ").count()
    );
}

// r[verify minds.tool-handoff]
#[test]
fn followups_during_bash_preempt_and_completion_wakes_the_mind() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, peer) = start(&dir.path().join("state.redb"));
    let command = "touch started; while [ ! -f release ]; do sleep 0.05; done; printf ready";
    let _hand = Server(
        Command::new(CLAVE)
            .current_dir(dir.path())
            .args(["hand", "--peer", &peer, "--identity"])
            .arg(dir.path().join("identity"))
            .args(["--allow-command", command])
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while success(run(&peer, "(length (keys hands))")).trim() != "1" {
        assert!(std::time::Instant::now() < deadline);
    }
    success(run(&peer, r#"(let id (mind/new "tool"))"#));
    let source = format!(r#"(bash (first (keys hands)) "{command}" 25)"#);
    let msg = clave_core::print(&clave_core::Value::String(source));
    success(run(&peer, &format!("(mind/send id {msg})")));
    while !dir.path().join("started").exists() {
        assert!(std::time::Instant::now() < deadline);
        thread::sleep(Duration::from_millis(25));
    }
    success(run(&peer, r#"(mind/send id "(+ 50 2)")"#));
    loop {
        let h = success(run(&peer, "(peek (get-or minds id ()))"));
        if h.contains("role assistant text \"52\"") {
            assert!(h.contains("status running"), "{h}");
            assert!(!h.contains(" tool_completion "), "{h}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{h}");
    }
    fs::write(dir.path().join("release"), "").unwrap();
    loop {
        let h = success(run(&peer, "(peek (get-or minds id ()))"));
        if h.matches("reason end_turn").count() == 2 {
            assert_eq!(h.matches(" tool_call ").count(), 2, "{h}");
            assert_eq!(h.matches(" tool_completion ").count(), 1, "{h}");
            assert!(h.contains("ready"), "{h}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{h}");
    }
}

// r[verify minds.scheduler]
#[test]
fn retry_failed_request_uses_saved_message_once() {
    let dir = tempfile::tempdir().unwrap();
    let (_server, peer) = start(&dir.path().join("retry.redb"));
    success(run(
        &peer,
        r#"(let minds '{"retry001" (
        ("config01" "2026-01-01T00:00:00Z" configure {model "echo" provider "test" thinking_level none})
        ("startup1" "2026-01-01T00:00:01Z" startup {system "policy" context ""})
        ("user0001" "2026-01-01T00:00:02Z" statement {role user text "saved prompt"})
        ("finish01" "2026-01-01T00:00:03Z" finish {request_id "request1" reason provider_error}))})"#,
    ));
    let retry = r#"(mind/record 'retry "retry001" "request1")"#;
    assert!(success(run(&peer, retry)).starts_with("(ok "));
    let deadline = std::time::Instant::now() + Duration::from_secs(12);
    loop {
        let h = success(run(&peer, r#"(peek (get-or minds "retry001" ()))"#));
        if h.contains("reason end_turn") {
            assert_eq!(h.matches("role user ").count(), 1);
            assert_eq!(h.matches("role assistant text \"saved prompt\"").count(), 1);
            assert_eq!(h.matches(" retry ").count(), 1);
            assert!(h.contains("reason provider_error"));
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{h}");
    }
    assert!(success(run(&peer, retry)).starts_with("(error "));
}
