//! Offline adapters. Deterministic, networkless, and the seed configuration a fresh installation
//! starts from, so the driver's scheduler and interruption tests depend on their exact behaviour.
use super::{
    CLAVE, Cost, Emit, InferenceProvider, Message, ProviderCall, Request, Response, Usage,
    result_text,
};
use clave_lang::Value;

// r[impl minds.provider]
pub struct TestProvider;

/// Reads the batch a `tool` model should request. A `(calls "src" ...)` form becomes one call per
/// source; any other last user message becomes a single call carrying it verbatim.
// r[impl minds.tool]
fn test_response(messages: &[Message<'_>]) -> (Vec<String>, Option<String>) {
    let Some(user) = messages
        .iter()
        .rposition(|m| matches!(m, Message::Text("user" | "tool_completion", _)))
    else {
        return (vec![], None);
    };
    if let Message::Text("tool_completion", notice) = messages[user] {
        return (vec![], Some(notice.to_owned()));
    }
    let outputs: Vec<_> = messages[user + 1..]
        .iter()
        .filter_map(|m| match m {
            Message::Result { output, .. } => Some(result_text(*output)),
            _ => None,
        })
        .collect();
    if !outputs.is_empty() {
        return (vec![], Some(outputs.join(" ")));
    }
    let Message::Text(_, source) = messages[user] else {
        unreachable!("the located message is text")
    };
    if let Ok(Value::List(items)) = clave_lang::read(source)
        && items.front() == Some(&Value::sym("calls"))
    {
        let batch: Option<Vec<_>> = items
            .iter()
            .skip(1)
            .map(|item| match item {
                Value::String(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        return match batch {
            Some(calls) if !calls.is_empty() => (calls, None),
            _ => (
                vec![],
                Some("Expected (calls \"source\" ...) with at least one source.".into()),
            ),
        };
    }
    (vec![source.to_owned()], None)
}

// r[impl minds.provider]
impl InferenceProvider for TestProvider {
    // r[impl minds.provider]
    async fn infer(&self, turn: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String> {
        let pause = turn.model == Some("pause-once") && !turn.paused;
        let prompt = turn.messages.iter().rev().find_map(|m| match m {
            Message::Text("user" | "tool_completion", prompt) => Some(*prompt),
            _ => None,
        });
        let (calls, answer) = if turn.model == Some("tool") && turn.tools.contains(&CLAVE) {
            test_response(&turn.messages)
        } else {
            (vec![], prompt.filter(|_| !pause).map(str::to_owned))
        };
        for (index, source) in calls.iter().enumerate() {
            emit(
                "tool_arguments",
                index,
                &serde_json::json!({ "source": source }).to_string(),
            )?;
        }
        if let Some(text) = &answer {
            for part in text
                .split_inclusive(char::is_whitespace)
                .filter(|part| !part.is_empty())
            {
                emit("text", 0, part)?;
                if turn.model == Some("stream") {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                } else {
                    // Synthetic tokens arrive without network awaits. Let the driver deliver
                    // acknowledged replies and service its transport between durable checkpoints.
                    tokio::task::yield_now().await;
                }
            }
        }
        let tool_use = !calls.is_empty();
        Ok(Response {
            replay: None,
            summary: (turn.thinking_level != Some("none")).then(|| "Test provider echo.".into()),
            calls: calls
                .into_iter()
                .map(|source| ProviderCall {
                    source,
                    wire_id: None,
                })
                .collect(),
            answer,
            usage: Usage {
                cost: Some(Cost {
                    currency: "USD",
                    micros: 0,
                    source: "reported",
                }),
                ..Usage::default()
            },
            reason: if tool_use {
                "tool_use"
            } else if pause {
                "pause_turn"
            } else {
                "end_turn"
            },
            raw_reason: if tool_use {
                "tool_calls"
            } else if pause {
                "pause"
            } else {
                "stop"
            }
            .into(),
        })
    }
}

// r[verify minds.tool]
#[cfg(test)]
mod tests {
    use super::super::Call;
    use super::*;

    // r[verify minds.provider]
    fn request<'a>(messages: Vec<Message<'a>>, model: &'a str) -> Request<'a> {
        Request {
            messages,
            tools: &[CLAVE],
            model: Some(model),
            thinking_level: None,
            paused: false,
        }
    }

    // r[verify minds.tool]
    #[tokio::test]
    async fn a_batch_form_becomes_one_call_per_source() {
        let mut seen = Vec::new();
        let mut emit = |channel: &str, index: usize, text: &str| {
            seen.push((channel.to_owned(), index, text.to_owned()));
            Ok(())
        };
        let turn = request(
            vec![Message::Text("user", r#"(calls "(+ 1 2)" "(* 6 7)")"#)],
            "tool",
        );
        let reply = TestProvider.infer(&turn, &mut emit).await.unwrap();
        assert_eq!(reply.reason, "tool_use");
        assert_eq!(
            reply
                .calls
                .iter()
                .map(|c| c.source.as_str())
                .collect::<Vec<_>>(),
            ["(+ 1 2)", "(* 6 7)"]
        );
        assert!(reply.calls.iter().all(|c| c.wire_id.is_none()));
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[1].0, "tool_arguments");
        assert_eq!(seen[1].1, 1);
    }

    // r[verify minds.tool]
    #[tokio::test]
    async fn a_tool_result_comes_back_as_the_next_answer() {
        let mut emit = |_: &str, _: usize, _: &str| Ok(());
        let call = Call {
            synthetic: false,
            retry_safe: false,
            started: true,
            id: "12345678",
            wire_id: "",
            request_id: "abcdefgh",
            source: "(fail)",
        };
        let string = Value::String("(a b)".into());
        let list = clave_lang::read("(a b)").unwrap();
        for (output, answer) in [
            (Ok(&list), "(a b)"),
            (Ok(&string), r#""(a b)""#),
            (Err("boom"), r#"(error "boom")"#),
        ] {
            let turn = request(
                vec![
                    Message::Text("user", "run"),
                    Message::Result { call, output },
                ],
                "tool",
            );
            let reply = TestProvider.infer(&turn, &mut emit).await.unwrap();
            assert!(reply.calls.is_empty());
            assert_eq!(reply.reason, "end_turn");
            assert_eq!(reply.answer.as_deref(), Some(answer));
        }
    }

    // r[verify minds.stream-volatile]
    #[tokio::test]
    async fn echo_streams_its_prompt_word_by_word() {
        let mut parts = Vec::new();
        let mut emit = |channel: &str, index: usize, text: &str| {
            assert_eq!((channel, index), ("text", 0));
            parts.push(text.to_owned());
            Ok(())
        };
        let turn = request(vec![Message::Text("user", "one two three")], "echo");
        let reply = TestProvider.infer(&turn, &mut emit).await.unwrap();
        assert_eq!(reply.answer.as_deref(), Some("one two three"));
        assert_eq!(parts.concat(), "one two three");
        assert!(parts.len() > 1);
    }

    // r[verify minds.stream-volatile]
    #[tokio::test]
    async fn pause_once_withholds_its_answer_until_resumed() {
        let mut emit = |_: &str, _: usize, _: &str| Ok(());
        let mut turn = request(vec![Message::Text("user", "resume me")], "pause-once");
        let paused = TestProvider.infer(&turn, &mut emit).await.unwrap();
        assert_eq!(paused.reason, "pause_turn");
        assert_eq!(paused.raw_reason, "pause");
        assert!(paused.answer.is_none());
        turn.paused = true;
        let resumed = TestProvider.infer(&turn, &mut emit).await.unwrap();
        assert_eq!(resumed.reason, "end_turn");
        assert_eq!(resumed.answer.as_deref(), Some("resume me"));
    }

    // r[verify minds.stream-volatile]
    #[tokio::test]
    async fn an_emit_failure_aborts_the_turn() {
        let mut emit = |_: &str, _: usize, _: &str| Err("driver interrupted".to_owned());
        let turn = request(vec![Message::Text("user", "anything")], "echo");
        let failed = TestProvider.infer(&turn, &mut emit).await;
        assert_eq!(failed.err(), Some("driver interrupted".to_owned()));
    }
}
