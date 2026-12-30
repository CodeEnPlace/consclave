//! The initial prompt crosses the real provider, kernel tool and follow-up request boundaries.
use clave_kernel_lib::{
    Kernel,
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

// r[verify minds.scheduler]
// r[verify minds.tool]
// r[verify minds.startup]
// r[verify minds.model-rank]
// r[verify minds.discovery]
// r[verify minds.provider]
#[tokio::test(flavor = "current_thread")]
async fn initial_prompt_runs_lisp_as_the_mind_and_returns_the_answer_to_the_model() {
    LocalSet::new().run_until(async {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let address = kernel.addr();
        let peer = format!("{}@{}", address.id, address.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, address).await.unwrap();
        let admin = format!(r#"(do (let clave/admin-keys '("{}")) true)"#, client.id());
        wire::once(&conn, Op::Eval, admin.as_bytes()).await.unwrap();
        wire::once(&conn, Op::Eval, br#"(do
            (let minds/default-model '(test tool none)
                 minds/AGENTS.md (fn (id) "(do (let inference/proof 41) (lock inference/proof) (+ inference/proof 1))"))
            (lock minds/default-model) true)"#).await.unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
            .arg("--peer").arg(peer).arg("--state").arg(state.path())
            .env_remove("ANTHROPIC_API_KEY")
            .stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap();
        assert_eq!(ready, "ready");
        // r[minds.discovery]: an empty registry starts no minds, so nothing may be announced before one is added.
        assert!(timeout(Duration::from_secs(1), lines.next_line()).await.is_err(), "a mind started without a record");
        let id = iroh::SecretKey::generate().public().to_string()[..8].to_owned();
        let register = format!(r#"(do (let minds (set minds "{id}" {{}})) true)"#);
        wire::once(&conn, Op::Eval, register.as_bytes()).await.unwrap();
        let attached = timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap();
        assert_eq!(attached, format!("{id} minds/{id}/invocation"));
        assert!(state.path().join(format!("{id}.key")).is_file(), "the registry ID does not own a key file");
        let record = format!(r#"(get minds "{id}")"#);
        let key = wire::once(&conn, Op::Query, format!("(get {record} 'endpoint)").as_bytes()).await.unwrap();
        let mut proof = wire::request(&conn, Op::Watch, b"(clave/locked-by inference/proof)").await.unwrap();
        timeout(Duration::from_secs(10), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut proof).await.unwrap() {
                if bytes != b"false" {
                    assert_eq!(bytes, key, "the tool did not run with the record's endpoint authority");
                    return;
                }
            }
            panic!("proof subscription closed");
        }).await.expect("initial prompt did not run its tool");
        let form = format!("(get {record} 'transcript)");
        let mut history = wire::request(&conn, Op::Watch, form.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(10), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut history).await.unwrap() {
                let history = std::str::from_utf8(&bytes).unwrap();
                if history.contains("role assistant") && history.contains("text \"42\"") {
                    return;
                }
            }
            panic!("transcript subscription closed");
        }).await.expect("model did not answer with the tool result");
        let output = format!("(get-deep (find (fn (entry) (= (get entry 2) 'tool_result)) {form} false) '(3 output))");
        assert_eq!(wire::once(&conn, Op::Query, format!("(type-of {output})").as_bytes()).await.unwrap(), b"number");

        // r[verify minds.model-history]
        let configure = format!(r#"(do (let minds (set minds "{id}" (set {record} 'model '(test echo low)))) true)"#);
        wire::once(&conn, Op::Eval, configure.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(6), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut history).await.unwrap() {
                if std::str::from_utf8(&bytes).unwrap().contains("model_change {model (test echo low)}") { return; }
            }
            panic!("transcript subscription closed");
        }).await.expect("idle mind omitted the configured tuple");
        let update = format!(r#"(do
            (let minds/ceilings (set minds/ceilings "{id}" '(test echo none)))
            (let minds (set minds "{id}" (set
                (set {record} 'model '(anthropic claude-opus-4-7 max))
                'transcript (append {form}
                    '("nextuser" 2 statement {{role user text "(+ 50 7)"}})))))
            true)"#);
        wire::once(&conn, Op::Eval, update.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(10), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut history).await.unwrap() {
                if std::str::from_utf8(&bytes).unwrap().contains(r#"role assistant text "(+ 50 7)""#) {
                    return;
                }
            }
            panic!("transcript subscription closed");
        }).await.expect("the running mind did not use the admin's new echo ceiling");
        let unavailable = format!(r#"(do
            (let minds/ceilings (set minds/ceilings "{id}" '(anthropic claude-opus-4-7 max)))
            (let minds (set minds "{id}" (set {record} 'transcript
                (append {form} '("lastuser" 3 statement {{role user text "try again"}})))))
            true)"#);
        wire::once(&conn, Op::Eval, unavailable.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(8), async {
            loop {
                if let Ok(bytes) = wire::once(&conn, Op::Query, form.as_bytes()).await {
                    let history = std::str::from_utf8(&bytes).unwrap();
                    if history.contains("reason provider_error") && history.contains("missing ANTHROPIC_API_KEY") {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }).await.expect("a failed provider request did not leave a readable fault");
        child.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    }).await;
}

// r[verify minds.scheduler]
// r[verify minds.stream-volatile]
#[tokio::test(flavor = "current_thread")]
async fn input_during_streaming_preserves_both_answers() {
    LocalSet::new().run_until(async {
        let state = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, addr).await.unwrap();
        let init = format!(r#"(do (let clave/admin-keys '("{}") minds/default-model '(test stream none)
            minds/AGENTS.md (fn (id) "one two three four five six seven eight nine ten")) true)"#, client.id());
        wire::once(&conn, Op::Eval, init.as_bytes()).await.unwrap();
        let identities = tempfile::tempdir().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_clave-inference")).arg("--peer").arg(peer)
            .arg("--state").arg(identities.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert_eq!(timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap(), "ready");
        let mind = iroh::SecretKey::generate().public().to_string()[..8].to_owned();
        let register = format!(r#"(do (let minds (set minds "{mind}" {{}})) true)"#);
        wire::once(&conn, Op::Eval, register.as_bytes()).await.unwrap();
        let attached = timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap();
        assert_eq!(attached, format!("{mind} minds/{mind}/invocation"));
        let record = format!(r#"(get minds "{mind}")"#);
        let transcript = format!("(get {record} 'transcript)");
        let mut live = wire::request(&conn, Op::Watch, b"(clave/is-volatile minds)").await.unwrap();
        timeout(Duration::from_secs(6), async {
            loop {
                match wire::frame(&mut live).await.unwrap() {
                    wire::Frame::Sample(sample) if sample == b"true" => break,
                    wire::Frame::Sample(_) => (),
                    wire::Frame::Done(_) => panic!("liveness subscription closed"),
                }
            }
        }).await.expect("first response never became live");
        let parts = format!("(get (get (get {transcript} 1) 3) 'parts)");
        let mut previews = wire::request(&conn, Op::Watch, parts.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(5), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut previews).await.unwrap() {
                let sample = std::str::from_utf8(&bytes).unwrap();
                if let Some(prefix) = sample.strip_prefix("{(text 0) \"").and_then(|s| s.strip_suffix("\"}")) {
                    let answer = "one two three four five six seven eight nine ten";
                    if !prefix.is_empty() && prefix != answer && answer.starts_with(prefix) { return }
                }
            }
            panic!("preview subscription closed");
        }).await.expect("no partial response observed");
        let add = format!(r#"(do (let minds (set minds "{mind}" (set {record} 'transcript
            (append {transcript} '("incoming" 2 statement {{role user text "second message"}}))))) true)"#);
        wire::once(&conn, Op::Eval, add.as_bytes()).await.unwrap();
        let mut history = wire::request(&conn, Op::Watch, transcript.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(12), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut history).await.unwrap() {
                let history = std::str::from_utf8(&bytes).unwrap();
                if history.contains(r#"role assistant text "second message""#) {
                    assert_eq!(history.matches(r#"role assistant text "one two three four five six seven eight nine ten""#).count(), 1);
                    return;
                }
            }
            panic!("transcript subscription closed");
        }).await.expect("input appended during inference did not receive an answer");
        child.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    }).await;
}

// r[verify minds.stream-volatile]
// r[verify minds.discovery]
#[tokio::test(flavor = "current_thread")]
async fn restarting_kernel_and_driver_closes_the_interrupted_entry_without_replay() {
    LocalSet::new().run_until(async {
        let directory = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), directory.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, addr).await.unwrap();
        wire::once(&conn, Op::Eval, br#"(do (let minds/default-model '(test stream none)
            minds/AGENTS.md (fn (id) "one two three four five six seven eight nine ten eleven twelve")) true)"#).await.unwrap();
        let mut first = Command::new(env!("CARGO_BIN_EXE_clave-inference")).arg("--peer").arg(peer)
            .arg("--state").arg(state.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(first.stdout.take().unwrap()).lines();
        assert_eq!(timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap(), "ready");
        let mind = iroh::SecretKey::generate().public().to_string()[..8].to_owned();
        let register = format!(r#"(do (let minds (set minds "{mind}" {{}})) true)"#);
        wire::once(&conn, Op::Eval, register.as_bytes()).await.unwrap();
        let attached = timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap();
        assert_eq!(attached, format!("{mind} minds/{mind}/invocation"));
        let record = format!(r#"(get minds "{mind}")"#);
        let transcript = format!("(get {record} 'transcript)");
        let key = wire::once(&conn, Op::Query, format!("(get {record} 'endpoint)").as_bytes()).await.unwrap();
        let mut live = wire::request(&conn, Op::Watch, b"(clave/is-volatile minds)").await.unwrap();
        timeout(Duration::from_secs(6), async {
            loop {
                match wire::frame(&mut live).await.unwrap() {
                    wire::Frame::Sample(sample) if sample == b"true" => break,
                    wire::Frame::Sample(_) => (),
                    wire::Frame::Done(_) => panic!("response never became live"),
                }
            }
        }).await.expect("response never became live");
        let stream_id = wire::once(&conn, Op::Query, format!("(get (get {transcript} -1) 0)").as_bytes()).await.unwrap();
        first.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), directory.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let conn = wire::connect(&client, addr).await.unwrap();
        let mut again = Command::new(env!("CARGO_BIN_EXE_clave-inference")).arg("--peer").arg(peer)
            .arg("--state").arg(state.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(again.stdout.take().unwrap()).lines();
        // r[minds.discovery]: the record survives, so a restart resumes it without being registered again.
        assert_eq!(timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap(), "ready");
        assert_eq!(timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap(), attached);
        assert_eq!(
            wire::once(&conn, Op::Query, format!("(get {record} 'endpoint)").as_bytes()).await.unwrap(), key,
            "the resumed mind did not keep its original key"
        );
        let status = format!("(get (get (get {transcript} 1) 3) 'status)");
        let mut watch = wire::request(&conn, Op::Watch, status.as_bytes()).await.unwrap();
        timeout(Duration::from_secs(8), async {
            loop {
                match wire::frame(&mut watch).await.unwrap() {
                    wire::Frame::Sample(sample) if sample == b"interrupted" => break,
                    wire::Frame::Sample(_) => (),
                    wire::Frame::Done(_) => panic!("status subscription closed"),
                }
            }
        }).await.expect("driver did not close the stranded response");
        assert_eq!(wire::once(&conn, Op::Query, format!("(get (get {transcript} 1) 0)").as_bytes()).await.unwrap(), stream_id);
        let history = wire::once(&conn, Op::Query, transcript.as_bytes()).await.unwrap();
        assert!(!std::str::from_utf8(&history).unwrap().contains("role assistant"));
        again.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    }).await;
}

// r[verify minds.tool]
// r[verify minds.tool-recovery]
// r[verify minds.history-authority]
#[tokio::test(flavor = "current_thread")]
async fn recovered_hand_results_settle_once_and_procedures_keep_their_native_operands() {
    LocalSet::new().run_until(timeout(Duration::from_secs(35), async {
        let state = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let hand = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&hand, addr).await.unwrap();
        let prompt = clave_lang::print(&clave_lang::Value::String(r#"(calls "(shell 1)" "(shell 2)" "(do (let ident ((fn (op) (fn (x) (op 0 x))) +)) (list ident protected))" "(ident 42)")"#.into()));
        let setup = format!(r#"(do (let clave/admin-keys '("{}") minds/default-model '(test tool none)
            shell (clave/external-mutation "{}" '("run")) protected {{item 3}}
            minds/AGENTS.md (fn (id) {prompt}) minds {{"mind000a" {{}}}})
            (lock protected item) true)"#, hand.id(), hand.id());
        wire::once(&conn, Op::Eval, setup.as_bytes()).await.unwrap();
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_clave-inference"));
        cmd.args(["--peer", &peer, "--state"]).arg(keys.path()).kill_on_drop(true).stdout(Stdio::null());
        let mut first = cmd.spawn().unwrap();
        let (mut reply, mut request) = timeout(Duration::from_secs(8), conn.accept_bi())
            .await.expect("first shell request").unwrap();
        let mut mode = [0];
        request.read_exact(&mut mode).await.unwrap();
        assert_eq!(BufReader::new(request).lines().next_line().await.unwrap().unwrap(), r#"(("run") (1))"#);
        reply.write_all(b"(volatile {output \"working\" exit-code ()})\n").await.unwrap();

        let record = r#"(get minds "mind000a")"#;
        let transcript = format!("(get {record} 'transcript)");
        let staged = format!("(len (get {record} 'tool-output '()))");
        let mut watch = wire::request(&conn, Op::Watch, staged.as_bytes()).await.unwrap();
        loop {
            match timeout(Duration::from_secs(8), wire::frame(&mut watch)).await.expect("tool output was not staged").unwrap() {
                wire::Frame::Sample(bytes) if bytes == b"2" => break,
                wire::Frame::Sample(_) => (),
                wire::Frame::Done(_) => panic!("staging watch closed"),
            }
        }
        let preview = format!("(get (peek (get minds/mind000a/tool-results (get (get {record} 'tool-output) 1))) 'output)");
        assert_eq!(wire::once(&conn, Op::Query, preview.as_bytes()).await.unwrap(), br#""working""#);
        first.kill().await.unwrap();
        let marker = format!(r#"(do (let minds (set minds "mind000a" (set {record} 'transcript
            (append {transcript} '("side0001" 1 sidebar {{}}))))) true)"#);
        wire::once(&conn, Op::Eval, marker.as_bytes()).await.unwrap();
        let mut restarted = cmd.spawn().unwrap();
        reply.write_all(b"(final {output \"done\" exit-code 0})\n").await.unwrap();
        reply.finish().unwrap();
        let (mut second, mut request) = timeout(Duration::from_secs(10), conn.accept_bi())
            .await.expect("second shell request after recovery").unwrap();
        request.read_exact(&mut mode).await.unwrap();
        assert_eq!(BufReader::new(request).lines().next_line().await.unwrap().unwrap(), r#"(("run") (2))"#);
        second.write_all(b"(error \"hand fault\")\n").await.unwrap();
        second.finish().unwrap();

        let results = format!("(filter (fn (e) (= (get e 2) 'tool_result)) {transcript})");
        let finished = format!("(if (= (len {results}) 4) (= (get-deep {transcript} '(-1 3 reason)) 'end_turn) false)");
        let mut ready = wire::request(&conn, Op::Watch, finished.as_bytes()).await.unwrap();
        loop {
            match timeout(Duration::from_secs(8), wire::frame(&mut ready)).await.expect("provider replay stalled").unwrap() {
                wire::Frame::Sample(v) if v == b"true" => break,
                wire::Frame::Sample(_) => (),
                wire::Frame::Done(_) => panic!("watch ended before provider replay"),
            }
        }
        let check = format!("(list {staged} (get-deep {results} '(0 3 output)) (type-of (get-deep {results} '(0 3 output)))
            (get-deep {results} '(1 3 status)) (get-deep {results} '(1 3 output))
            ((get-deep {results} '(2 3 output 0)) 21) (get-deep {results} '(2 3 output 1 item))
            (get-deep {results} '(3 3 output)) (get minds/mind000a/tool-results 'stage-index)
            (get minds/mind000a/tool-results 1 'absent))");
        assert_eq!(wire::once(&conn, Op::Query, check.as_bytes()).await.unwrap(),
            br#"(0 {exit-code 0 output "done"} map error "hand fault" 21 3 42 1 ())"#);
        let outsider = Endpoint::bind(presets::N0).await.unwrap();
        let connection = wire::connect(&outsider, kernel.addr()).await.unwrap();
        let denied = format!("(set-deep (get-deep {results} '(2 3 output)) '(1 item) 4)");
        assert!(wire::once(&connection, Op::Query, denied.as_bytes()).await.unwrap_err().contains("locked"));
        restarted.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    })).await.unwrap();
}
