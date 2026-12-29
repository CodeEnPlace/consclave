//! Provider-specific wire formats terminate here. The driver owns execution and durable commits.
// r[impl minds.stream-volatile]
mod stream;
use super::{
    Emit, InferenceProvider, Message, ProviderCall, ProviderReplay, Request, Response, Usage,
    result_text,
};
use crate::catalog::{ModelConfig, ThinkingApi};
use serde_json::{Value as Json, json};
use std::{collections::HashSet, time::Duration};

// r[impl minds.remote]
#[derive(Clone, Copy, PartialEq)]
pub enum Provider {
    OpenAi,
    Anthropic,
    Moonshot,
}

// r[impl minds.remote]
impl Provider {
    // r[impl minds.remote]
    pub fn named(name: &str) -> Option<Self> {
        match name {
            "openai" | "oai" => Some(Self::OpenAi),
            "anthropic" => Some(Self::Anthropic),
            "moonshot" => Some(Self::Moonshot),
            _ => None,
        }
    }

    // r[impl minds.remote]
    pub fn name(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Moonshot => "moonshot",
        }
    }

    /// Endpoint and the environment variable holding its key. No credential is ever persisted.
    // r[impl minds.remote]
    fn connection(self) -> (&'static str, &'static str) {
        match self {
            Self::OpenAi => ("https://api.openai.com/v1/responses", "OPENAI_API_KEY"),
            Self::Anthropic => ("https://api.anthropic.com/v1/messages", "ANTHROPIC_API_KEY"),
            Self::Moonshot => (
                "https://api.moonshot.ai/v1/chat/completions",
                "MOONSHOT_API_KEY",
            ),
        }
    }

    // r[impl minds.remote]
    fn body(self, request: &Request<'_>) -> Result<Json, String> {
        let [tool] = request.tools else {
            return Err("expected one Clave tool".into());
        };
        let schema = json!({"type":"object","properties":{(tool.required_string_argument):{"type":"string"}},"required":[tool.required_string_argument],"additionalProperties":false});
        let function = json!({"name":tool.name,"description":tool.description,"parameters":schema});
        let mut messages = Vec::new();
        let mut system = Vec::new();
        let mut history = Vec::new();
        for (index, message) in request.messages.iter().cloned().enumerate() {
            if let Message::Replay {
                provider, count, ..
            } = message
            {
                if provider != self.name() {
                    continue;
                }
                let start = history
                    .len()
                    .checked_sub(count)
                    .ok_or("invalid provider replay")?;
                if !history[start..]
                    .iter()
                    .all(|(_, m)| matches!(m, Message::Text("assistant", _) | Message::Call(_)))
                {
                    return Err("invalid provider replay range".into());
                }
                history.truncate(start);
            }
            history.push((index, message));
        }
        for (index, message) in history {
            match message {
                Message::Replay { data, count, .. } => {
                    let mut items: Vec<Json> =
                        serde_json::from_str(data).map_err(|_| "invalid provider replay")?;
                    self.revise_replay(&mut items, &request.messages[index - count..index]);
                    messages.extend(items);
                }
                Message::Text("system", text) if self == Self::Anthropic => system.push(text),
                Message::Text(role, text) => {
                    let role = if role == "tool_completion" {
                        "user"
                    } else {
                        role
                    };
                    if self == Self::Anthropic {
                        blocks(&mut messages, role)?.push(json!({"type":"text","text":text}));
                    } else {
                        messages.push(json!({"role":role,"content":text}));
                    }
                }
                Message::Call(call) => {
                    let args = json!({"source":call.source});
                    match self {
                        Self::OpenAi => messages.push(json!({"type":"function_call","name":tool.name,"arguments":args.to_string(),"call_id":call.wire_id})),
                        Self::Anthropic => blocks(&mut messages,"assistant")?.push(json!({"type":"tool_use","id":call.wire_id,"name":tool.name,"input":args})),
                        Self::Moonshot => {
                            if messages.last().and_then(|m|m["role"].as_str()) != Some("assistant") {
                                messages.push(json!({"role":"assistant","content":null}));
                            }
                            let last = messages.last_mut().unwrap();
                            if last["tool_calls"].is_null() {last["tool_calls"]=json!([]);}
                            last["tool_calls"].as_array_mut().ok_or("invalid tool call history")?.push(json!({"id":call.wire_id,"type":"function","function":{"name":tool.name,"arguments":args.to_string()}}));
                        }
                    }
                }
                Message::Result { call, output } => {
                    let content = match (self, output) {
                        (Self::Anthropic, Err(diagnostic)) => diagnostic.to_owned(),
                        _ => result_text(output),
                    };
                    match self {
                        Self::OpenAi => messages.push(json!({"type":"function_call_output","call_id":call.wire_id,"output":content})),
                        Self::Anthropic => blocks(&mut messages,"user")?.push(json!({"type":"tool_result","tool_use_id":call.wire_id,"is_error":output.is_err(),"content":content})),
                        Self::Moonshot => messages.push(json!({"role":"tool","tool_call_id":call.wire_id,"content":content})),
                    }
                }
            }
        }
        let mut body = match self {
            Self::OpenAi => {
                let mut tool = function;
                tool["type"] = json!("function");
                json!({"store":false,"input":messages,"include":["reasoning.encrypted_content"],"tools":[tool]})
            }
            Self::Anthropic => {
                json!({"system":system.join("\n\n"),"messages":messages,"max_tokens":8192,"tools":[{"name":tool.name,"description":tool.description,"input_schema":schema}]})
            }
            Self::Moonshot => {
                json!({"messages":messages,"tools":[{"type":"function","function":function}]})
            }
        };
        let level = request.thinking_level.unwrap_or("none");
        let wire = request
            .model
            .and_then(|model| ModelConfig::lookup(self.name(), model, level))
            .map(ModelConfig::thinking_api)
            .unwrap_or(match self {
                Self::OpenAi if level == "none" => ThinkingApi::NoThinking,
                Self::OpenAi => ThinkingApi::OpenAiEffort,
                Self::Anthropic => ThinkingApi::AnthropicBudget,
                Self::Moonshot => ThinkingApi::MoonshotSwitch,
            });
        match wire {
            ThinkingApi::OpenAiEffort if level != "none" => {
                body["reasoning"] = json!({"effort":level,"summary":"auto"})
            }
            ThinkingApi::OpenAiEffort => body["reasoning"] = json!({"effort":level}),
            ThinkingApi::AnthropicAdaptive if level == "none" => {
                body["thinking"] = json!({"type":"disabled"});
            }
            ThinkingApi::AnthropicAdaptive => {
                body["thinking"] = json!({"type":"adaptive"});
                if matches!(
                    request.model,
                    Some(
                        "claude-opus-5-5"
                            | "claude-opus-5-6"
                            | "claude-sonnet-5-5"
                            | "claude-sonnet-5-6"
                            | "claude-haiku-5-5"
                            | "claude-fable-5-1"
                            | "claude-fable-5-2"
                    )
                ) && messages_have_thinking(&body["messages"])
                {
                    body["thinking"]["block_binding"] =
                        json!({"prefix_mismatch_behavior":"drop_block"});
                }
                body["output_config"] = json!({"effort":level});
                body["max_tokens"] = json!(64_000);
            }
            ThinkingApi::AnthropicBudget if level != "none" => {
                let budget = match level {
                    "low" => 1024,
                    "medium" => 2048,
                    "high" => 4096,
                    _ => return Err("unsupported Anthropic thinking level".into()),
                };
                body["thinking"] = json!({"type":"enabled","budget_tokens":budget});
            }
            ThinkingApi::MoonshotEffort => body["reasoning_effort"] = json!(level),
            ThinkingApi::MoonshotSwitch => {
                body["thinking"] = json!({"type":if level=="none" {"disabled"} else {"enabled"}})
            }
            _ => (),
        }
        body["model"] = json!(request.model);
        Ok(body)
    }

    /// The transcript, not the wire blob, is authoritative for assistant text. A replay whose text
    /// the owner has edited or deleted is rewritten before it goes back to the provider.
    // r[impl minds.history-authority]
    fn revise_replay(self, items: &mut Vec<Json>, canonical: &[Message<'_>]) {
        let revised = canonical
            .iter()
            .filter_map(|m| match m {
                Message::Text("assistant", text) => Some(*text),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        if self == Self::Moonshot {
            if let Some(msg) = items.iter_mut().find(|m| m["role"] == "assistant")
                && msg["content"].as_str().unwrap_or_default() != revised
            {
                msg["content"] = if revised.is_empty() {
                    Json::Null
                } else {
                    json!(revised)
                };
            }
            return;
        }
        let kind = if self == Self::Anthropic {
            "text"
        } else {
            "output_text"
        };
        let original = items
            .iter()
            .filter(|msg| msg["role"] == "assistant" || msg["type"] == "message")
            .filter_map(|msg| msg["content"].as_array())
            .flatten()
            .filter(|b| b["type"] == kind)
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if original == revised {
            return;
        }
        let mut replacement = (!revised.is_empty()).then(|| {
            if self == Self::Anthropic {
                json!({"type":"text","text":revised})
            } else {
                json!({"type":"output_text","text":revised,"annotations":[]})
            }
        });
        for msg in items
            .iter_mut()
            .filter(|m| m["role"] == "assistant" || m["type"] == "message")
        {
            if let Some(blocks) = msg["content"].as_array_mut() {
                blocks.retain_mut(|block| {
                    if block["type"] != kind {
                        return true;
                    }
                    if let Some(new) = replacement.take() {
                        *block = new;
                        true
                    } else {
                        false
                    }
                });
            }
        }
        if let Some(block) = replacement {
            if self == Self::Anthropic {
                if let Some(blocks) = items.first_mut().and_then(|m| m["content"].as_array_mut()) {
                    let pos = blocks
                        .iter()
                        .position(|b| b["type"] == "tool_use")
                        .unwrap_or(blocks.len());
                    blocks.insert(pos, block);
                }
            } else {
                let pos = items
                    .iter()
                    .position(|m| m["type"] == "function_call")
                    .unwrap_or(items.len());
                items.insert(pos, json!({"role":"assistant","content":revised}));
            }
        }
        items.retain(|m| {
            !m["content"].as_array().is_some_and(Vec::is_empty)
                || (m["role"] != "assistant" && m["type"] != "message")
        });
    }

    // r[impl minds.tool]
    // r[impl minds.thinking-display]
    fn response(self, data: &Json) -> Result<Response, String> {
        let mut calls = Vec::new();
        let mut seen = HashSet::new();
        let mut call = |id: &Json, name: &Json, args: Json| -> Result<(), String> {
            let id = id
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or("missing provider tool ID")?;
            if name != "clave" || !seen.insert(id.to_owned()) {
                return Err("unexpected tool name or duplicate ID".into());
            }
            let source = args["source"].as_str().ok_or("missing tool source")?;
            calls.push(ProviderCall {
                source: source.to_owned(),
                wire_id: Some(id.to_owned()),
            });
            Ok(())
        };
        let mut answer = Vec::new();
        let mut summaries = Vec::new();
        let raw;
        let mut replay = Vec::new();
        let mut refused = false;
        match self {
            Self::OpenAi => {
                let status = field(data, "status")?;
                raw = match status {
                    "completed" => status,
                    "incomplete" => field(&data["incomplete_details"], "reason")?,
                    _ => return Err(format!("OpenAI response {status}")),
                };
                for item in array(data, "output")? {
                    match field(item, "type")? {
                        "function_call" if status != "completed" => (),
                        "function_call" => call(
                            &item["call_id"],
                            &item["name"],
                            arguments(&item["arguments"])?,
                        )?,
                        "message" => {
                            for block in array(item, "content")? {
                                match field(block, "type")? {
                                    "output_text" => answer.push(field(block, "text")?),
                                    "refusal" => {
                                        refused = true;
                                        answer.push(field(block, "refusal")?);
                                    }
                                    _ => return Err("unexpected OpenAI content".into()),
                                }
                            }
                        }
                        "reasoning" => {
                            if let Some(items) = item["summary"].as_array() {
                                summaries.extend(
                                    items
                                        .iter()
                                        .filter(|s| s["type"] == "summary_text")
                                        .filter_map(|s| s["text"].as_str()),
                                );
                            }
                        }
                        _ => return Err("unexpected OpenAI output".into()),
                    }
                    replay.push(item.clone());
                }
            }
            Self::Anthropic => {
                raw = field(data, "stop_reason")?;
                let blocks = array(data, "content")?;
                for block in blocks {
                    match field(block, "type")? {
                        "text" => answer.push(field(block, "text")?),
                        "tool_use" if raw != "tool_use" => (),
                        "tool_use" => call(&block["id"], &block["name"], block["input"].clone())?,
                        "thinking" => summaries.extend(block["thinking"].as_str()),
                        "redacted_thinking" => (),
                        _ => return Err("unexpected Anthropic content".into()),
                    }
                }
                replay.push(json!({"role":"assistant","content":blocks}));
            }
            Self::Moonshot => {
                let choice = &data["choices"][0];
                raw = field(choice, "finish_reason")?;
                let msg = &choice["message"];
                if msg["role"] != "assistant" {
                    return Err("missing assistant message".into());
                }
                summaries.extend(msg["reasoning_content"].as_str());
                if let Some(text) = msg["content"].as_str().filter(|s| !s.is_empty()) {
                    answer.push(text);
                }
                if raw == "tool_calls"
                    && let Some(items) = msg["tool_calls"].as_array()
                {
                    for item in items {
                        let f = &item["function"];
                        call(&item["id"], &f["name"], arguments(&f["arguments"])?)?;
                    }
                }
                replay.push(msg.clone());
            }
        }
        let reason = match raw {
            "completed" if refused => "refusal",
            "completed" if !calls.is_empty() => "tool_use",
            "stop" | "end_turn" | "completed" | "stop_sequence" => "end_turn",
            "max_tokens" | "max_output_tokens" | "length" | "model_context_window_exceeded" => {
                "max_tokens"
            }
            "tool_use" | "tool_calls" if !calls.is_empty() => "tool_use",
            "tool_use" | "tool_calls" => {
                return Err("provider requested tools without calls".into());
            }
            "pause_turn" => "pause_turn",
            "refusal" | "content_filter" => "refusal",
            _ => "unsupported",
        };
        // Truncated generations can contain partial calls. Only an explicit tool handoff authorizes execution.
        if reason != "tool_use" {
            calls.clear();
        }
        Ok(Response {
            calls,
            summary: Some(summaries.join("\n\n")).filter(|s| !s.trim().is_empty()),
            answer: (!answer.is_empty()).then(|| answer.join("\n")),
            usage: self.usage(&data["usage"]),
            reason,
            raw_reason: raw.into(),
            replay: matches!(reason, "tool_use" | "pause_turn").then(|| ProviderReplay {
                provider: self.name(),
                data: Json::Array(replay).to_string(),
            }),
        })
    }

    /// Each vendor names its counters differently. Anthropic reports uncached input only, so its
    /// cache reads and writes are added back to keep one comparable input total.
    // r[impl minds.remote]
    fn usage(self, reported: &Json) -> Usage {
        let first = |paths: &[&str]| paths.iter().find_map(|p| reported.pointer(p)?.as_u64());
        let input = first(&["/input_tokens", "/prompt_tokens"]).map(|n| {
            if self == Self::Anthropic {
                n + reported["cache_read_input_tokens"].as_u64().unwrap_or(0)
                    + reported["cache_creation_input_tokens"]
                        .as_u64()
                        .unwrap_or(0)
            } else {
                n
            }
        });
        Usage {
            input_tokens: input,
            output_tokens: first(&["/output_tokens", "/completion_tokens"]),
            cached_input_tokens: first(&[
                "/input_tokens_details/cached_tokens",
                "/prompt_tokens_details/cached_tokens",
                "/cache_read_input_tokens",
            ]),
            reasoning_output_tokens: first(&[
                "/output_tokens_details/reasoning_tokens",
                "/completion_tokens_details/reasoning_tokens",
            ]),
            cost: None,
        }
    }
}

// r[impl minds.history-authority]
fn messages_have_thinking(messages: &Json) -> bool {
    messages
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "assistant")
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .any(|b| matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking")))
}

// r[impl minds.remote]
fn blocks<'a>(messages: &'a mut Vec<Json>, role: &str) -> Result<&'a mut Vec<Json>, String> {
    if messages.last().and_then(|m| m["role"].as_str()) != Some(role) {
        messages.push(json!({"role":role,"content":[]}));
    }
    messages.last_mut().unwrap()["content"]
        .as_array_mut()
        .ok_or_else(|| "invalid content block history".into())
}
// r[impl minds.tool]
fn arguments(raw: &Json) -> Result<Json, String> {
    serde_json::from_str(raw.as_str().ok_or("missing tool arguments")?)
        .map_err(|_| "invalid tool argument JSON".into())
}
// r[impl minds.remote]
fn field<'a>(object: &'a Json, key: &str) -> Result<&'a str, String> {
    object[key]
        .as_str()
        .ok_or_else(|| format!("missing provider field {key}"))
}
// r[impl minds.remote]
fn array<'a>(object: &'a Json, key: &str) -> Result<&'a Vec<Json>, String> {
    object[key]
        .as_array()
        .ok_or_else(|| format!("missing provider array {key}"))
}

