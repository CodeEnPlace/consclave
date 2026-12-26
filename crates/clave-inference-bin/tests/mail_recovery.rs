//! Recovery from the durable boundary between executing a synthetic call and publishing its tool result.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use clave_lang::{Value, print, read};
use iroh::{Endpoint, endpoint::presets};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    task::LocalSet,
    time::timeout,
};

// r[verify minds.tool-recovery]
// r[verify minds.synthetic-tool]
// r[verify minds.mailbox]
#[tokio::test(flavor = "current_thread")]
async fn claimed_mail_recovers_its_receipt_and_other_claimed_effects_are_not_repeated() {
    LocalSet::new().run_until(recover_claimed_calls()).await;
}

// r[verify minds.tool-recovery]
async fn recover_claimed_calls() {
    let store = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path())
        .await
        .unwrap();
    let addr = kernel.addr();
    let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
    let client = Endpoint::bind(presets::N0).await.unwrap();
    let conn = wire::connect(&client, addr).await.unwrap();
    let form = format!(
        r#"(begin (let clave/admin-keys '("{}") minds/AGENTS.md (fn (id) "online")
            minds/on-terminal (fn (id) false) minds {{"b6f9a3ec" {{}}}}) true)"#,
        client.id()
    );
    wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_clave-inference"));
    cmd.args(["--peer", &peer, "--state"])
        .arg(keys.path())
        .stdout(Stdio::piped())
        .kill_on_drop(true);
    let mut first = cmd.spawn().unwrap();
    let mut lines = BufReader::new(first.stdout.take().unwrap()).lines();
    timeout(Duration::from_secs(15), async {
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("ready"));
        assert!(
            lines
                .next_line()
                .await
                .unwrap()
                .unwrap()
                .starts_with("b6f9a3ec ")
        );
    })
    .await
    .unwrap();
    let record = r#"(get minds "b6f9a3ec")"#;
    let transcript = format!("(get {record} 'transcript)");
    let mut h = wire::request(&conn, Op::Watch, transcript.as_bytes())
        .await
        .unwrap();
    let initial = timeout(Duration::from_secs(12), async {
        while let wire::Frame::Sample(bytes) = wire::frame(&mut h).await.unwrap() {
            let s = std::str::from_utf8(&bytes).unwrap();
            if s.contains("reason stop") || (s.contains("role assistant") && s.contains(" finish "))
            {
                return s.to_owned();
            }
        }
        panic!("mind never settled");
    })
    .await
    .unwrap();
    first.kill().await.unwrap();
    let Value::List(mut entries) = read(&initial).unwrap() else {
        panic!()
    };
    entries.push_back(read(r#"("call001a" 100 tool_call {request_id "call001a" origin terminal tool "clave" retry-safe true status running source "(mail/take \"b6f9a3ec\" \"post001a\")"})"#).unwrap());
    let save = format!(
        r#"(begin
            (mail/send "b6f9a3ec" "post001a" "first")
            (mail/send "b6f9a3ec" "post001b" "next")
            (mail/take "b6f9a3ec" "post001a")
            (let minds (assoc minds "b6f9a3ec" (assoc {record} 'transcript '{}))) true)"#,
        print(&Value::List(entries))
    );
    wire::once(&conn, Op::Eval, save.as_bytes()).await.unwrap();
    let mut again = cmd.spawn().unwrap();
    let mut watch = wire::request(&conn, Op::Watch, transcript.as_bytes())
        .await
        .unwrap();
    timeout(Duration::from_secs(15), async {
        while let wire::Frame::Sample(bytes) = wire::frame(&mut watch).await.unwrap() {
            let s = std::str::from_utf8(&bytes).unwrap();
            if s.contains(r#"output "\"first\"" request_id "call001a" status ok"#)
                && s.matches(" finish ").count() >= 2
            {
                return;
            }
        }
        panic!("receipt was not recovered");
    })
    .await
    .unwrap();
    assert_eq!(
        wire::once(&conn, Op::Query, br#"(mail/head "b6f9a3ec")"#)
            .await
            .unwrap(),
        br#""post001b""#
    );
    let unsafe_call = format!(
        r#"(begin (let minds (assoc minds "b6f9a3ec" (assoc {record} 'transcript
            (append {transcript} '("call001b" 101 tool_call {{request_id "call001b" origin terminal tool "clave" status running source "(let unexpected true)"}}))))) true)"#
    );
    wire::once(&conn, Op::Eval, unsafe_call.as_bytes())
        .await
        .unwrap();
    timeout(Duration::from_secs(12),async {
            while let wire::Frame::Sample(bytes)=wire::frame(&mut watch).await.unwrap() {
                if std::str::from_utf8(&bytes).unwrap().contains(r#"output "tool execution interrupted; outcome unknown" request_id "call001b" status error"#) {return}
            }
            panic!("unmarked call did not settle");
        }).await.unwrap();
    assert_eq!(
        wire::once(&conn, Op::Query, b"(clave/is-plain unexpected)")
            .await
            .unwrap(),
        b"false"
    );
    again.kill().await.unwrap();
    kernel.shutdown().await.unwrap();
}
