//! The TUI's public Lisp hooks against a real streaming inferer.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Frame, Op},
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

// r[verify tui.composer]
// r[verify tui.tool-renderer]
// r[verify tui.messages]
// r[verify minds.stream-volatile]
#[tokio::test(flavor = "current_thread")]
async fn a_direct_chat_message_streams_and_settles_through_rendered_rows() {
    LocalSet::new()
        .run_until(timeout(Duration::from_secs(40), exchange()))
        .await
        .unwrap();
}

// r[verify tui.tool-renderer]
// r[verify tui.composer]
async fn exchange() {
    let state = tempfile::tempdir().unwrap();
    let keys = tempfile::tempdir().unwrap();
    let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path())
        .await
        .unwrap();
    let addr = kernel.addr();
    let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
    let client = Endpoint::bind(presets::N0).await.unwrap();
    let conn = wire::connect(&client, addr).await.unwrap();
    let init = format!(
        r#"(begin (let clave/admin-keys '("{}") minds/default-model '(test stream none)
      minds/AGENTS.md (fn (id) "hello")) true)"#,
        client.id()
    );
    wire::once(&conn, Op::Eval, init.as_bytes()).await.unwrap();
    let mut driver = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
        .arg("--peer")
        .arg(peer)
        .arg("--state")
        .arg(keys.path())
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut output = BufReader::new(driver.stdout.take().unwrap()).lines();
    assert_eq!(output.next_line().await.unwrap().as_deref(), Some("ready"));
    clave_tui_lib::lisp::install(&conn).await.unwrap();
    let mid = "tui01abc";
    let create = format!(r#"(begin (let minds (assoc minds "{mid}" {{}})) true)"#);
    wire::once(&conn, Op::Eval, create.as_bytes())
        .await
        .unwrap();
    assert!(output.next_line().await.unwrap().unwrap().starts_with(mid));
    let events = clave_tui_lib::actions::event_ids(mid);
    let tail = format!(r#"(get (last (get (get minds "{mid}") 'transcript)) 2)"#);
    let mut ended = wire::request(&conn, Op::Watch, tail.as_bytes())
        .await
        .unwrap();
    while let Frame::Sample(bytes) = wire::frame(&mut ended).await.unwrap() {
        if bytes == b"finish" {
            break;
        }
    }
    let words = "violet copper silver gold amber indigo";
    let send = clave_tui_lib::actions::send(mid, words);
    let sent = wire::once(&conn, Op::Eval, send.as_bytes()).await.unwrap();
    let Value::String(user_id) = read(std::str::from_utf8(&sent).unwrap()).unwrap() else {
        panic!("expected an event ID");
    };
    let mut ids = wire::request(&conn, Op::Watch, events.as_bytes())
        .await
        .unwrap();
    let stream = loop {
        let Frame::Sample(bytes) = wire::frame(&mut ids).await.unwrap() else {
            panic!("event list closed")
        };
        let Value::List(list) = read(std::str::from_utf8(&bytes).unwrap()).unwrap() else {
            panic!("expected IDs")
        };
        if let Some(at) = list
            .iter()
            .position(|id| id == &Value::String(user_id.clone()))
            && let Some(id) = list.get(at + 1)
        {
            break id.clone();
        }
    };
    let render = format!(r#"(tui/render-event "{mid}" {})"#, print(&stream));
    let mut row = wire::request(&conn, Op::Watch, render.as_bytes())
        .await
        .unwrap();
    let mut saw_live = false;
    loop {
        let Frame::Sample(bytes) = wire::frame(&mut row).await.unwrap() else {
            panic!("render watch closed")
        };
        let Value::List(sample) = read(std::str::from_utf8(&bytes).unwrap()).unwrap() else {
            panic!("expected a rendering")
        };
        if sample[0] == Value::sym("live") {
            assert_eq!(sample.get(3), Some(&Value::sym("markdown")));
        }
        let Value::String(text) = &sample[2] else {
            panic!("expected display text")
        };
        if sample[0] == Value::sym("final") {
            break;
        }
        assert_eq!(sample[0], Value::sym("live"));
        saw_live |= text.contains("violet");
    }
    assert!(saw_live, "no streamed text arrived before the final row");
    let mut ended = wire::request(&conn, Op::Watch, tail.as_bytes())
        .await
        .unwrap();
    loop {
        let Frame::Sample(bytes) = wire::frame(&mut ended).await.unwrap() else {
            panic!("tail watch closed")
        };
        if bytes == b"finish" {
            break;
        }
    }
    let all = wire::once(
        &conn,
        Op::Query,
        format!(r#"(get (get minds "{mid}") 'transcript)"#).as_bytes(),
    )
    .await
    .unwrap();
    let history = std::str::from_utf8(&all).unwrap();
    assert!(
        history.contains(&format!(r#"role user text "{words}""#)),
        "{history}"
    );
    assert!(
        history.contains(&format!(r#"role assistant text "{words}""#)),
        "{history}"
    );
    assert!(!history.contains("tool_call"), "{history}");
    // r[verify tui.history-replay]
    let first = wire::once(&conn, Op::Query, format!("(first {events})").as_bytes())
        .await
        .unwrap();
    let Value::String(first) = read(std::str::from_utf8(&first).unwrap()).unwrap() else {
        panic!("missing first ID")
    };
    let cut = clave_tui_lib::actions::change_history(mid, &first, "truncate", "");
    wire::once(&conn, Op::Eval, cut.as_bytes()).await.unwrap();
    assert_eq!(
        wire::once(&conn, Op::Query, events.as_bytes())
            .await
            .unwrap(),
        b"()"
    );
    wire::once(
        &conn,
        Op::Eval,
        clave_tui_lib::actions::send(mid, "fresh branch").as_bytes(),
    )
    .await
    .unwrap();
    let mut resumed = wire::request(&conn, Op::Watch, tail.as_bytes())
        .await
        .unwrap();
    while let Frame::Sample(kind) = wire::frame(&mut resumed).await.unwrap() {
        if kind == b"finish" {
            break;
        }
    }
    let final_history = wire::once(
        &conn,
        Op::Query,
        format!(r#"(tui/transcript "{mid}")"#).as_bytes(),
    )
    .await
    .unwrap();
    assert!(
        std::str::from_utf8(&final_history)
            .unwrap()
            .contains(r#"role assistant text "fresh branch""#)
    );
    driver.kill().await.unwrap();
    kernel.shutdown().await.unwrap();
}
