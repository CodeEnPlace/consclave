//! Userspace mail and terminal hooks through the real inferer, kernel and transcript.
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

// r[verify minds.mailbox]
// r[verify minds.synthetic-tool]
// r[verify minds.terminal]
#[tokio::test(flavor = "current_thread")]
async fn mail_sent_while_a_mind_is_busy_is_taken_in_order_and_its_body_stays_inert() {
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
            let seed = format!(
                r#"(begin (let clave/admin-keys '("{}")
            minds/default-model '(test stream none)
            mail/evidence "untouched"
            minds/AGENTS.md (fn (id) "one two three four five six")) true)"#,
                client.id()
            );
            wire::once(&conn, Op::Eval, seed.as_bytes()).await.unwrap();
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
            wire::once(
                &conn,
                Op::Eval,
                br#"(begin (let minds (assoc minds "q4m8r2tz" {})) true)"#,
            )
            .await
            .unwrap();
            assert_eq!(
                timeout(Duration::from_secs(12), lines.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("q4m8r2tz minds/q4m8r2tz/invocation")
            );
            let mut live = wire::request(&conn, Op::Watch, b"(clave/is-volatile minds)")
                .await
                .unwrap();
            timeout(Duration::from_secs(12), async {
                while let wire::Frame::Sample(value) = wire::frame(&mut live).await.unwrap() {
                    if value == b"true" {
                        return;
                    }
                }
                panic!("stream subscription closed before startup inference");
            })
            .await
            .expect("startup inference never streamed");
            wire::once(
                &conn,
                Op::Eval,
                br#"(begin
            (mail/send "q4m8r2tz" "ma11c3k9" '(let mail/evidence "executed-one"))
            (mail/send "q4m8r2tz" "mb27d5p4" '(let mail/evidence "executed-two")) true)"#,
            )
            .await
            .unwrap();
            let transcript = r#"(get (get minds "q4m8r2tz") 'transcript)"#;
            let mut history = wire::request(&conn, Op::Watch, transcript.as_bytes())
                .await
                .unwrap();
            let settled = timeout(Duration::from_secs(25), async {
                while let wire::Frame::Sample(bytes) = wire::frame(&mut history).await.unwrap() {
                    let history = String::from_utf8(bytes).unwrap();
                    if history.contains("executed-one")
                        && history.contains("executed-two")
                        && history.matches(" finish ").count() >= 3
                    {
                        return history;
                    }
                }
                panic!("transcript subscription closed");
            })
            .await
            .expect("both messages were not delivered to the mind");
            assert!(
                settled.find("executed-one") < settled.find("executed-two"),
                "the mailbox is not FIFO: {settled}"
            );
            assert!(
                settled.contains("ma11c3k9") && settled.contains("mb27d5p4"),
                "message IDs are not recorded: {settled}"
            );
            assert!(
                settled.contains("origin terminal"),
                "the take was not a terminal-origin synthetic call: {settled}"
            );
            assert!(
                settled.contains("mail/take"),
                "no take was scheduled: {settled}"
            );
            assert!(
                settled.contains("role assistant"),
                "the take did not continue into ordinary inference: {settled}"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"mail/evidence")
                    .await
                    .unwrap(),
                br#""untouched""#,
                "a message body was evaluated instead of being delivered as data"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(keys minds)").await.unwrap(),
                br#"("q4m8r2tz")"#,
                "mail delivery registered a mind"
            );
            inferer.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify minds.hook-authority]
// r[verify minds.terminal]
#[tokio::test(flavor = "current_thread")]
async fn a_custom_terminal_hook_mutates_under_the_mind_key_and_settles_without_looping() {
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
            // The hook takes a lock so its authority is observable, and appends so repeated firing would show as
            // growth. It returns nothing a caller could act on; r[minds.terminal] ignores its value.
            let seed = format!(
                r#"(begin (let clave/admin-keys '("{}")
            minds/default-model '(test echo none)
            minds/AGENTS.md (fn (id) "hello")
            terminal/log '()
            terminal/evidence "held"
            terminal/signal 0
            minds/wake (fn (id) terminal/signal)
            minds {{"q4m8r2tz" {{}}}}
            minds/on-terminal (macro (id) `(begin
                (let terminal/log (append terminal/log ,id))
                (lock terminal/evidence)
                'ignored))) true)"#,
                client.id()
            );
            wire::once(&conn, Op::Eval, seed.as_bytes()).await.unwrap();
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
            timeout(Duration::from_secs(12), async {
                assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("ready"));
                assert_eq!(
                    lines.next_line().await.unwrap().as_deref(),
                    Some("q4m8r2tz minds/q4m8r2tz/invocation")
                );
            })
            .await
            .unwrap();
            let sender = Endpoint::bind(presets::N0).await.unwrap();
            let sender_conn = wire::connect(&sender, kernel.addr()).await.unwrap();
            for name in ["minds/on-terminal", "minds/wake", "mail/take", "mail/call"] {
                let edit = format!("(let {name} (fn (id) false))");
                assert!(
                    wire::once(&sender_conn, Op::Eval, edit.as_bytes())
                        .await
                        .unwrap_err()
                        .contains("locked")
                );
            }
            wire::once(
                &sender_conn,
                Op::Eval,
                br#"(begin
                (mail/send "q4m8r2tz" "samepost" false)
                (mail/send "q4m8r2tz" "samepost" 'changed)
                (mail/send "q4m8r2tz" "lastpost" "next")
                true)"#,
            )
            .await
            .unwrap();
            assert!(
                wire::once(
                    &sender_conn,
                    Op::Eval,
                    br#"(mail/take "q4m8r2tz" "samepost")"#
                )
                .await
                .unwrap_err()
                .contains("locked")
            );
            for _ in 0..2 {
                assert_eq!(
                    wire::once(&conn, Op::Eval, br#"(mail/take "q4m8r2tz" "samepost")"#)
                        .await
                        .unwrap(),
                    b"false"
                );
            }
            assert_eq!(
                wire::once(&conn, Op::Query, br#"(mail/head "q4m8r2tz")"#)
                    .await
                    .unwrap(),
                br#""lastpost""#
            );
            let mut log = wire::request(&conn, Op::Watch, b"terminal/log")
                .await
                .unwrap();
            timeout(Duration::from_secs(20), async {
                while let wire::Frame::Sample(bytes) = wire::frame(&mut log).await.unwrap() {
                    let sample = String::from_utf8(bytes).unwrap();
                    if sample != "()" {
                        return sample;
                    }
                }
                panic!("hook subscription closed");
            })
            .await
            .expect("the terminal hook never ran for an idle mind with no mail");
            let key = wire::once(
                &conn,
                Op::Query,
                br#"(get (get minds "q4m8r2tz") 'endpoint)"#,
            )
            .await
            .unwrap();
            let key = String::from_utf8(key).unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(clave/locked-by terminal/evidence)")
                    .await
                    .unwrap(),
                key.as_bytes(),
                "the hook did not mutate under the mind's own key"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"terminal/log").await.unwrap(),
                br#"("q4m8r2tz")"#,
                "the hook did not receive the mind ID"
            );
            // A hook that mutates must not re-enter its own terminal point. One further firing is only allowed
            // after the wake value changes.
            assert!(
                timeout(Duration::from_millis(450), async {
                    while let wire::Frame::Sample(bytes) = wire::frame(&mut log).await.unwrap() {
                        if String::from_utf8(bytes)
                            .unwrap()
                            .matches("q4m8r2tz")
                            .count()
                            > 1
                        {
                            return;
                        }
                    }
                    panic!("hook subscription closed");
                })
                .await
                .is_err(),
                "the hook looped on its own mutation"
            );
            wire::once(&conn, Op::Eval, b"(begin (let terminal/signal 1) true)")
                .await
                .unwrap();
            timeout(Duration::from_secs(10), async {
                while let wire::Frame::Sample(bytes) = wire::frame(&mut log).await.unwrap() {
                    if String::from_utf8(bytes)
                        .unwrap()
                        .matches("q4m8r2tz")
                        .count()
                        == 2
                    {
                        return;
                    }
                }
                panic!("hook subscription closed");
            })
            .await
            .expect("a change to minds/wake did not wake the idle mind");
            inferer.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}
