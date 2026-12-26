//! Decode SSE incrementally. Only terminal provider messages can authorize tool execution.
use super::{Emit, Json, Provider, Response, field, json};
use eventsource_stream::{EventStreamError, Eventsource};
use futures::StreamExt;
use std::collections::BTreeMap;

// r[impl minds.stream-volatile]
// r[impl minds.provider-timeout]
pub(super) async fn read(
    provider: Provider,
    http: reqwest::Response,
    emit: &mut Emit<'_>,
) -> Result<Response, String> {
    let mut stream = http.bytes_stream().eventsource();
    let mut decoder = Decoder::default();
    while let Some(event) = stream.next().await {
        let data = event
            .map_err(|error| match error {
                EventStreamError::Transport(e) if e.is_timeout() => {
                    "provider stream timed out waiting for data"
                }
                EventStreamError::Transport(_) => "provider stream transport interrupted",
                _ => "invalid provider event stream",
            })?
            .data;
        if let Some(message) = decoder.accept(provider, &data, emit)? {
            return provider.response(&message);
        }
    }
    Err("provider stream ended before its terminal event".into())
}

/// Accumulated state for one response. Each vendor fills a different subset.
// r[impl minds.stream-volatile]
#[derive(Default)]
struct Decoder {
    message: Json,
    active_block: Option<usize>,
    arguments: String,
    tools: BTreeMap<usize, Tool>,
    answer: String,
    reasoning: String,
    finish: Option<String>,
    usage: Json,
}

// r[impl minds.tool]
#[derive(Default)]
struct Tool {
    id: String,
    name: String,
    arguments: String,
}

// r[impl minds.stream-volatile]
fn index(data: &Json, key: &str) -> Result<usize, String> {
    data[key]
        .as_u64()
        .and_then(|n| n.try_into().ok())
        .ok_or_else(|| format!("invalid stream {key}"))
}

// r[impl minds.stream-volatile]
impl Decoder {
    // r[impl minds.stream-volatile]
    fn accept(
        &mut self,
        provider: Provider,
        data: &str,
        emit: &mut Emit<'_>,
    ) -> Result<Option<Json>, String> {
        if data == "[DONE]" && provider == Provider::Moonshot {
            let finish = self.finish.take().ok_or("missing Moonshot finish reason")?;
            let mut message = json!({"role":"assistant","content":self.answer});
            if !self.reasoning.is_empty() {
                message["reasoning_content"] = json!(self.reasoning);
            }
            if !self.tools.is_empty() {
                message["tool_calls"] = self.tools.values().map(|t|json!({"id":t.id,"type":"function","function":{"name":t.name,"arguments":t.arguments}})).collect();
            }
            return Ok(Some(
                json!({"choices":[{"finish_reason":finish,"message":message}],"usage":self.usage}),
            ));
        }
        if data.is_empty() {
            return Ok(None);
        }
        let v: Json = serde_json::from_str(data).map_err(|_| "invalid JSON in provider stream")?;
        if !v["error"].is_null() || v["type"] == "error" {
            return Err("provider reported a stream error".into());
        }
        match provider {
            Provider::OpenAi => {
                let kind = field(&v, "type")?;
                match kind {
                    "response.output_text.delta"
                    | "response.refusal.delta"
                    | "response.function_call_arguments.delta" => {
                        let channel = if kind == "response.function_call_arguments.delta" {
                            "tool_arguments"
                        } else {
                            "text"
                        };
                        emit(channel, index(&v, "output_index")?, field(&v, "delta")?)?;
                    }
                    "response.reasoning_summary_text.delta" => {
                        emit("thinking", index(&v, "output_index")?, field(&v, "delta")?)?
                    }
                    "response.completed" | "response.incomplete" => {
                        return Ok(Some(v["response"].clone()));
                    }
                    "response.failed" => return Err("OpenAI response failed".into()),
                    _ => (),
                }
            }
            Provider::Anthropic => return self.anthropic(v, emit),
            Provider::Moonshot => {
                if !v["usage"].is_null() {
                    self.usage = v["usage"].clone();
                }
                for choice in v["choices"].as_array().ok_or("missing streamed choices")? {
                    if index(choice, "index")? != 0 {
                        return Err("unexpected streamed choice".into());
                    }
                    let delta = &choice["delta"];
                    if let Some(text) = delta["content"].as_str() {
                        self.answer.push_str(text);
                        emit("text", 0, text)?;
                    }
                    if let Some(reasoning) = delta["reasoning_content"].as_str() {
                        self.reasoning.push_str(reasoning);
                        emit("thinking", 0, reasoning)?;
                    }
                    if let Some(calls) = delta["tool_calls"].as_array() {
                        for call in calls {
                            let i = index(call, "index")?;
                            let tool = self.tools.entry(i).or_default();
                            if let Some(id) = call["id"].as_str() {
                                tool.id.push_str(id);
                            }
                            if let Some(name) = call["function"]["name"].as_str() {
                                tool.name.push_str(name);
                            }
                            if let Some(args) = call["function"]["arguments"].as_str() {
                                tool.arguments.push_str(args);
                                emit("tool_arguments", i, args)?;
                            }
                        }
                    }
                    if let Some(reason) = choice["finish_reason"].as_str() {
                        self.finish = Some(reason.into());
                    }
                }
            }
        }
        Ok(None)
    }

