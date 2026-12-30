//! Rewriting a mind's history against a real kernel: what a change does, and the far longer list of what it
//! refuses to do. Every test submits the terminal forms over an authenticated iroh connection, because the lock on a
//! mind's record is the thing that decides whether a terminal may write at all.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use clave_lang::{Value, print, read};
use clave_tui_lib::{actions, lisp};
use iroh::{Endpoint, endpoint::presets};
use tokio::{sync::mpsc, task::LocalSet};

/// A settled conversation: a prompt, a question, an answer that called a tool, the call, its result and the
/// closing answer. Nothing here is live, so every entry is inert quoted data.
// r[verify tui.history-edit]
const SEED: &str = r#"(do (let minds (set minds "aaaaaaaa" (set (set {} 'label "Scribe") 'transcript '(
  ("e1" 1 startup {system "policy" context ""})
  ("e2" 2 statement {role user text "add two numbers"})
  ("e3" 3 statement {role assistant text "calling out" request_id "r1"})
  ("e4" 4 tool_call {tool "clave" status running source "(+ 1 2)" request_id "r1"})
  ("e5" 5 tool_result {call_id "e4" request_id "r1" status ok output 3})
  ("e6" 6 statement {role assistant text "three" request_id "r1"})
)))) 'ok)"#;

/// The same conversation with its tool result missing: the call was claimed and never answered.
// r[verify tui.history-edit]
const CLAIMED: &str = r#"(do (let minds (set minds "aaaaaaaa" (set (get minds "aaaaaaaa") 'transcript '(
  ("e1" 1 startup {system "policy" context ""})
  ("e2" 2 statement {role user text "add two numbers"})
  ("e4" 4 tool_call {tool "clave" status running source "(+ 1 2)" request_id "r1"})
)))) 'ok)"#;

/// The text of a settled query reply.
// r[verify tui.history-edit]
fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

// r[verify tui.history-edit]
// r[verify tui.history-fork]
#[tokio::test(flavor = "current_thread")]
async fn an_edit_keeps_later_events_and_the_backup_holds_the_previous_transcript() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            wire::once(
                &conn, Op::Eval,
                br#"(do (let payload {answer 42}) (lock payload answer)
                    (let original (fn () 42) minds (set-deep minds '("aaaaaaaa" transcript 4 3 output) (list original payload))) true)"#,
            ).await.unwrap();
            wire::once(&conn, Op::Eval, br#"(do (let before-edit (get-deep minds '("aaaaaaaa" transcript))) true)"#)
                .await.unwrap();

            // The editor opens the stored text, not the rendered row.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, actions::edit_text("aaaaaaaa", "e2").as_bytes())
                        .await
                        .unwrap()
                ),
                r#""add two numbers""#
            );

            let answer = text(
                wire::once(
                    &conn,
                    Op::Eval,
                    actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
                )
                .await
                .unwrap(),
            );
            let Ok(Value::List(parsed)) = read(&answer) else {
                panic!("expected (backup event), found {answer}")
            };
            let parsed: Vec<Value> = parsed.into_iter().collect();
            let [Value::String(backup), Value::String(event)] = &parsed[..] else {
                panic!("expected two identifiers, found {answer}")
            };

            // The changed text takes a fresh ID in the position the old entry held, and every later event
            // survives untouched.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                        .await
                        .unwrap()
                ),
                format!(r#"("e1" "{event}" "e3" "e4" "e5" "e6")"#)
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        format!(r#"(tui/render-event "aaaaaaaa" "{event}")"#).as_bytes()
                    )
                    .await
                    .unwrap()
                ),
                r#"(final magenta "add three numbers" markdown)"#
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        actions::edit_text("aaaaaaaa", event).as_bytes()
                    )
                    .await
                    .unwrap()
                ),
                r#""add three numbers""#
            );
            // Only the identifier and the text change: the entry keeps when it was said and who said it.
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(rest (get (get (get minds "aaaaaaaa") 'transcript) 1))"#
                    )
                    .await
                    .unwrap()
                ),
                r#"(2 statement {role user text "add three numbers"})"#
            );

            // The mind's pointer names the backup, and the backup holds exactly the transcript that was there
            // before the change, with no preceding fork.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, br#"(get (get minds "aaaaaaaa") 'forked-from)"#)
                        .await
                        .unwrap()
                ),
                print(&Value::String(backup.to_string()))
            );
            let saved = format!(r#"(get (get (get minds "aaaaaaaa") 'archive) "{backup}")"#);
            for record in [r#"(get minds "aaaaaaaa")"#, &saved] {
                let output = format!("(get-deep {record} '(transcript 4 3 output))");
                assert_eq!(
                    wire::once(&conn, Op::Query, format!("(= {output} (list original payload))").as_bytes()).await.unwrap(),
                    b"true"
                );
            }
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, format!("(= before-edit (get {saved} 'transcript))").as_bytes())
                        .await
                        .unwrap()
                ),
                "true"
            );
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, format!("(get {saved} 'forked-from)").as_bytes())
                        .await
                        .unwrap()
                ),
                "false"
            );
            // The first branch had neither boundary field, so its backup records that it had none.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, format!("(get {saved} 'fork-tail)").as_bytes())
                        .await
                        .unwrap()
                ),
                "false"
            );
            // The retained entries now stop at the last of them, and the prompts stay reachable for replay.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, br#"(get (get minds "aaaaaaaa") 'fork-tail)"#)
                        .await
                        .unwrap()
                ),
                r#""e6""#
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(get (get (get minds "aaaaaaaa") 'fork-startup) 0)"#
                    )
                    .await
                    .unwrap()
                ),
                r#""e1""#
            );

            // A second change chains onto the first: the new backup carries the pointer it replaced.
            let answer = text(
                wire::once(
                    &conn,
                    Op::Eval,
                    actions::change_history("aaaaaaaa", "e6", "delete", "").as_bytes(),
                )
                .await
                .unwrap(),
            );
            let Ok(Value::List(second)) = read(&answer) else {
                panic!("expected (backup event), found {answer}")
            };
            let second: Vec<Value> = second.into_iter().collect();
            let [Value::String(next), Value::Symbol(none)] = &second[..] else {
                panic!("a deletion makes no event, found {answer}")
            };
            assert_eq!(none, "false");
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                        .await
                        .unwrap()
                ),
                format!(r#"("e1" "{event}" "e3" "e4" "e5")"#)
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        format!(
                            r#"(get (get (get (get minds "aaaaaaaa") 'archive) "{next}") 'forked-from)"#
                        )
                        .as_bytes()
                    )
                    .await
                    .unwrap()
                ),
                print(&Value::String(backup.to_string())),
                "each backup retains the preceding pointer"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.history-edit]