// r[impl minds.provider-timeout]
fn http_client(timeout: Duration) -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(timeout)
        .read_timeout(timeout)
        .build()
        .map_err(|_| "provider HTTP client unavailable".into())
}

// r[impl minds.remote]
impl InferenceProvider for Provider {
    // r[impl minds.remote]
    async fn infer(&self, turn: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String> {
        let (url, variable) = self.connection();
        let key = std::env::var(variable)
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("missing {variable}"))?;
        let timeout = Duration::from_secs(120);
        let client = http_client(timeout)?;
        let mut body = self.body(turn)?;
        let streaming = turn.model != Some("gpt-5.5-pro-2026-04-23");
        body["stream"] = json!(streaming);
        if *self == Self::Moonshot {
            body["stream_options"] = json!({"include_usage":true});
        }
        let req = client.post(url).json(&body);
        let req = if streaming { req } else { req.timeout(timeout) };
        let req = if *self == Self::Anthropic {
            let req = req
                .header("x-api-key", key)
                .header("anthropic-version", "2023-06-01");
            if body["thinking"].get("block_binding").is_some() {
                req.header("anthropic-beta", "thinking-binding-controls-2026-08-01")
            } else {
                req
            }
        } else {
            req.bearer_auth(key)
        };
        let resp = req.send().await.map_err(|e| {
            format!(
                "{} request failed ({})",
                self.name(),
                if e.is_timeout() {
                    "timeout"
                } else {
                    "transport"
                }
            )
        })?;
        if !resp.status().is_success() {
            return Err(format!("{} returned HTTP {}", self.name(), resp.status()));
        }
        if streaming {
            stream::read(*self, resp, emit).await
        } else {
            self.response(
                &resp
                    .json()
                    .await
                    .map_err(|_| "invalid provider response JSON")?,
            )
        }
    }
}