    // r[impl minds.stream-volatile]
    fn anthropic(&mut self, v: Json, emit: &mut Emit<'_>) -> Result<Option<Json>, String> {
        match field(&v, "type")? {
            "message_start" => {
                if !self.message.is_null()
                    || !v["message"]["content"].is_array()
                    || !v["message"]["usage"].is_object()
                {
                    return Err("invalid Anthropic message start".into());
                }
                self.message = v["message"].clone();
            }
            "content_block_start" => {
                let i = index(&v, "index")?;
                let blocks = self.message["content"]
                    .as_array_mut()
                    .ok_or("missing Anthropic message start")?;
                if self.active_block.is_some() || i != blocks.len() {
                    return Err("out-of-order content block".into());
                }
                field(&v["content_block"], "type")?;
                if v["content_block"]["type"] == "thinking"
                    && let Some(text) = v["content_block"]["thinking"].as_str()
                {
                    if !text.is_empty() {
                        emit("thinking", i, text)?;
                    }
                }
                blocks.push(v["content_block"].clone());
                self.active_block = Some(i);
                self.arguments.clear();
            }
            "content_block_delta" => {
                let i = index(&v, "index")?;
                if self.active_block != Some(i) {
                    return Err("delta outside active block".into());
                }
                let block = &mut self.message["content"][i];
                let d = &v["delta"];
                let key = match field(d, "type")? {
                    "text_delta" => "text",
                    "thinking_delta" => "thinking",
                    "signature_delta" => "signature",
                    "input_json_delta" => {
                        let args = field(d, "partial_json")?;
                        self.arguments.push_str(args);
                        emit("tool_arguments", i, args)?;
                        return Ok(None);
                    }
                    _ => return Err("unsupported content block delta".into()),
                };
                let part = field(d, key)?;
                if block[key].is_null() {
                    block[key] = Json::String(String::new());
                }
                let Json::String(value) = &mut block[key] else {
                    return Err("invalid content block field".into());
                };
                value.push_str(part);
                if matches!(key, "text" | "thinking") {
                    emit(key, i, part)?;
                }
            }
            "content_block_stop" => {
                let i = index(&v, "index")?;
                if self.active_block.take() != Some(i) {
                    return Err("unexpected block stop".into());
                }
                if !self.arguments.is_empty() {
                    // A model may hit its token limit inside an argument. Validate only an actual tool handoff.
                    self.message["content"][i]["input"] =
                        serde_json::from_str(&self.arguments).unwrap_or(Json::Null);
                }
            }
            "message_delta" => {
                if !self.message.is_object() {
                    return Err("missing Anthropic message start".into());
                }
                self.message["stop_reason"] = v["delta"]["stop_reason"].clone();
                if let Some(usage) = v["usage"].as_object() {
                    for (key, val) in usage {
                        self.message["usage"][key] = val.clone();
                    }
                }
            }
            "message_stop" if self.active_block.is_none() => return Ok(Some(self.message.take())),
            "message_stop" => return Err("unfinished Anthropic content block".into()),
            _ => (),
        }
        Ok(None)
    }
}