#[tokio::test(flavor = "current_thread")]
async fn a_truncation_removes_the_focused_event_through_the_tail() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            // The cut takes the assistant answer, its tool call and the result with it: the call and its
            // result leave together, so what remains is still a conversation the driver can replay.
            wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e3", "truncate", "").as_bytes(),
            )
            .await
            .unwrap();
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                        .await
                        .unwrap()
                ),
                r#"("e1" "e2")"#
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.history-edit]
// r[verify tui.history-fork]
#[tokio::test(flavor = "current_thread")]
async fn a_refused_change_leaves_the_transcript_and_the_fork_pointer_alone() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            let before = text(
                wire::once(
                    &conn,
                    Op::Query,
                    br#"(get (get minds "aaaaaaaa") 'transcript)"#,
                )
                .await
                .unwrap(),
            );
            for (form, reason) in [
                // An event ID the operator could see but the transcript no longer holds.
                (
                    actions::change_history("aaaaaaaa", "gone", "edit", "x"),
                    "tui/history-unknown-event",
                ),
                (
                    actions::change_history("bbbbbbbb", "e2", "edit", "x"),
                    "tui/history-unknown-mind",
                ),
                // Only a user or assistant statement is editable; a tool call is the provider's record.
                (
                    actions::change_history("aaaaaaaa", "e4", "edit", "x"),
                    "tui/history-not-a-statement",
                ),
                (
                    actions::change_history("aaaaaaaa", "e4", "delete", ""),
                    "tui/history-not-a-statement",
                ),
                (
                    actions::change_history("aaaaaaaa", "e1", "delete", ""),
                    "tui/history-not-a-statement",
                ),
                (
                    actions::change_history("aaaaaaaa", "e2", "reword", "x"),
                    "tui/history-unknown-action",
                ),
            ] {
                let outcome = wire::once(&conn, Op::Eval, form.as_bytes()).await;
                assert!(
                    outcome.as_ref().err().is_some_and(|e| e.contains(reason)),
                    "{form} gave {outcome:?}"
                );
            }
            // A read-only subscription cannot rewrite anybody's history.
            assert!(
                wire::once(
                    &conn,
                    Op::Query,
                    actions::change_history("aaaaaaaa", "e2", "edit", "x").as_bytes()
                )
                .await
                .is_err()
            );
            // Reading an unknown or unreadable event is a fault too, not an empty string.
            for form in [
                actions::edit_text("aaaaaaaa", "gone"),
                actions::edit_text("aaaaaaaa", "e4"),
            ] {
                assert!(
                    wire::once(&conn, Op::Query, form.as_bytes()).await.is_err(),
                    "{form}"
                );
            }
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(get (get minds "aaaaaaaa") 'transcript)"#
                    )
                    .await
                    .unwrap()
                ),
                before
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(get (get minds "aaaaaaaa") 'forked-from false)"#
                    )
                    .await
                    .unwrap()
                ),
                "false",
                "a refused change saves no backup"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.history-replay]
