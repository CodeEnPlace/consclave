//! The terminal's hooks against a real kernel: install them, then read a real transcript through them.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Frame, Op},
};
use clave_tui_lib::{actions, lisp};
use iroh::{Endpoint, endpoint::presets};
use tokio::{sync::mpsc, task::LocalSet};

/// One mind whose transcript holds every kind of entry a reader can meet, as inert quoted data.
// r[verify tui.messages]
const TRANSCRIPT: &str = r#"(do (let minds (set minds "aaaaaaaa" (set (set {} 'label "Scribe") 'transcript '(
  ("entry001" 1 startup {system "policy" context ""})
  ("entry002" 2 statement {role user text "add two numbers"})
  ("entry003" 3 thinking {text "arithmetic"})
  ("entry004" 4 statement {role assistant text "calling out"})
  ("entry005" 5 tool_call {tool "clave" status queued source "(shell cmd)" request_id "request01"})
  ("entry007" 7 usage {input_tokens 10 request_id "request01"})
  ("entry008" 8 stream {request_id "request01" status complete parts {}})
  ("config01" 8 model_change {model (anthropic claude-sonnet-4-6 high)})
  ("entry009" 9 finish {reason provider_error detail "connection reset" request_id "request01"})
)))) 'ok)"#;

// r[verify tui.direct-actions]
// r[verify tui.new-mind]
#[tokio::test(flavor = "current_thread")]
async fn new_mind_registers_distinct_empty_records_and_preserves_existing_minds() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, TRANSCRIPT.as_bytes())
                .await
                .unwrap();
            for old in [
                "tui/reorder",
                "tui/new-mind",
                "tui/event-ids",
                "tui/send",
                "tui/halt",
                "tui/edit-text",
                "tui/change-history",
            ] {
                let err = wire::once(&conn, Op::Query, old.as_bytes())
                    .await
                    .unwrap_err();
                assert_eq!(err, format!("unbound symbol {old}"));
            }
            let mut ids = Vec::new();
            for _ in 0..2 {
                let bytes = wire::once(&conn, Op::Eval, actions::NEW_MIND.as_bytes())
                    .await
                    .unwrap();
                let clave_lang::Value::String(id) =
                    clave_lang::read(std::str::from_utf8(&bytes).unwrap()).unwrap()
                else {
                    panic!("expected mind ID")
                };
                assert!(
                    id.len() == 8
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                );
                assert_eq!(
                    wire::once(
                        &conn,
                        Op::Query,
                        format!(r#"(get minds "{id}")"#).as_bytes()
                    )
                    .await
                    .unwrap(),
                    b"{}"
                );
                ids.push(id);
            }
            assert_ne!(ids[0], ids[1]);
            assert_eq!(
                wire::once(&conn, Op::Query, br#"(tui/label "aaaaaaaa")"#)
                    .await
                    .unwrap(),
                br#""Scribe""#
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.transport]
#[tokio::test(flavor = "current_thread")]
async fn installing_the_hooks_twice_changes_nothing_and_never_replaces_a_definition() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            // Somebody's own presentation choice, made before the terminal ever connected.
            wire::once(
                &conn,
                Op::Eval,
                br#"(do (let tui/label (fn (mind) "mine")) 'ok)"#,
            )
            .await
            .unwrap();
            lisp::install(&conn).await.unwrap();
            lisp::install(&conn).await.unwrap();
            // The registry is seeded for a kernel that has never run an inference service.
            assert_eq!(
                wire::once(&conn, Op::Query, b"(tui/sidebar)")
                    .await
                    .unwrap(),
                b"((group \"minds\" \"Minds\" ()))"
            );
            wire::once(&conn, Op::Eval, TRANSCRIPT.as_bytes())
                .await
                .unwrap();
            // The override survives, and the sidebar reads it rather than the bundled definition.
            assert_eq!(
                wire::once(&conn, Op::Query, b"(tui/sidebar)")
                    .await
                    .unwrap(),
                b"((group \"minds\" \"Minds\" ((chat \"aaaaaaaa\" \"mine\"))))"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.sidebar]
// r[verify tui.messages]
// r[verify tui.inference-events]
// r[verify tui.tool-renderer]
#[tokio::test(flavor = "current_thread")]
async fn a_conversation_presents_every_row_and_a_tool_stays_live_until_its_result_exists() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, TRANSCRIPT.as_bytes())
                .await
                .unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(tui/sidebar)").await.unwrap(),
                b"((group \"minds\" \"Minds\" ((chat \"aaaaaaaa\" \"Scribe\"))))"
            );
            // IDs remain addressable even when the default renderer gives an entry no visible text.
            assert_eq!(
                wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                    .await
                    .unwrap(),
                br#"("entry001" "entry002" "entry003" "entry004" "entry005" "entry007" "entry008" "config01" "entry009")"#
            );
            for (id, expected) in [
                ("entry002", r#"(final magenta "add two numbers" markdown)"#),
                ("entry003", r#"(final ansi7 "Thinking: arithmetic")"#),
                ("config01", r#"(final yellow "Model: (anthropic claude-sonnet-4-6 high)")"#),
                ("entry004", r#"(final blue "calling out" markdown)"#),
                ("entry005", r#"(live yellow "(shell cmd)")"#),
                ("entry008", r#"(final blue "")"#),
                ("entry009", r#"(final red "provider_error: connection reset")"#),
            ] {
                let form = format!("(tui/render-event \"aaaaaaaa\" \"{id}\")");
                assert_eq!(
                    wire::once(&conn, Op::Query, form.as_bytes()).await.unwrap(),
                    expected.as_bytes(),
                    "{id}"
                );
            }
            // A watched row must resample: a claim recorded after the first sample cannot be served stale.
            let mut watch = wire::request(
                &conn,
                Op::Watch,
                b"(tui/render-event \"aaaaaaaa\" \"entry005\")",
            )
            .await
            .unwrap();
            let Frame::Sample(live) = wire::frame(&mut watch).await.unwrap() else {
                panic!("expected the queued call")
            };
            assert_eq!(live, br#"(live yellow "(shell cmd)")"#);
            wire::once(&conn, Op::Eval, br#"(do (let minds (set minds "aaaaaaaa" (set (get minds "aaaaaaaa") 'transcript (append (get (get minds "aaaaaaaa") 'transcript) '("entry006" 6 tool_result {call_id "entry005" request_id "request01" status ok output {exit-code 7 output "command failed"}}))))) 'ok)"#).await.unwrap();
            let Frame::Sample(settled) = wire::frame(&mut watch).await.unwrap() else {
                panic!("expected the completed call")
            };
            assert_eq!(settled, br#"(final red "(shell cmd)\ncommand failed")"#);
            // An unknown event is an explicit fault, not an empty row.
            assert!(
                wire::once(&conn, Op::Query, b"(tui/render-event \"aaaaaaaa\" \"absent01\")")
                    .await
                    .is_err()
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.hand-output]
#[tokio::test(flavor = "current_thread")]
async fn shell_results_use_exit_status_and_preview_decoded_lines() {
    LocalSet::new().run_until(async {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, kernel.addr()).await.unwrap();
        lisp::install(&conn).await.unwrap();
        for (code, output, color, expected) in [
            (0, "one\ntwo\nthree\nfour\nfive\n", "green", "ls\none\ntwo\nthree\nfour\nfive"),
            (1, "one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix\r\n", "red", "ls\none\ntwo\n...\nfive\nsix"),
            (124, "timeout", "red", "ls\ntimeout"),
            (0, "", "green", "ls"),
            (0, "one\n\n3\n4\n\n六", "green", "ls\none\n\n...\n\n六"),
        ] {
            let string = |text: &str| clave_lang::print(&clave_lang::Value::String(text.into()));
            let result = format!("{{exit-code {code} output {}}}", string(output));
            let fixture = format!(r#"(do (let minds {{"aaaaaaaa" {{transcript (("call" 0 tool_call {{source "ls"}}) ("result" 1 tool_result {{call_id "call" status ok output {result}}}))}}}}) true)"#);
            wire::once(&conn, Op::Eval, fixture.as_bytes()).await.unwrap();
            let row = wire::once(&conn, Op::Query, br#"(tui/render-event "aaaaaaaa" "call")"#).await.unwrap();
            assert_eq!(String::from_utf8(row).unwrap(), format!("(final {color} {})", string(expected)));
        }
        for (status, value, color, display) in [
            ("ok", "3", "green", "3"),
            ("ok", r#""3""#, "green", r#""3""#),
            ("ok", r#""""#, "green", r#""""#),
            ("ok", r#""{exit-code broken""#, "green", r#""{exit-code broken""#),
            ("ok", r#""{exit-code 7 output x}""#, "green", r#""{exit-code 7 output x}""#),
            ("ok", r#"{exit-code 1 output 0}"#, "green", "{exit-code 1 output 0}"),
            ("ok", "(a b)", "green", "(a b)"),
            ("error", r#""{exit-code broken""#, "red", "{exit-code broken"),
        ] {
            let fixture = format!(r#"(let minds {{"aaaaaaaa" {{transcript (("call" 0 tool_call {{source "ls"}}) ("result" 1 tool_result {{call_id "call" status {status} output {value}}}))}}}})"#);
            wire::once(&conn, Op::Eval, fixture.as_bytes()).await.unwrap();
            let row = wire::once(&conn, Op::Query, br#"(tui/render-event "aaaaaaaa" "call")"#).await.unwrap();
            let text = clave_lang::print(&clave_lang::Value::String(format!("ls\n{display}")));
            assert_eq!(String::from_utf8(row).unwrap(), format!("(final {color} {text})"));
        }
        kernel.shutdown().await.unwrap();
    }).await;
}

// r[verify tui.tool-renderer]
#[tokio::test(flavor = "current_thread")]
async fn an_active_stream_renders_the_provisional_text_its_external_invocation_publishes() {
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
            wire::once(&conn, Op::Eval, TRANSCRIPT.as_bytes())
                .await
                .unwrap();
            let service = tokio::task::spawn_local(async move {
                let mut request = incoming.recv().await.unwrap();
                assert_eq!(request.body, b"(\"request02\")");
                wire::sample(&mut request.reply, br#"{(thinking 0) "working"}"#)
                    .await
                    .unwrap();
                request
            });
            let entry = format!(
                r#"(do (let minds (set minds "aaaaaaaa" (set (get minds "aaaaaaaa") 'transcript (append (get (get minds "aaaaaaaa") 'transcript) (list "entry010" 10 'stream (set (set (set {{}} 'request_id "request02") 'status 'active) 'parts ((clave/external-mutation "{}") "request02"))))))) 'ok)"#,
                provider.id()
            );
            wire::once(mind, Op::Eval, entry.as_bytes()).await.unwrap();
            let mut request = service.await.unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(tui/render-event \"aaaaaaaa\" \"entry010\")")
                    .await
                    .unwrap(),
                br#"(live ansi7 "Thinking: working")"#
            );
            // Later words reach the row without the renderer being asked to forget anything.
            wire::sample(&mut request.reply, br#"{(text 0) "Hello" (tool_arguments 1) "{"}"#)
                .await
                .unwrap();
            let mut watch = wire::request(
                &conn,
                Op::Watch,
                b"(tui/render-event \"aaaaaaaa\" \"entry010\")",
            )
            .await
            .unwrap();
            let Frame::Sample(streaming) = wire::frame(&mut watch).await.unwrap() else {
                panic!("expected provisional content")
            };
            // Only the text channel is prose; tool arguments are not part of the answer.
            assert_eq!(streaming, br#"(live blue "Hello" markdown)"#);
            wire::finish(&mut request.reply, Ok(br#"{(text 0) "Hello"}"#.to_vec()))
                .await
                .unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify tui.composer]
// r[verify tui.inline-completion]
// r[verify tui.discovery]
#[tokio::test(flavor = "current_thread")]
async fn sending_appends_a_statement_and_completions_walk_the_expression_as_data() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            lisp::install(&conn).await.unwrap();
            wire::once(&conn, Op::Eval, TRANSCRIPT.as_bytes())
                .await
                .unwrap();
            let sent = wire::once(
                &conn,
                Op::Eval,
                actions::send("aaaaaaaa", "hello").as_bytes(),
            )
            .await
            .unwrap();
            let id = String::from_utf8(sent).unwrap();
            let id = id.trim_matches('"');
            assert_eq!(id.len(), 8, "{id}");
            // The row the composer just created is the last of the conversation and renders as a human one.
            let ids = wire::once(&conn, Op::Query, actions::event_ids("aaaaaaaa").as_bytes())
                .await
                .unwrap();
            assert!(
                String::from_utf8(ids)
                    .unwrap()
                    .ends_with(&format!("\"{id}\")")),
                "{id}"
            );
            let form = format!("(tui/render-event \"aaaaaaaa\" \"{id}\")");
            assert_eq!(
                wire::once(&conn, Op::Query, form.as_bytes()).await.unwrap(),
                br#"(final magenta "hello" markdown)"#
            );
            assert!(
                wire::once(
                    &conn,
                    Op::Eval,
                    actions::send("bbbbbbbb", "hello").as_bytes()
                )
                .await
                .is_err()
            );
            assert!(
                wire::once(&conn, Op::Query, actions::send("aaaaaaaa", "no").as_bytes())
                    .await
                    .is_err()
            );

            for (form, expected) in [
                // Depth-first: let, x, then the head of the nested call.
                (
                    r#"(tui/inline-sexp-helper-completions '(let x (tui/sideb)) 2)"#,
                    "((tui/sidebar))",
                ),
                // Quote shorthand counts its expanded head, so the quoted symbol is third, not second.
                (
                    r#"(tui/inline-sexp-helper-completions '(minds 'tui/render-ev) 2)"#,
                    "((tui/render-event))",
                ),
                // Strings and numbers are not candidates.
                (
                    r#"(tui/inline-sexp-helper-completions '("x" 42 mail/se) 0)"#,
                    "((mail/send))",
                ),
                // Maps are visited in key order, key before value.
                (
                    r#"(tui/inline-sexp-helper-completions '{minds tui/current-} 1)"#,
                    "((tui/current-mind))",
                ),
                // An index past the last symbol offers nothing.
                (
                    r#"(tui/inline-sexp-helper-completions '(tui/send) 7)"#,
                    "()",
                ),
            ] {
                assert_eq!(
                    wire::once(&conn, Op::Query, form.as_bytes()).await.unwrap(),
                    expected.as_bytes(),
                    "{form}"
                );
            }
            // A new word position is the empty symbol, and it offers special forms before bound names.
            let everything = wire::once(
                &conn,
                Op::Query,
                br#"(tui/inline-sexp-helper-completions '(let ||) 1)"#,
            )
            .await
            .unwrap();
            let everything = String::from_utf8(everything).unwrap();
            assert!(
                everything.starts_with("((tui/current-mind) (mail/send)"),
                "{everything}"
            );
            assert!(!everything.contains("(tui/matches)") && !everything.contains("(+)"));
            for name in ["(minds/SYSTEM.md)", "(tui/sidebar)", "(mail/send)"] {
                assert!(
                    everything.contains(name),
                    "{name} missing from {everything}"
                );
            }
            kernel.shutdown().await.unwrap();
        })
        .await;
}