// r[verify minds.stream-volatile]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.stream-volatile]
    #[test]
    fn openai_fragments_precede_terminal_tool_handoff() {
        let provider = Provider::OpenAi;
        let mut decoder = Decoder::default();
        let mut chunks = Vec::new();
        let mut emit = |channel: &str, index, text: &str| {
            chunks.push((channel.to_owned(), index, text.to_owned()));
            Ok(())
        };
        let args = json!({"source":"(+ 1 2)"}).to_string();
        for (kind, index, text) in [
            ("response.output_text.delta", 0, "Checking."),
            ("response.function_call_arguments.delta", 1, args.as_str()),
        ] {
            let data = json!({"type":kind,"output_index":index,"delta":text});
            assert!(
                decoder
                    .accept(provider, &data.to_string(), &mut emit)
                    .unwrap()
                    .is_none()
            );
        }
        let item =
            json!({"type":"function_call","call_id":"call_1","name":"clave","arguments":args});
        let terminal =
            json!({"type":"response.completed","response":{"status":"completed","output":[item]}});
        let data = decoder
            .accept(provider, &terminal.to_string(), &mut emit)
            .unwrap()
            .unwrap();
        let response = provider.response(&data).unwrap();
        assert_eq!(response.reason, "tool_use");
        assert_eq!(response.calls.len(), 1);
        assert_eq!(response.calls[0].source, "(+ 1 2)");
        assert_eq!(
            chunks,
            [
                ("text".into(), 0, "Checking.".into()),
                ("tool_arguments".into(), 1, args)
            ]
        );
    }

    // r[verify minds.stream-volatile]
    #[test]
    fn broken_stream_never_hands_off_partial_arguments() {
        let mut decoder = Decoder::default();
        let mut emit = |_: &str, _, _: &str| Ok(());
        let fragment = json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"call","function":{"name":"clave","arguments":"{"}}]}}]});
        assert!(
            decoder
                .accept(Provider::Moonshot, &fragment.to_string(), &mut emit)
                .unwrap()
                .is_none()
        );
        assert!(
            decoder
                .accept(Provider::Moonshot, "[DONE]", &mut emit)
                .is_err()
        );
        assert!(
            decoder
                .accept(Provider::OpenAi, r#"{"type":"response.failed"}"#, &mut emit)
                .is_err()
        );
    }

    // r[verify minds.stream-volatile]
    #[test]
    // r[verify minds.thinking-display]
    fn anthropic_blocks_assemble_into_one_terminal_message() {
        let mut decoder = Decoder::default();
        let mut chunks = Vec::new();
        let mut emit = |channel: &str, index, text: &str| {
            chunks.push((channel.to_owned(), index, text.to_owned()));
            Ok(())
        };
        let events = [
            json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":3}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}),
            json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Answer"}}),
            json!({"type":"content_block_stop","index":0}),
            json!({"type":"content_block_start","index":1,"content_block":{"type":"thinking","thinking":""}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"thinking_delta","thinking":"Summary"}}),
            json!({"type":"content_block_delta","index":1,"delta":{"type":"signature_delta","signature":"opaque"}}),
            json!({"type":"content_block_stop","index":1}),
            json!({"type":"content_block_start","index":2,"content_block":{"type":"redacted_thinking","data":"opaque"}}),
            json!({"type":"content_block_stop","index":2}),
            json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":5}}),
        ];
        for event in events {
            assert!(
                decoder
                    .accept(Provider::Anthropic, &event.to_string(), &mut emit)
                    .unwrap()
                    .is_none()
            );
        }
        let message = decoder
            .accept(Provider::Anthropic, r#"{"type":"message_stop"}"#, &mut emit)
            .unwrap()
            .unwrap();
        let response = Provider::Anthropic.response(&message).unwrap();
        assert_eq!(response.reason, "end_turn");
        assert_eq!(response.answer.as_deref(), Some("Answer"));
        assert_eq!(response.usage.input_tokens, Some(3));
        assert_eq!(response.usage.output_tokens, Some(5));
        assert_eq!(response.summary.as_deref(), Some("Summary"));
        assert_eq!(
            chunks,
            [
                ("text".to_owned(), 0, "Answer".to_owned()),
                ("thinking".to_owned(), 1, "Summary".to_owned())
            ]
        );
    }

    // r[verify minds.stream-volatile]
    #[test]
    fn an_unfinished_anthropic_block_cannot_terminate_a_stream() {
        let mut decoder = Decoder::default();
        let mut emit = |_: &str, _, _: &str| Ok(());
        for event in [
            json!({"type":"message_start","message":{"role":"assistant","content":[],"usage":{"input_tokens":1}}}),
            json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"call_1","name":"clave"}}),
        ] {
            decoder
                .accept(Provider::Anthropic, &event.to_string(), &mut emit)
                .unwrap();
        }
        assert!(
            decoder
                .accept(Provider::Anthropic, r#"{"type":"message_stop"}"#, &mut emit)
                .is_err()
        );
    }
}