#[tokio::test(flavor = "current_thread")]
async fn a_cut_may_leave_an_unmatched_call_or_nothing_at_all() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            // Cutting at the result leaves its call behind. Nothing here settles or rewrites that call: a
            // retained call is left exactly as the mind recorded it, and whether it may run again is the
            // inference layer's rule.
            wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e5", "truncate", "").as_bytes(),
            )
            .await
            .unwrap();
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                        .await
                        .unwrap()
                ),
                r#"("e1" "e2" "e3" "e4")"#
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(get (get (get (get minds "aaaaaaaa") 'transcript) -1) 3)"#
                    )
                    .await
                    .unwrap()
                ),
                r#"{request_id "r1" source "(+ 1 2)" status running tool "clave"}"#,
                "the retained call keeps the status the mind gave it"
            );
            // Cutting at the prompt empties the transcript, which r[tui.history-replay] permits: the next
            // user statement starts again from the mind's own prompts.
            wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e1", "truncate", "").as_bytes(),
            )
            .await
            .unwrap();
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                        .await
                        .unwrap()
                ),
                "()"
            );
            // An emptied branch keeps no tail, and the prompts the cut removed stay reachable through
            // 'fork-startup so the next statement can start from them again.
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(get (get minds "aaaaaaaa") 'fork-tail)"#
                    )
                    .await
                    .unwrap()
                ),
                "false"
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        br#"(get (get minds "aaaaaaaa") 'fork-startup)"#
                    )
                    .await
                    .unwrap()
                ),
                r#"("e1" 1 startup {context "" system "policy"})"#
            );
            // Both prior transcripts are retained, newest pointer first, and each backup carries the boundary
            // it was taken under: restoring one restores the replay rules it was written with.
            let pointer = text(
                wire::once(
                    &conn,
                    Op::Query,
                    br#"(get (get minds "aaaaaaaa") 'forked-from)"#,
                )
                .await
                .unwrap(),
            );
            let saved = format!(r#"(get (get (get minds "aaaaaaaa") 'archive) {pointer})"#);
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        format!("(map (fn (entry) (get entry 0)) (get {saved} 'transcript))")
                            .as_bytes()
                    )
                    .await
                    .unwrap()
                ),
                r#"("e1" "e2" "e3" "e4")"#
            );
            assert_eq!(
                text(
                    wire::once(
                        &conn,
                        Op::Query,
                        format!("(get {saved} 'fork-tail)").as_bytes()
                    )
                    .await
                    .unwrap()
                ),
                r#""e4""#,
                "the backup remembers where the branch it replaced stopped"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.history-edit]
