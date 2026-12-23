//! Provider-specific wire formats terminate here. The scheduler owns execution and durable commits.
mod stream;
use super::{
    Emit, InferenceProvider, Map, Message, ProviderCall, ProviderReplay, Request, Response, Value,
};
use clave_core::model_catalog::{ModelConfig, ThinkingApi};
use serde_json::{Value as Json, json};
use std::{collections::HashSet, time::Duration};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Provider {
    OpenAi,
    Anthropic,
    Moonshot,
}

impl Provider {
    pub(super) fn named(name: &str) -> Option<Self> {
        match name {
            "openai" | "oai" => Some(Self::OpenAi),
            "anthropic" => Some(Self::Anthropic),
            "moonshot" => Some(Self::Moonshot),
            _ => None,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Anthropic => "anthropic",
            Self::Moonshot => "moonshot",
        }
    }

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

    fn body(self, request: &Request<'_>) -> Result<Json, String> {
        let tool = &request.tools[0];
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
                Message::Result {
                    call,
                    status,
                    output,
                } => {
                    let content = if status == "error" {
                        format!("(error {})", clave_core::print(&super::string(&output)))
                    } else {
                        output.to_string()
                    };
                    match self {
                        Self::OpenAi => messages.push(json!({"type":"function_call_output","call_id":call.wire_id,"output":content})),
                        Self::Anthropic => blocks(&mut messages,"user")?.push(json!({"type":"tool_result","tool_use_id":call.wire_id,"is_error":status=="error","content":output})),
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
                        "reasoning" => (),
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
                        "thinking" | "redacted_thinking" => (),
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
        let u = &data["usage"];
        let mut usage = Map::new();
        for (name, paths) in [
            ("input_tokens", &["/input_tokens", "/prompt_tokens"][..]),
            (
                "output_tokens",
                &["/output_tokens", "/completion_tokens"][..],
            ),
            (
                "cached_input_tokens",
                &[
                    "/input_tokens_details/cached_tokens",
                    "/prompt_tokens_details/cached_tokens",
                    "/cache_read_input_tokens",
                ][..],
            ),
            (
                "reasoning_output_tokens",
                &[
                    "/output_tokens_details/reasoning_tokens",
                    "/completion_tokens_details/reasoning_tokens",
                ][..],
            ),
        ] {
            if let Some(n) = paths.iter().find_map(|p| u.pointer(p)?.as_u64()) {
                let total = if self == Self::Anthropic && name == "input_tokens" {
                    n + u["cache_read_input_tokens"].as_u64().unwrap_or(0)
                        + u["cache_creation_input_tokens"].as_u64().unwrap_or(0)
                } else {
                    n
                };
                usage.insert(Value::sym(name), Value::num(total as f64));
            }
        }
        Ok(Response {
            calls,
            summary: None,
            answer: (!answer.is_empty()).then(|| answer.join("\n")),
            usage,
            reason,
            raw_reason: raw.into(),
            replay: matches!(reason, "tool_use" | "pause_turn").then(|| ProviderReplay {
                provider: self.name(),
                data: Json::Array(replay).to_string(),
            }),
        })
    }
}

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

fn blocks<'a>(messages: &'a mut Vec<Json>, role: &str) -> Result<&'a mut Vec<Json>, String> {
    if messages.last().and_then(|m| m["role"].as_str()) != Some(role) {
        messages.push(json!({"role":role,"content":[]}));
    }
    messages.last_mut().unwrap()["content"]
        .as_array_mut()
        .ok_or_else(|| "invalid content block history".into())
}
fn arguments(raw: &Json) -> Result<Json, String> {
    serde_json::from_str(raw.as_str().ok_or("missing tool arguments")?)
        .map_err(|_| "invalid tool argument JSON".into())
}
fn field<'a>(object: &'a Json, key: &str) -> Result<&'a str, String> {
    object[key]
        .as_str()
        .ok_or_else(|| format!("missing provider field {key}"))
}
fn array<'a>(object: &'a Json, key: &str) -> Result<&'a Vec<Json>, String> {
    object[key]
        .as_array()
        .ok_or_else(|| format!("missing provider array {key}"))
}

// r[impl minds.remote]
impl InferenceProvider for Provider {
    async fn infer(&self, turn: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String> {
        let (url, variable) = self.connection();
        let key = std::env::var(variable)
            .ok()
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("missing {variable}"))?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|_| "provider HTTP client unavailable")?;
        let mut body = self.body(turn)?;
        let streaming = turn.model != Some("gpt-5.5-pro-2026-04-23");
        body["stream"] = json!(streaming);
        if *self == Self::Moonshot {
            body["stream_options"] = json!({"include_usage":true});
        }
        let req = client.post(url).json(&body);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inference::{Turn, tool::Call};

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

    // r[verify minds.set-model]
    #[test]
    fn switching_provider_only_replays_canonical_messages_for_other_vendors() {
        for from in [Provider::OpenAi, Provider::Anthropic, Provider::Moonshot] {
            let mut request = Request::new(&Turn::default(), "policy", "");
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
                let mut request = Request::new(&Turn::default(), "policy", "");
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
            let turn = Turn {
                model: Some(model),
                thinking_level: Some(level),
                ..Turn::default()
            };
            let mut request = Request::new(&turn, "system", "context");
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
            let turn = Turn {
                model: Some(model),
                thinking_level: Some(level),
                ..Turn::default()
            };
            let body = provider.body(&Request::new(&turn, "policy", "")).unwrap();
            assert_eq!(body[field], expected, "{model}");
        }
        for model in ["claude-sonnet-4-6", "claude-opus-4-7"] {
            let turn = Turn {
                model: Some(model),
                thinking_level: Some("max"),
                ..Turn::default()
            };
            let body = Provider::Anthropic
                .body(&Request::new(&turn, "policy", ""))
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
            let turn = Turn {
                model: Some(model),
                thinking_level: Some("xhigh"),
                ..Turn::default()
            };
            let body = Provider::OpenAi
                .body(&Request::new(&turn, "policy", ""))
                .unwrap();
            assert_eq!(body["reasoning"], json!({"effort":"xhigh"}));
            assert_eq!(body["model"], model);
        }
    }

    // r[verify minds.remote]
    #[test]
    fn openai_responses_round_trip_with_stateless_tool_continuation() {
        let provider = Provider::OpenAi;
        let turn = Turn {
            messages: vec![Message::Text("user", "calculate")],
            model: Some("gpt-4.1-mini-2025-04-14"),
            ..Turn::default()
        };
        let mut request = Request::new(&turn, "policy", "project");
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
        assert_eq!(response.usage[&Value::sym("input_tokens")], Value::num(20.));
        let call = Call {
            started: false,
            id: "12345678",
            request_id: "abcdefgh",
            wire_id: response.calls[0].wire_id.as_deref().unwrap(),
            source: &response.calls[0].source,
        };
        request.messages.extend([
            Message::Call(call),
            Message::Replay {
                provider: response.replay.as_ref().unwrap().provider,
                data: &response.replay.as_ref().unwrap().data,
                count: 1,
            },
            Message::Result {
                call,
                status: "ok",
                output: "42".into(),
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
}