// r[verify minds.remote]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{CLAVE, Call, ToolDefinition};

    // r[verify minds.tool]
    const TOOLS: &[ToolDefinition] = &[CLAVE];

    // r[verify minds.remote]
    fn request<'a>(model: Option<&'a str>, level: Option<&'a str>) -> Request<'a> {
        Request {
            messages: vec![Message::Text("system", "policy")],
            tools: TOOLS,
            model,
            thinking_level: level,
            paused: false,
        }
    }

    // r[verify minds.tool]
    #[test]
    fn malformed_tool_batch_is_rejected_before_execution() {
        let tool =
            json!({"type":"tool_use","id":"duplicate","name":"clave","input":{"source":"42"}});
        let reply = json!({"stop_reason":"tool_use","content":[tool,tool]});
        assert!(Provider::Anthropic.response(&reply).is_err());
        let incomplete = json!({"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[
            {"type":"function_call","call_id":"unfinished","name":"clave","arguments":"{}"}
        ]});
        let reply = Provider::OpenAi.response(&incomplete).unwrap();
        assert_eq!(reply.reason, "max_tokens");
        assert!(reply.calls.is_empty());
    }

    // r[verify minds.model-change]
    #[test]
    fn switching_provider_only_replays_canonical_messages_for_other_vendors() {
        for from in [Provider::OpenAi, Provider::Anthropic, Provider::Moonshot] {
            let mut request = request(None, None);
            request.messages.extend([
                Message::Text("assistant", "canonical response"),
                Message::Replay {
                    provider: from.name(),
                    data: "invalid JSON outside its originating vendor",
                    count: 1,
                },
            ]);
            for to in [Provider::OpenAi, Provider::Anthropic, Provider::Moonshot] {
                if to.name() != from.name() {
                    let body = to.body(&request).unwrap().to_string();
                    assert!(
                        body.contains("canonical response") && !body.contains("originating vendor")
                    );
                }
            }
        }
    }

    // r[verify minds.history-authority]
    #[test]
    fn revised_and_deleted_text_supersedes_wire_replay() {
        for (provider, data) in [
            (
                Provider::Anthropic,
                json!([{"role":"assistant","content":[{"type":"thinking","signature":"opaque"},{"type":"text","text":"original"},{"type":"tool_use","id":"call1"}]}]),
            ),
            (
                Provider::OpenAi,
                json!([{"type":"reasoning","encrypted_content":"opaque"},{"type":"message","content":[{"type":"output_text","text":"original"}]},{"type":"function_call","id":"call1"}]),
            ),
            (
                Provider::Moonshot,
                json!([{"role":"assistant","reasoning_content":"opaque","content":"original","tool_calls":[{"id":"call1"}]}]),
            ),
        ] {
            let raw = data.to_string();
            for revised in [Some("corrected"), None] {
                let mut request = request(None, None);
                if let Some(text) = revised {
                    request.messages.push(Message::Text("assistant", text));
                }
                request.messages.push(Message::Replay {
                    provider: provider.name(),
                    data: &raw,
                    count: usize::from(revised.is_some()),
                });
                let body = provider.body(&request).unwrap().to_string();
                assert!(!body.contains("original"));
                assert!(body.contains("opaque") && body.contains("call1"));
                assert_eq!(body.contains("corrected"), revised.is_some());
            }
        }
    }

    // r[verify minds.remote]
    #[test]
    fn adaptive_replay_drops_only_prefix_mismatches_on_supported_models() {
        for (model, level, expected) in [
            ("claude-opus-5-5", "medium", true),
            ("claude-sonnet-5-6", "high", true),
            ("claude-haiku-5-5", "none", false),
            ("claude-opus-5", "medium", false),
        ] {
            let mut request = request(Some(model), Some(level));
            request.messages.push(Message::Text("user", "context"));
            assert!(
                Provider::Anthropic.body(&request).unwrap()["thinking"]
                    .get("block_binding")
                    .is_none()
            );
            request.messages.push(Message::Replay {provider: "anthropic", count: 0, data: r#"[{"role":"assistant","content":[{"type":"thinking","thinking":"","signature":"opaque"}]}]"#});
            let body = Provider::Anthropic.body(&request).unwrap();
            assert_eq!(body["messages"][1]["content"][0]["signature"], "opaque");
            assert_eq!(
                body["thinking"]["block_binding"]["prefix_mismatch_behavior"].as_str(),
                expected.then_some("drop_block"),
                "{model}"
            );
        }
    }

    // r[verify minds.provider-timeout]
    #[tokio::test]
    async fn stream_deadline_tracks_inactivity_across_sse_heartbeats() {
        use tokio::{
            io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
            net::TcpListener,
            time::sleep,
        };
        let limit = Duration::from_secs(1);
        for idle in [false, true] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut headers = BufReader::new(&mut socket).lines();
                while !headers
                    .next_line()
                    .await
                    .unwrap()
                    .expect("incomplete HTTP request")
                    .is_empty()
                {}
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n").await.unwrap();
                if idle {
                    sleep(limit * 2).await;
                    return;
                }
                for _ in 0..6 {
                    socket.write_all(b": heartbeat\n\n").await.unwrap();
                    sleep(limit / 4).await;
                }
                socket.write_all(b"data: {\"type\":\"response.completed\",\"response\":{\"status\":\"completed\",\"output\":[]}}\n\n").await.unwrap();
            });
            let response = http_client(limit)
                .unwrap()
                .get(format!("http://{address}"))
                .send()
                .await
                .unwrap();
            let result = stream::read(Provider::OpenAi, response, &mut |_, _, _| Ok(())).await;
            if idle {
                assert_eq!(
                    result.err().as_deref(),
                    Some("provider stream timed out waiting for data")
                );
            } else {
                assert_eq!(result.unwrap().reason, "end_turn");
            }
            server.await.unwrap();
        }
    }

    // r[verify minds.model-rank]
    #[test]
    fn ranked_provider_tuples_select_their_wire_thinking_mode() {
        for (provider, model, level, field, expected) in [
            (
                Provider::Anthropic,
                "claude-opus-5",
                "none",
                "thinking",
                json!({"type":"disabled"}),
            ),
            (
                Provider::OpenAi,
                "gpt-6-luna",
                "none",
                "reasoning",
                json!({"effort":"none"}),
            ),
            (
                Provider::OpenAi,
                "gpt-4.1-mini-2025-04-14",
                "none",
                "reasoning",
                Json::Null,
            ),
            (
                Provider::Moonshot,
                "kimi-k3.1-pro",
                "high",
                "reasoning_effort",
                json!("high"),
            ),
        ] {
            let body = provider.body(&request(Some(model), Some(level))).unwrap();
            assert_eq!(body[field], expected, "{model}");
        }
        for model in ["claude-sonnet-4-6", "claude-opus-4-7"] {
            let body = Provider::Anthropic
                .body(&request(Some(model), Some("max")))
                .unwrap();
            assert_eq!(body["thinking"], json!({"type":"adaptive"}));
            assert_eq!(body["output_config"], json!({"effort":"max"}));
            assert_eq!(body["model"], model);
        }
        for model in [
            "gpt-5.4-nano-2026-03-17",
            "gpt-5.4-mini-2026-03-17",
            "gpt-5.4-2026-03-05",
        ] {
            let body = Provider::OpenAi
                .body(&request(Some(model), Some("xhigh")))
                .unwrap();
            assert_eq!(
                body["reasoning"],
                json!({"effort":"xhigh","summary":"auto"})
            );
            assert_eq!(body["model"], model);
        }
    }

    // r[verify minds.remote]
    // r[verify minds.tool]
    #[test]
    fn openai_responses_round_trip_with_stateless_tool_continuation() {
        let provider = Provider::OpenAi;
        let mut request = request(Some("gpt-4.1-mini-2025-04-14"), None);
        request.messages.extend([
            Message::Text("user", "project"),
            Message::Text("user", "calculate"),
        ]);
        let first = provider.body(&request).unwrap();
        assert_eq!(
            first["input"],
            json!([{"role":"system","content":"policy"},{"role":"user","content":"project"},{"role":"user","content":"calculate"}])
        );
        assert_eq!(
            first["tools"][0]["parameters"]["required"],
            json!(["source"])
        );
        let response=provider.response(&json!({"status":"completed","usage":{"input_tokens":20,"output_tokens":4},"output":[
            {"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"},
            {"type":"function_call","id":"fc_1","call_id":"call_1","name":"clave","arguments":"{\"source\":\"(* 6 7)\"}"}
        ]})).unwrap();
        assert_eq!(response.calls.len(), 1);
        assert_eq!(response.calls[0].source, "(* 6 7)");
        assert_eq!(response.reason, "tool_use");
        assert_eq!(response.usage.input_tokens, Some(20));
        assert_eq!(response.usage.output_tokens, Some(4));
        let call = Call {
            synthetic: false,
            retry_safe: false,
            started: false,
            id: "12345678",
            request_id: "abcdefgh",
            wire_id: response.calls[0].wire_id.as_deref().unwrap(),
            source: &response.calls[0].source,
        };
        let numeric_result = clave_lang::Value::num(42.);
        request.messages.extend([
            Message::Call(call),
            Message::Replay {
                provider: response.replay.as_ref().unwrap().provider,
                data: &response.replay.as_ref().unwrap().data,
                count: 1,
            },
            Message::Result {
                call,
                output: Ok(&numeric_result),
            },
        ]);
        let next = provider.body(&request).unwrap();
        assert_eq!(next["input"][3]["id"], "rs_1");
        assert_eq!(next["input"][3]["encrypted_content"], "opaque");
        assert_eq!(next["input"][4]["call_id"], "call_1");
        assert_eq!(
            next["input"][5],
            json!({"type":"function_call_output","call_id":"call_1","output":"42"})
        );
        assert_eq!(next["input"].as_array().unwrap().len(), 6);
        let switched = Provider::Anthropic.body(&request).unwrap().to_string();
        assert!(!switched.contains("opaque"));
        let reply=provider.response(&json!({"status":"completed","output":[{"type":"message","content":[{"type":"output_text","text":"42"}]}]})).unwrap();
        assert_eq!(reply.reason, "end_turn");
        assert_eq!(reply.answer.as_deref(), Some("42"));
    }

    // r[verify minds.remote]
    #[test]
    fn anthropic_input_tokens_absorb_its_cache_counters() {
        let usage = json!({"input_tokens":10,"cache_read_input_tokens":5,"cache_creation_input_tokens":2,"output_tokens":7});
        let anthropic = Provider::Anthropic.usage(&usage);
        assert_eq!(anthropic.input_tokens, Some(17));
        assert_eq!(anthropic.cached_input_tokens, Some(5));
        assert_eq!(anthropic.output_tokens, Some(7));
        let moonshot = Provider::Moonshot.usage(&json!({
            "prompt_tokens":11,"completion_tokens":3,
            "prompt_tokens_details":{"cached_tokens":4},
            "completion_tokens_details":{"reasoning_tokens":2}
        }));
        assert_eq!(moonshot.input_tokens, Some(11));
        assert_eq!(moonshot.cached_input_tokens, Some(4));
        assert_eq!(moonshot.reasoning_output_tokens, Some(2));
        assert_eq!(Provider::OpenAi.usage(&Json::Null), Usage::default());
    }

    // r[verify minds.synthetic-tool]
    // r[verify minds.tool]
    #[test]
    fn a_terminal_calls_history_is_an_ordinary_tool_exchange_for_every_vendor() {
        // A terminal hook's call never went over the wire, so it has no provider call ID: the entry's own
        // identifier is what the continuation request must pair its result with.
        let call = Call {
            started: false,
            synthetic: true,
            id: "bbbbbbbb",
            wire_id: "bbbbbbbb",
            request_id: "bbbbbbbb",
            source: "(mail/take \"abcdefgh\" \"bbbbbbbb\")",
            retry_safe: true,
        };
        let message = clave_lang::read("(message \"hello\")").unwrap();
        let exchange = [
            Message::Text("assistant", "done"),
            Message::Call(call),
            Message::Result {
                call,
                output: Ok(&message),
            },
        ];
        let mut request = request(None, None);
        request.messages.extend(exchange);

        let anthropic = Provider::Anthropic.body(&request).unwrap();
        assert_eq!(
            anthropic["messages"],
            json!([
                {"role":"assistant","content":[
                    {"type":"text","text":"done"},
                    {"type":"tool_use","id":"bbbbbbbb","name":"clave","input":{"source":call.source}},
                ]},
                {"role":"user","content":[
                    {"type":"tool_result","tool_use_id":"bbbbbbbb","is_error":false,"content":"(message \"hello\")"},
                ]},
            ])
        );
        assert_eq!(anthropic["system"], "policy");

        let openai = Provider::OpenAi.body(&request).unwrap();
        assert_eq!(
            openai["input"],
            json!([
                {"role":"system","content":"policy"},
                {"role":"assistant","content":"done"},
                {"type":"function_call","name":"clave","arguments":json!({"source":call.source}).to_string(),"call_id":"bbbbbbbb"},
                {"type":"function_call_output","call_id":"bbbbbbbb","output":"(message \"hello\")"},
            ])
        );

        let moonshot = Provider::Moonshot.body(&request).unwrap();
        assert_eq!(
            moonshot["messages"],
            json!([
                {"role":"system","content":"policy"},
                {"role":"assistant","content":"done","tool_calls":[
                    {"id":"bbbbbbbb","type":"function","function":{"name":"clave","arguments":json!({"source":call.source}).to_string()}},
                ]},
                {"role":"tool","tool_call_id":"bbbbbbbb","content":"(message \"hello\")"},
            ])
        );

        let string = clave_lang::Value::String(r#"(message "hello")"#.into());
        for (output, text, anthropic_text) in [
            (
                Ok(&string),
                r#""(message \"hello\")""#,
                r#""(message \"hello\")""#,
            ),
            (
                Err("bad\nargument"),
                r#"(error "bad\nargument")"#,
                "bad\nargument",
            ),
        ] {
            *request.messages.last_mut().unwrap() = Message::Result { call, output };
            let anthropic = Provider::Anthropic.body(&request).unwrap();
            assert_eq!(
                anthropic["messages"][1]["content"][0]["content"],
                anthropic_text
            );
            assert_eq!(
                anthropic["messages"][1]["content"][0]["is_error"],
                output.is_err()
            );
            let openai = Provider::OpenAi.body(&request).unwrap();
            assert_eq!(openai["input"][3]["output"], text);
            let moonshot = Provider::Moonshot.body(&request).unwrap();
            assert_eq!(moonshot["messages"][2]["content"], text);
        }
    }
}