// r[verify tui.history-replay]
#[tokio::test(flavor = "current_thread")]
async fn a_call_still_waiting_for_its_result_blocks_a_change_unless_it_is_retained_history() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            wire::once(&conn, Op::Eval, CLAIMED.as_bytes()).await.unwrap();
            // The runner is still holding this call. Rewriting underneath it would race it for the same
            // transcript, so the operator halts the mind and waits for the result instead.
            let outcome = wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
            )
            .await;
            assert!(
                outcome
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.contains("tui/history-tool-outstanding")),
                "{outcome:?}"
            );
            // The same unanswered call below an earlier cut's boundary is retained history, which
            // r[tui.history-replay] never runs again, so it blocks nothing.
            wire::once(
                &conn,
                Op::Eval,
                br#"(do (let minds (set minds "aaaaaaaa" (set (get minds "aaaaaaaa") 'fork-tail "e4"))) 'ok)"#,
            )
            .await
            .unwrap();
            wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
            )
            .await
            .unwrap();
            // The change moves the boundary to the entry its own transcript now ends with.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, br#"(get (get minds "aaaaaaaa") 'fork-tail)"#)
                        .await
                        .unwrap()
                ),
                r#""e4""#
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.history-edit]
#[tokio::test(flavor = "current_thread")]
async fn a_live_inference_blocks_a_change_without_disturbing_its_stream() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            // The mind publishes its own provisional content, exactly as the inference driver does.
            let provider = Endpoint::bind(presets::N0).await.unwrap();
            let mind = &conn;
            let service_link = wire::register_provider(&provider, kernel.addr()).await.unwrap();
            let (tx, mut incoming) = mpsc::channel(4);
            tokio::spawn(wire::accept_streams(service_link, tx));
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            let service = tokio::task::spawn_local(async move {
                let mut request = incoming.recv().await.unwrap();
                wire::sample(&mut request.reply, br#"{(text 0) "work"}"#)
                    .await
                    .unwrap();
                request
            });
            let entry = format!(
                r#"(do (let minds (set minds "aaaaaaaa" (set (get minds "aaaaaaaa") 'transcript (append (get (get minds "aaaaaaaa") 'transcript) (list "e7" 7 'stream (set (set (set {{}} 'request_id "r2") 'status 'active) 'parts ((clave/external-mutation "{}") "r2"))))))) 'ok)"#,
                provider.id()
            );
            wire::once(mind, Op::Eval, entry.as_bytes()).await.unwrap();
            let mut request = service.await.unwrap();

            // The guard reads the entry's status without reading its parts, so refusing a change never
            // resamples the provider call.
            let outcome = wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
            )
            .await;
            assert!(
                outcome
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.contains("tui/history-mind-is-inferring")),
                "{outcome:?}"
            );
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, br#"(tui/render-event "aaaaaaaa" "e7")"#)
                        .await
                        .unwrap()
                ),
                r#"(live blue "work" markdown)"#,
                "the live row still answers after the refusal"
            );
            wire::finish(&mut request.reply, Ok(br#"{(text 0) "work"}"#.to_vec()))
                .await
                .unwrap();

            // The driver's own marker refuses a change on its own, for a record written before the stream
            // entry carried a status at all.
            wire::once(&conn, Op::Eval, SEED.as_bytes()).await.unwrap();
            wire::once(
                &conn,
                Op::Eval,
                br#"(do (let minds (set minds "aaaaaaaa" (set (get minds "aaaaaaaa") 'active-index 5))) 'ok)"#,
            )
            .await
            .unwrap();
            let outcome = wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
            )
            .await;
            assert!(
                outcome
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.contains("tui/history-mind-is-inferring")),
                "{outcome:?}"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.history-edit]
// r[verify tui.history-fork]
#[tokio::test(flavor = "current_thread")]
async fn only_an_admin_terminal_may_rewrite_a_mind_s_own_record() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            // A separate authenticated endpoint stands in for the mind: it writes its own record and takes
            // the lock on it, exactly as r[minds.history-authority] requires.
            let owner = Endpoint::bind(presets::N0).await.unwrap();
            let mind = wire::connect(&owner, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&mind, Op::Eval, SEED.as_bytes()).await.unwrap();
            wire::once(&mind, Op::Eval, br#"(do (lock minds "aaaaaaaa") 'ok)"#)
                .await
                .unwrap();

            let outcome = wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
            )
            .await;
            assert!(
                outcome
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.contains("key locked by")),
                "an ordinary terminal cannot rewrite a mind's history: {outcome:?}"
            );

            // The operator's own key, registered as an admin, is what r[minds.history-authority] allows.
            let admin = format!(
                "(do (let clave/admin-keys (list {})) 'ok)",
                print(&Value::String(client.id().to_string()))
            );
            wire::once(&conn, Op::Eval, admin.as_bytes()).await.unwrap();
            wire::once(
                &conn,
                Op::Eval,
                actions::change_history("aaaaaaaa", "e2", "edit", "add three numbers").as_bytes(),
            )
            .await
            .unwrap();
            // The record keeps its owner's lock across the rewrite.
            assert_eq!(
                text(
                    wire::once(&conn, Op::Query, br#"(clave/locked-by minds "aaaaaaaa")"#)
                        .await
                        .unwrap()
                ),
                print(&Value::String(owner.id().to_string()))
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}
