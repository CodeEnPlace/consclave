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
#[tokio::test(flavor = "current_thread")]
async fn initial_prompt_runs_lisp_as_the_mind_and_returns_the_answer_to_the_model() {
    LocalSet::new().run_until(async {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let address = kernel.addr();
        let peer = format!("{}@{}", address.id, address.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, address).await.unwrap();
        let admin = format!(r#"(begin (let clave/admin-keys '("{}")) true)"#, client.id());
        wire::once(&conn, Op::Eval, admin.as_bytes()).await.unwrap();
        wire::once(&conn, Op::Eval, br#"(begin
            (let minds/default-model '(test tool none)
                 minds/AGENTS.md (fn (id) "(begin (let inference/proof 41) (lock inference/proof) (+ inference/proof 1))"))
            (lock minds/default-model) true)"#).await.unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
            .arg("--peer").arg(peer).arg("--state").arg(dir.path()).arg("--identity").arg("mind.key")
            .env_remove("ANTHROPIC_API_KEY")
            .stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap();
        let id = ready.split_whitespace().next().unwrap();
        let mut proof = wire::request(&conn, Op::Watch, b"(clave/locked-by inference/proof)").await.unwrap();
        timeout(Duration::from_secs(10), async {
            while let wire::Frame::Sample(bytes) = wire::frame(&mut proof).await.unwrap() {
                if bytes != b"false" {
                    assert_eq!(bytes, format!(r#""{id}""#).into_bytes());
                    return;
                }
            }
            panic!("proof subscription closed");
        }).await.expect("initial prompt did not run its tool");
        let form = format!(r#"(get (get minds "{id}") 'transcript)"#);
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
        let update = format!(r#"(begin
            (let minds/ceilings (assoc minds/ceilings "{id}" '(test echo none)))
            (let minds (assoc minds "{id}" (assoc
                (assoc (get minds "{id}") 'model '(anthropic claude-opus-4-7 max))
                'transcript (append (get (get minds "{id}") 'transcript)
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
        let unavailable = format!(r#"(begin
            (let minds/ceilings (assoc minds/ceilings "{id}" '(anthropic claude-opus-4-7 max)))
            (let minds (assoc minds "{id}" (assoc (get minds "{id}") 'transcript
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
        let init = format!(r#"(begin (let clave/admin-keys '("{}") minds/default-model '(test stream none)
            minds/AGENTS.md (fn (id) "one two three four five six seven eight nine ten")) true)"#, client.id());
        wire::once(&conn, Op::Eval, init.as_bytes()).await.unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_clave-inference")).arg("--peer").arg(peer)
            .arg("--state").arg(state.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut ready = BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = timeout(Duration::from_secs(15), ready.next_line()).await.unwrap().unwrap().unwrap();
        let mind = ready.split_whitespace().next().unwrap();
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
        let add = format!(r#"(begin (let minds (assoc minds "{mind}" (assoc {record} 'transcript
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
        wire::once(&conn, Op::Eval, br#"(begin (let minds/default-model '(test stream none)
            minds/AGENTS.md (fn (id) "one two three four five six seven eight nine ten eleven twelve")) true)"#).await.unwrap();
        let mut first = Command::new(env!("CARGO_BIN_EXE_clave-inference")).arg("--peer").arg(peer)
            .arg("--state").arg(state.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut ready = BufReader::new(first.stdout.take().unwrap()).lines();
        let ready = timeout(Duration::from_secs(15), ready.next_line()).await.unwrap().unwrap().unwrap();
        let mind = ready.split_whitespace().next().unwrap();
        let transcript = format!(r#"(get (get minds "{mind}") 'transcript)"#);
        let mut live = wire::request(&conn, Op::Watch, b"(clave/is-volatile minds)").await.unwrap();
        timeout(Duration::from_secs(6), async {
            loop {
                match wire::frame(&mut live).await.unwrap() {
                    wire::Frame::Sample(sample) if sample == b"true" => break,
                    wire::Frame::Sample(_) => (),
                    wire::Frame::Done(_) => panic!("liveness subscription closed"),
                }
            }
        }).await.expect("response never became live");
        let stream_id = wire::once(&conn, Op::Query, format!("(first (last {transcript}))").as_bytes()).await.unwrap();
        first.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), directory.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let conn = wire::connect(&client, addr).await.unwrap();
        let mut again = Command::new(env!("CARGO_BIN_EXE_clave-inference")).arg("--peer").arg(peer)
            .arg("--state").arg(state.path()).stdout(Stdio::piped()).kill_on_drop(true).spawn().unwrap();
        let mut lines = BufReader::new(again.stdout.take().unwrap()).lines();
        assert_eq!(timeout(Duration::from_secs(15), lines.next_line()).await.unwrap().unwrap().unwrap(), ready);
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
        assert_eq!(wire::once(&conn, Op::Query, format!("(first (get {transcript} 1))").as_bytes()).await.unwrap(), stream_id);
        let history = wire::once(&conn, Op::Query, transcript.as_bytes()).await.unwrap();
        assert!(!std::str::from_utf8(&history).unwrap().contains("role assistant"));
        again.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    }).await;
}
