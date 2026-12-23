//! Stream checkpoints and completed provider batches share the ordinary durable root.
mod remote;
mod tool;
use chrono::{DateTime, SecondsFormat, Utc};
use clave_core::{Outcome, Scope, Value, evaluate};
use futures::future::LocalBoxFuture;
use im::{OrdMap, Vector};
use std::collections::{HashSet, VecDeque};
use tool::Call;

type Map = OrdMap<Value, Value>;

fn string(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn map<const N: usize>(fields: [(&str, Value); N]) -> Map {
    fields
        .into_iter()
        .map(|(k, v)| (Value::sym(k), v))
        .collect()
}

fn text(v: &Value) -> Option<&str> {
    match v.datum() {
        Value::String(s) => Some(s),
        _ => None,
    }
}

fn symbol(v: &Value) -> Option<&str> {
    match v.datum() {
        Value::Symbol(s) => Some(s),
        _ => None,
    }
}

fn valid_id(s: &str) -> bool {
    s.len() == 8
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

#[derive(Clone, Debug, PartialEq)]
enum Message<'a> {
    Text(&'a str, &'a str),
    Replay {
        provider: &'a str,
        data: &'a str,
        count: usize,
    },
    Call(Call<'a>),
    Result {
        call: Call<'a>,
        status: &'a str,
        output: std::borrow::Cow<'a, str>,
    },
}

#[derive(Default)]
struct Turn<'a> {
    provider: Option<&'a str>,
    model: Option<&'a str>,
    thinking_level: Option<&'a str>,
    messages: Vec<Message<'a>>,
    calls: VecDeque<Call<'a>>,
    background: Vec<Call<'a>>,
    waiting_input: bool,
    startup: Option<(&'a str, &'a str)>,
    pending: bool,
    retryable: Option<&'a str>,
    paused: bool,
    ids: HashSet<String>,
}

// r[impl minds.events]
impl<'a> Turn<'a> {
    fn read(events: &'a Vector<Value>) -> Option<Self> {
        let mut turn = Self::default();
        let mut last_request = None;
        let mut response_start = 0;
        let mut handed_off = false;
        let mut finished_requests = HashSet::new();
        let mut assistant_request = None;
        let mut followups = Vec::new();
        let mut inline_batch = false;
        let mut results = Vec::new();
        for value in events {
            let Value::List(event) = value.datum() else {
                return None;
            };
            if event.len() != 4 {
                return None;
            }
            let id = text(&event[0])?;
            let at = DateTime::parse_from_rfc3339(text(&event[1])?).ok()?;
            if !valid_id(id) || at.offset().local_minus_utc() != 0 || !turn.ids.insert(id.into()) {
                return None;
            }
            let Value::Map(data) = event[3].datum() else {
                return None;
            };
            let field = |name| data.get(&Value::sym(name));
            let request = field("request_id").and_then(text);
            let kind = symbol(&event[2])?;
            let previous_failure = turn.retryable.take();
            if kind == "retry" {
                let target = text(field("failed_request_id")?)?;
                if previous_failure != Some(target) {
                    return None;
                }
                turn.pending = true;
                continue;
            }
            // Configuration is conversation metadata, including during a provider/tool handoff.
            // It changes subsequent requests without splitting an existing provider replay range.
            if kind == "child_spawn" {
                if !text(field("child")?).is_some_and(valid_id) {
                    return None;
                }
                continue;
            }
            if kind == "configure" {
                if let Some(v) = field("provider") {
                    turn.provider = Some(text(v)?);
                }
                if let Some(v) = field("model") {
                    turn.model = Some(text(v)?);
                }
                if let Some(v) = field("thinking_level") {
                    turn.thinking_level = Some(symbol(v)?);
                }
                continue;
            }
            // Store client messages immediately, but keep a provider's call and results adjacent on replay.
            let notice = kind == "tool_completion";
            if notice
                || (handed_off
                    && kind == "statement"
                    && request.is_none()
                    && symbol(field("role")?)? == "user")
            {
                let message = Message::Text(
                    if notice { "tool_completion" } else { "user" },
                    text(field("text")?)?,
                );
                if handed_off {
                    followups.push(message);
                } else {
                    turn.messages.push(message);
                    assistant_request = None;
                    turn.pending = true;
                    turn.paused = false;
                }
                continue;
            }
            if last_request != request {
                response_start = turn.messages.len();
                last_request = request;
            }
            if let Some(id) = field("request_id") {
                turn.ids.insert(text(id)?.into());
            }
            // r[impl minds.tool-handoff]
            if let Some(call) = turn.calls.front() {
                let legal = if handed_off {
                    !inline_batch && matches!(kind, "tool_start" | "tool_wait" | "tool_result")
                } else {
                    request == Some(call.request_id)
                        && matches!(kind, "tool_call" | "usage" | "finish")
                };
                if !legal {
                    return None;
                }
            }
            match kind {
                "startup" if turn.startup.is_none() => {
                    turn.startup = Some((text(field("system")?)?, text(field("context")?)?));
                }
                "statement" => {
                    let role = symbol(field("role")?)?;
                    turn.messages
                        .push(Message::Text(role, text(field("text")?)?));
                    match role {
                        "user" => {
                            assistant_request = None;
                            turn.pending = true;
                            turn.paused = false;
                        }
                        "assistant" => {
                            assistant_request = request.filter(|_| turn.pending);
                            turn.pending = false;
                        }
                        "system" => (),
                        _ => return None,
                    }
                }
                "tool_call" => {
                    let request = request?;
                    if (!turn.pending && assistant_request != Some(request))
                        || finished_requests.contains(request)
                        || turn.model.is_none()
                        || turn.thinking_level.is_none()
                        || turn.provider.and_then(Provider::named).is_none()
                        || text(field("tool")?)? != tool::CLAVE.name
                    {
                        return None;
                    }
                    // r[impl minds.tool-lifecycle] r[impl minds.tool-entry]
                    let status = field("status").map(symbol);
                    if !turn.calls.is_empty() && inline_batch != status.is_some() {
                        return None;
                    }
                    inline_batch = status.is_some();
                    let call = Call {
                        started: status == Some(Some("running")),
                        id,
                        wire_id: field("provider_call_id").and_then(text).unwrap_or(id),
                        request_id: request,
                        source: field("source_text")
                            .or_else(|| field("source"))
                            .and_then(text)?,
                    };
                    let result = field("result");
                    if let Some(marker) = field("background") {
                        let marker = symbol(marker)?;
                        if !matches!(marker, "running" | "queued")
                            || results.len() != turn.calls.len()
                        {
                            return None;
                        }
                        match status? {
                            Some("queued" | "running") => turn.background.push(call),
                            Some("ok" | "error") if result.is_some() => (),
                            _ => return None,
                        }
                        results.push(Message::Result {
                            call, status: "ok",
                            output: format!("Tool call {id} is {marker} in the background. Its result will follow.").into(),
                        });
                    } else {
                        match status {
                            None => (),
                            Some(Some("queued")) if result.is_none() => (),
                            Some(Some("running")) if results.len() == turn.calls.len() => (),
                            Some(Some(status @ ("ok" | "error")))
                                if results.len() == turn.calls.len() =>
                            {
                                let value = result?;
                                let output = if status == "error" {
                                    text(value)?.into()
                                } else {
                                    clave_core::write_source(value).ok()?.into()
                                };
                                results.push(Message::Result {
                                    call,
                                    status,
                                    output,
                                });
                            }
                            _ => return None,
                        }
                    }
                    turn.calls.push_back(call);
                    turn.messages.push(Message::Call(call));
                }
                "tool_start" | "tool_wait" => {
                    let call = turn.calls.front_mut()?;
                    if call.started || text(field("call_id")?)? != call.id {
                        return None;
                    }
                    call.started = true;
                }
                "tool_result" => {
                    let call = turn.calls.pop_front()?;
                    if text(field("call_id")?)? != call.id
                        || text(field("request_id")?)? != call.request_id
                    {
                        return None;
                    }
                    let status = symbol(field("status")?)?;
                    if !matches!(status, "ok" | "error") {
                        return None;
                    }
                    turn.messages.push(Message::Result {
                        call,
                        status,
                        output: text(field("output")?)?.into(),
                    });
                    if turn.calls.is_empty() {
                        handed_off = false;
                        turn.messages.append(&mut followups);
                    }
                }
                "finish" => {
                    if let Some(data) = field("replay").and_then(text) {
                        let count = turn.messages.len() - response_start;
                        turn.messages.push(Message::Replay {
                            provider: text(field("replay_provider")?)?,
                            data,
                            count,
                        });
                    }
                    let reason = symbol(field("reason")?)?;
                    if let Some(request) = request
                        && !finished_requests.insert(request)
                    {
                        return None;
                    }
                    if reason == "provider_error" {
                        turn.retryable = request;
                    }
                    let open_turn =
                        turn.pending || (request.is_some() && request == assistant_request);
                    assistant_request = None;
                    handed_off = reason == "tool_use" && !turn.calls.is_empty();
                    if !handed_off && !turn.calls.is_empty() {
                        return None;
                    }
                    if handed_off && inline_batch {
                        // Provider replay describes the whole assistant batch. Emit its ordered results afterwards.
                        turn.calls.drain(..results.len());
                        turn.messages.append(&mut results);
                    }
                    turn.paused = open_turn && reason == "pause_turn";
                    turn.pending = turn.paused || handed_off;
                    handed_off &= !turn.calls.is_empty();
                }
                "thinking" | "usage" | "stream" | "stream_start" | "stream_delta" => (),
                _ => return None,
            }
        }
        turn.waiting_input = !followups.is_empty();
        (turn.calls.is_empty() || handed_off).then_some(turn)
    }

    fn fresh_id(&mut self) -> String {
        loop {
            let id = random_id();
            if self.ids.insert(id.clone()) {
                return id;
            }
        }
    }
}

fn random_id() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..8)
        .map(|_| ALPHABET[fastrand::usize(..ALPHABET.len())] as char)
        .collect()
}

fn event(id: &str, kind: &str, data: Map) -> Value {
    Value::list([
        string(id),
        string(&Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)),
        Value::sym(kind),
        Value::Map(data),
    ])
}

// The caller has created or validated this event envelope. Mutating through the persistent
// vector copies its path while keeping the event identity and all earlier roots intact.
fn last_payload(history: &mut Vector<Value>) -> &mut Map {
    fn mutable_datum(value: &mut Value) -> &mut Value {
        if matches!(value, Value::Source(_)) {
            *value = value.clone().into_datum();
        }
        value
    }
    let Value::List(last) = mutable_datum(history.back_mut().expect("expected stream event"))
    else {
        unreachable!("expected stream event")
    };
    let Value::Map(data) = mutable_datum(&mut last[3]) else {
        unreachable!("expected stream payload")
    };
    data
}

fn part_key(channel: &str, index: usize) -> Value {
    Value::list([Value::sym(channel), Value::num(index as f64)])
}

// A host registry read addresses the global binding even when a caller shadows its symbol.
async fn demand_global(scope: Scope, name: &str) -> Result<(Scope, Option<Value>), String> {
    match scope.global(name) {
        Some(value @ Value::Volatile(_)) => {
            let (scope, value) = evaluate(scope, value).await?;
            Ok((scope, Some(value)))
        }
        value => Ok((scope, value)),
    }
}

// r[impl minds.startup]
async fn startup(
    scope: &Scope,
    event_id: &str,
    mind_id: &Value,
    bindings: &[Value],
) -> Result<Value, String> {
    let (system, hook) = match bindings {
        [system, hook] => (system.clone(), Some(hook.clone())),
        // Earlier preludes and hand-built histories supply no captured bindings.
        [] => {
            let (scope, system) = demand_global(scope.clone(), "SYSTEM.md").await?;
            let (_, hook) = demand_global(scope, "mind/on-startup").await?;
            (
                system.unwrap_or_else(|| string("minimal system prompt")),
                hook,
            )
        }
        _ => return Err("expected a system prompt and a startup function".into()),
    };
    if !matches!(system.datum(), Value::String(_)) {
        return Err("SYSTEM.md must be a string".into());
    }
    let context = match hook.map(Value::into_datum) {
        None => string(""),
        Some(Value::Function(f)) if !f.is_macro() => {
            let argument = f.accepts_another_argument().then(|| mind_id.clone());
            let call = Value::list(std::iter::once(Value::Function(f)).chain(argument));
            let (_, value) = evaluate(scope.isolated(), call).await?;
            if !matches!(value.datum(), Value::String(_)) {
                return Err("mind/on-startup must return a string".into());
            }
            value
        }
        _ => return Err("mind/on-startup must be a function".into()),
    };
    Ok(event(
        event_id,
        "startup",
        map([("system", system), ("context", context)]),
    ))
}

// r[impl minds.startup]
pub(crate) async fn upgrade_hooks(mut root: Scope, host: &Scope) -> Result<Scope, String> {
    let names = ["on-halt", "mind/replace-history"];
    if root.global("mind/new").is_none() {
        return Ok(root);
    }
    let defaults = clave_core::eval::run(host.clone(), clave_core::PRELUDE)
        .await?
        .0;
    const OLD: &str = r###"(fn ()
    (let bullet (fn (name)
          (let entry (get-or skills name {}))
          (string-append "\n- " (symbol->string name) ": " (get-or entry 'description ""))))
    (apply string-append (cons "## Skills" (map bullet (keys skills)))))"###;
    if let Some(value @ Value::Function(_)) = root.global("mind/on-startup")
        && clave_core::read(&clave_core::write_source(&value)?)? == clave_core::read(OLD)?
    {
        root = root.with_binding(
            "mind/on-startup",
            defaults.global("mind/on-startup").unwrap(),
        )?;
    }
    let mut added = vec![];
    for name in names {
        if root.global(name).is_none() {
            root = root.with_binding(
                name,
                defaults
                    .global(name)
                    .ok_or("missing bundled mind hook binding")?,
            )?;
            added.push(Value::sym(name));
        }
    }
    if let Some(Value::Map(mut keep)) = root.global("clave-gc-keep") {
        let key = string("state");
        if let Some(Value::List(group)) = keep.get_mut(&key) {
            group.extend(added);
            root = root.with_binding("clave-gc-keep", Value::Map(keep))?;
        }
    }
    Ok(root)
}

pub(crate) fn host() -> Result<Scope, String> {
    Scope::initial().with_binding("mind/record", Value::Native("mind/record".into(), record))
}

fn configuration(provider: &str, model: &str, level: &str) -> Map {
    map([
        ("provider", string(provider)),
        ("model", string(model)),
        ("thinking_level", Value::sym(level)),
    ])
}

async fn initial_history(
    scope: &Scope,
    minds: &Map,
    config: Map,
    bindings: &[Value],
    message: Option<&str>,
) -> Result<(Value, Vector<Value>), String> {
    let id = loop {
        let id = string(&random_id());
        if !minds.contains_key(&id) {
            break id;
        }
    };
    let mut turn = Turn::default();
    let mut events = Vector::unit(event(&turn.fresh_id(), "configure", config));
    events.push_back(startup(scope, &turn.fresh_id(), &id, bindings).await?);
    if let Some(text) = message {
        events.push_back(event(
            &turn.fresh_id(),
            "statement",
            map([("role", Value::sym("user")), ("text", string(text))]),
        ));
    }
    Ok((id, events))
}

// r[impl minds.commands]
fn record(mut scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        let mut args = Vec::with_capacity(forms.len());
        for form in forms {
            let (next, value) = evaluate(scope, form).await?;
            scope = next;
            args.push(value.into_datum());
        }
        let failed = |reason: &str| Value::list([Value::sym("error"), string(reason)]);
        if args.first() == Some(&Value::sym("set-current-model")) {
            let Some(owner) = tool::owner(&scope).cloned() else {
                return Ok((scope, failed("no current mind")));
            };
            args[0] = Value::sym("set-model");
            args.insert(1, owner);
        }
        let (scope, minds) = demand_global(scope, "minds").await?;
        let Some(Value::Map(mut minds)) = minds.map(Value::into_datum) else {
            return Err("mind/record requires a global minds map".into());
        };
        let (id, history, result) = match args.as_slice() {
            [Value::Symbol(kind), Value::String(model), bindings @ ..] if kind == "configure" => {
                if tool::owner(&scope).is_some() {
                    return Ok((scope, failed("use mind/spawn to create a child")));
                }
                let (provider, bindings) = match bindings {
                    [_, _, Value::String(provider)] => (provider.as_str(), &bindings[..2]),
                    _ => ("test", bindings),
                };
                let Some(level) = clave_core::model_catalog::initial_level(provider, model) else {
                    return Ok((scope, failed("unsupported provider or model")));
                };
                let (id, history) = initial_history(
                    &scope,
                    &minds,
                    configuration(provider, model, level),
                    bindings,
                    None,
                )
                .await?;
                (id.clone(), history.into(), id)
            }
            // r[impl minds.child]
            [
                Value::Symbol(kind),
                Value::Symbol(p),
                Value::Symbol(m),
                Value::Symbol(l),
                message,
            ] if kind == "spawn" => {
                let Some(owner) = tool::owner(&scope).cloned() else {
                    return Ok((scope, failed("no current mind")));
                };
                let Some(Value::List(parent)) = minds.get(&owner).map(Value::datum) else {
                    return Ok((scope, failed("unknown parent mind")));
                };
                let Some(mut parent_turn) = Turn::read(parent) else {
                    return Ok((scope, failed("invalid parent history")));
                };
                if clave_core::model_catalog::ModelConfig::lookup(p, m, l).is_none() {
                    return Ok((scope, failed("unsupported child configuration")));
                }
                if let Err(reason) = tool::check_selection(&scope, &owner, p, m, l) {
                    return Ok((scope, failed(&reason)));
                }
                let message = match message {
                    Value::String(s) => Some(s.as_str()),
                    Value::List(xs) if xs.is_empty() => None,
                    _ => return Err("child message must be a string or ()".into()),
                };
                let mut config = configuration(p, m, l);
                config.insert(Value::sym("parent_id"), owner.clone());
                let (child, events) = initial_history(&scope, &minds, config, &[], message).await?;
                let history = Value::List(events.into());
                tool::permit_child(&scope, &child, &history)?;
                let mut parent = parent.clone();
                let mut payload = configuration(p, m, l);
                payload.insert(Value::sym("child"), child.clone());
                parent.push_back(event(&parent_turn.fresh_id(), "child_spawn", payload));
                minds.insert(child.clone(), history);
                (owner, parent, Value::list([Value::sym("ok"), child]))
            }
            // r[impl minds.set-model] r[impl minds.model-change]
            [Value::Symbol(kind), id @ Value::String(_), operands @ ..]
                if matches!(kind.as_str(), "statement" | "set-model" | "retry") =>
            {
                let Some(history) = minds.get(id) else {
                    return Ok((scope, failed("unknown mind")));
                };
                let Value::List(events) = history.datum() else {
                    return Ok((scope, failed("invalid mind history")));
                };
                let Some(mut turn) = Turn::read(events) else {
                    return Ok((scope, failed("invalid mind history")));
                };
                let event_id = turn.fresh_id();
                let (event_kind, payload, result) = match (kind.as_str(), operands) {
                    ("retry", [Value::String(target)]) => {
                        if turn.retryable != Some(target.as_str()) {
                            return Ok((scope, failed("request is not the latest failed turn")));
                        }
                        (
                            "retry",
                            map([("failed_request_id", string(target))]),
                            string(&event_id),
                        )
                    }
                    ("statement", [Value::String(msg)]) => (
                        "statement",
                        map([("role", Value::sym("user")), ("text", string(msg))]),
                        string(&event_id),
                    ),
                    ("set-model", [Value::Symbol(p), Value::Symbol(m), Value::Symbol(l)]) => {
                        if clave_core::model_catalog::ModelConfig::lookup(p, m, l).is_none() {
                            return Ok((
                                scope,
                                failed("unsupported provider, model or thinking level"),
                            ));
                        }
                        if let Err(reason) = tool::check_selection(&scope, id, p, m, l) {
                            return Ok((scope, failed(&reason)));
                        }
                        ("configure", configuration(p, m, l), Value::list([]))
                    }
                    _ => return Err("invalid mind/record operation or operands".into()),
                };
                let mut updated = events.clone();
                updated.push_back(event(&event_id, event_kind, payload));
                (id.clone(), updated, Value::list([Value::sym("ok"), result]))
            }
            // r[impl minds.halt]
            [
                Value::Symbol(kind),
                id @ Value::String(_),
                Value::List(history),
            ] if kind == "replace-history" => {
                if !minds.contains_key(id) {
                    return Ok((scope, failed("unknown mind")));
                }
                (
                    id.clone(),
                    history.clone(),
                    Value::list([Value::sym("ok"), id.clone()]),
                )
            }
            _ => return Err("invalid mind/record operation or operands".into()),
        };
        minds.insert(id, Value::List(history));
        Ok((scope.with_binding("minds", Value::Map(minds))?, result))
    })
}

struct Request<'a> {
    messages: Vec<Message<'a>>,
    tools: &'static [tool::ToolDefinition],
    model: Option<&'a str>,
    thinking_level: Option<&'a str>,
    paused: bool,
}

// r[impl minds.startup]
impl<'a> Request<'a> {
    fn new(turn: &Turn<'a>, system: &'a str, context: &'a str) -> Self {
        let mut messages = vec![Message::Text("system", system)];
        if !context.is_empty() {
            messages.push(Message::Text("user", context));
        }
        messages.extend_from_slice(&turn.messages);
        Self {
            messages,
            tools: &[tool::CLAVE],
            model: turn.model,
            thinking_level: turn.thinking_level,
            paused: turn.paused,
        }
    }
}

struct ProviderCall {
    source: String,
    wire_id: Option<String>,
}

struct ProviderReplay {
    provider: &'static str,
    data: String,
}

struct Response {
    calls: Vec<ProviderCall>,
    summary: Option<String>,
    answer: Option<String>,
    usage: Map,
    reason: &'static str,
    raw_reason: String,
    replay: Option<ProviderReplay>,
}

type Emit<'a> = dyn FnMut(&str, usize, &str) -> Result<(), String> + 'a;

// r[impl minds.provider]
trait InferenceProvider {
    async fn infer(&self, turn: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String>;
}

enum Provider {
    Test,
    Remote(remote::Provider),
}

impl Provider {
    fn named(name: &str) -> Option<Self> {
        match name {
            "test" => Some(Self::Test),
            name => remote::Provider::named(name).map(Self::Remote),
        }
    }
}

impl InferenceProvider for Provider {
    async fn infer(&self, request: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String> {
        match self {
            Self::Test => TestProvider.infer(request, emit).await,
            Self::Remote(provider) => provider.infer(request, emit).await,
        }
    }
}

struct TestProvider;

impl InferenceProvider for TestProvider {
    async fn infer(&self, turn: &Request<'_>, emit: &mut Emit<'_>) -> Result<Response, String> {
        let pause = turn.model == Some("pause-once") && !turn.paused;
        let prompt = turn.messages.iter().rev().find_map(|m| match m {
            Message::Text("user" | "tool_completion", prompt) => Some(*prompt),
            _ => None,
        });
        let (calls, answer) = if turn.model == Some("tool") && turn.tools.contains(&tool::CLAVE) {
            tool::test_response(&turn.messages)
        } else {
            (vec![], prompt.filter(|_| !pause).map(str::to_owned))
        };
        for (index, source) in calls.iter().enumerate() {
            emit(
                "tool_arguments",
                index,
                &serde_json::json!({"source": source}).to_string(),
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
                    // Synthetic tokens arrive without network awaits. Let the server deliver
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
            usage: map([(
                "cost",
                Value::Map(map([
                    ("currency", string("USD")),
                    ("micros", Value::num(0.)),
                    ("source", Value::sym("reported")),
                ])),
            )]),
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

// r[impl minds.scheduler] r[impl minds.events] r[impl minds.streaming]
#[cfg(test)]
pub(crate) async fn next(
    scope: &Scope,
    mut save: impl FnMut(Scope) -> Result<(), String>,
) -> Result<Option<Scope>, String> {
    next_live(scope, &mut save, None).await
}

/// The scheduler revisits pending roots on driver completion. Reading an unfinished mind map must leave it alone.
pub(crate) fn ready_minds(scope: &Scope) -> Option<Map> {
    let value = match scope.global("minds")? {
        Value::Volatile(job) => job.terminal()?.ok()?,
        value => value,
    };
    match value.into_datum() {
        Value::Map(minds) => Some(minds),
        _ => None,
    }
}

fn active_stream(event: &Value) -> Option<&Map> {
    let Value::List(fields) = event.datum() else {
        return None;
    };
    if fields.get(2).and_then(symbol) != Some("stream") {
        return None;
    }
    let Value::Map(payload) = fields.get(3)?.datum() else {
        return None;
    };
    (payload.get(&Value::sym("status")).and_then(symbol) == Some("active")).then_some(payload)
}

// Only the active stream envelope has a recovery protocol. Aliases elsewhere keep the ordinary restart semantics.
// r[impl minds.stream-volatile]
pub(crate) fn durable_state(root: &Scope) -> Result<String, String> {
    durable_scope(root)?.write_state()
}

pub(crate) fn durable_scope(root: &Scope) -> Result<Scope, String> {
    let Some(minds) = ready_minds(root) else {
        return Ok(root.clone());
    };
    let mut registry = minds.clone();
    for (id, history) in &minds {
        let Value::List(events) = history.datum() else {
            continue;
        };
        let mut concrete = events.clone();
        for (i, event) in events.iter().enumerate() {
            if let Some(payload) = active_stream(event)
                && let Some(Value::Map(parts)) = payload.get(&Value::sym("parts")).map(Value::datum)
            {
                let mut durable = parts.clone();
                for (key, value) in parts {
                    if let Value::Volatile(job) = value
                        && let Some(prefix) = job.published_sample()
                    {
                        durable.insert(key.clone(), prefix);
                    }
                }
                if !durable.ptr_eq(parts) {
                    let Value::List(fields) = event.datum() else {
                        unreachable!()
                    };
                    concrete.set(
                        i,
                        Value::List(
                            fields
                                .update(
                                    3,
                                    Value::Map(
                                        payload.update(Value::sym("parts"), Value::Map(durable)),
                                    ),
                                )
                                .into(),
                        ),
                    );
                }
            }
        }
        if !concrete.ptr_eq(events) {
            registry.insert(id.clone(), Value::List(concrete));
        }
    }
    if registry.ptr_eq(&minds) {
        Ok(root.clone())
    } else {
        root.clone().with_binding("minds", Value::Map(registry))
    }
}

pub(crate) type ToolCommit = Box<dyn FnOnce(&Scope) -> Result<Scope, String>>;
pub(crate) type ToolJob = LocalBoxFuture<'static, ToolCommit>;
type ActiveCalls = std::rc::Rc<std::cell::RefCell<HashSet<(String, String)>>>;

#[derive(Clone)]
pub(crate) struct LiveTool {
    pub jobs: tokio::sync::mpsc::UnboundedSender<ToolJob>,
    pub active: ActiveCalls,
    pub latest: tokio::sync::watch::Receiver<Scope>,
    pub accepting: tokio::sync::watch::Sender<bool>,
}

// r[impl minds.checkpoint-isolation]
// Compare the previous version of this history, then replace it in the latest registry.
struct HistoryCheckpoint<'a> {
    scope: &'a Scope,
    live: Option<&'a LiveTool>,
    mind: &'a Value,
    previous: Value,
}

impl HistoryCheckpoint<'_> {
    // Ordinary edits invalidate a captured request. Model selections after its stream envelope
    // can be retained in their original positions while that request finishes against its captured input.
    fn additions(&self, current: Option<&Value>) -> Option<Vector<Value>> {
        let current = current?;
        if current == &self.previous {
            return Some(Vector::new());
        }
        let (Value::List(previous), Value::List(current)) =
            (self.previous.datum(), current.datum())
        else {
            return None;
        };
        active_stream(previous.back()?)?;
        if current.len() <= previous.len()
            || !previous.iter().eq(current.iter().take(previous.len()))
        {
            return None;
        }
        let suffix = current.skip(previous.len());
        if !suffix.iter().all(|v| {
            matches!(v.datum(), Value::List(fields)
            if fields.get(2).and_then(symbol) == Some("configure"))
        }) {
            return None;
        }
        Turn::read(current)?;
        Some(suffix)
    }

    fn update(&mut self, mut events: clave_core::List) -> Result<Option<Scope>, String> {
        let root = self
            .live
            .map_or_else(|| self.scope.clone(), |live| live.latest.borrow().clone());
        let Some(minds) = ready_minds(&root) else {
            return Ok(None);
        };
        let additions = if self.live.is_some() {
            let Some(additions) = self.additions(minds.get(self.mind)) else {
                return Ok(None);
            };
            additions
        } else {
            Vector::new()
        };
        let previous = std::mem::replace(&mut self.previous, Value::List(events.clone()));
        if !additions.is_empty() {
            let Value::List(before) = previous.datum() else {
                unreachable!()
            };
            let terminal = events.split_off(before.len());
            events.append(additions);
            events.append(terminal);
        }
        root.with_binding(
            "minds",
            Value::Map(minds.update(self.mind.clone(), Value::List(events))),
        )
        .map(Some)
    }
}

async fn run_halt(root: &Scope, id: &Value) -> Result<Scope, String> {
    let scope = tool::restricted(root.isolated(), id, false);
    let (scope, hook) = demand_global(scope, "on-halt").await?;
    let Some(Value::Function(hook)) = hook.map(Value::into_datum) else {
        return Err("on-halt must be a function".into());
    };
    if hook.is_macro() {
        return Err("on-halt must be a function".into());
    }
    let form = Value::list([Value::Function(hook), id.clone()]);
    let (next, _) = clave_core::eval::run_form(scope, form).await?;
    Ok(next)
}

pub(crate) async fn next_live(
    scope: &Scope,
    mut save: impl FnMut(Scope) -> Result<(), String>,
    live: Option<&LiveTool>,
) -> Result<Option<Scope>, String> {
    let Some(minds) = ready_minds(scope) else {
        return Ok(None);
    };
    if let Some(next) = tool::next(scope, &minds, &mut save, live).await? {
        return Ok(Some(next));
    }
    for (id, history) in &minds {
        let Value::List(events) = history.datum() else {
            continue;
        };
        if !text(id).is_some_and(valid_id) {
            continue;
        }
        let Some(mut turn) = Turn::read(events) else {
            continue;
        };
        let mut checkpoint = HistoryCheckpoint {
            scope,
            live,
            mind: id,
            previous: history.clone(),
        };
        // A client may append to an active history. Close the interrupted stream at its original position
        // so that subsequent user statements can still open a new turn, including after a process restart.
        if let Some((i, request)) = events.iter().enumerate().find_map(|(i, event)| {
            Some((
                i,
                active_stream(event)?
                    .get(&Value::sym("request_id"))?
                    .clone(),
            ))
        }) {
            let mut updated = events.clone();
            let Value::List(fields) = events[i].datum() else {
                unreachable!()
            };
            let payload = active_stream(&events[i])
                .unwrap()
                .update(Value::sym("status"), Value::sym("interrupted"));
            updated.set(i, Value::List(fields.update(3, Value::Map(payload)).into()));
            let already_finished = events.iter().any(|event| {
                matches!(event.datum(), Value::List(fields) if fields.get(2).and_then(symbol) == Some("finish")
                    && matches!(fields.get(3).map(Value::datum), Some(Value::Map(payload))
                        if payload.get(&Value::sym("request_id")) == Some(&request)))
            });
            if !already_finished {
                updated.insert(
                    i + 1,
                    event(
                        &turn.fresh_id(),
                        "finish",
                        map([
                            ("request_id", request),
                            ("reason", Value::sym("interrupted")),
                            (
                                "detail",
                                string("inference interrupted before its terminal batch"),
                            ),
                        ]),
                    ),
                );
            }
            return checkpoint.update(updated);
        }
        if let Some(Value::List(last)) = events.back().map(Value::datum)
            && matches!(symbol(&last[2]), Some("stream_start" | "stream_delta"))
            && let Value::Map(payload) = last[3].datum()
            && let Some(request) = payload.get(&Value::sym("request_id"))
        {
            let mut updated = events.clone();
            updated.push_back(event(
                &turn.fresh_id(),
                "finish",
                map([
                    ("request_id", request.clone()),
                    ("reason", Value::sym("interrupted")),
                    ("detail", string("server restarted during inference")),
                ]),
            ));
            return checkpoint.update(updated);
        }
        if !turn.pending
            || !turn.calls.is_empty()
            || turn.model.is_none()
            || turn.thinking_level.is_none()
            || !turn
                .messages
                .iter()
                .any(|m| matches!(m, Message::Text("user", _)))
        {
            continue;
        }
        let Some(provider) = turn.provider.and_then(Provider::named) else {
            continue;
        };
        let mut updated = events.clone();
        let Some((system, context)) = turn.startup else {
            let event_id = turn.fresh_id();
            let initial = startup(scope, &event_id, id, &[])
                .await
                .unwrap_or_else(|reason| {
                    event(
                        &event_id,
                        "finish",
                        map([
                            ("reason", Value::sym("startup_error")),
                            ("detail", Value::String(reason)),
                        ]),
                    )
                });
            updated.push_back(initial);
            return checkpoint.update(updated);
        };
        let input = Request::new(&turn, system, context);
        let request = string(&turn.fresh_id());
        updated.push_back(event(
            &turn.fresh_id(),
            "stream",
            map([
                ("request_id", request.clone()),
                ("status", Value::sym("active")),
                ("parts", Value::Map(Map::new())),
            ]),
        ));
        let mut streams = std::collections::BTreeMap::new();
        let Some(start) = checkpoint.update(updated.clone())? else {
            return Ok(None);
        };
        save(start)?;
        let checkpoint = std::cell::RefCell::new(checkpoint);
        let changed = async {
            if let Some(live) = live {
                let mut roots = live.latest.clone();
                let _ = roots
                    .wait_for(|root| {
                        checkpoint
                            .borrow()
                            .additions(ready_minds(root).as_ref().and_then(|m| m.get(id)))
                            .is_none()
                    })
                    .await;
            } else {
                std::future::pending::<()>().await;
            }
        };
        let mut stale = false;
        let mut storage_error = None;
        let mut emit = |channel: &str, index: usize, delta: &str| {
            if delta.is_empty() {
                return Ok(());
            }
            let Some(Value::Map(parts)) = last_payload(&mut updated).get_mut(&Value::sym("parts"))
            else {
                unreachable!("new streams have a parts map")
            };
            let (publisher, prefix) =
                streams
                    .entry((channel.to_owned(), index))
                    .or_insert_with(|| {
                        let publisher = clave_core::eval::Publisher::new(string(""));
                        parts.insert(part_key(channel, index), publisher.value());
                        (publisher, String::new())
                    });
            prefix.push_str(delta);
            publisher.publish(string(prefix));
            match checkpoint.borrow_mut().update(updated.clone())? {
                Some(root) => save(root).inspect_err(|e| storage_error = Some(e.clone())),
                None => {
                    stale = true;
                    Err("inference history replaced".into())
                }
            }
        };
        if let Some(live) = live {
            live.accepting.send_replace(true);
        }
        let response = tokio::select! {
            biased;
            _ = changed => None,
            result = provider.infer(&input, &mut emit) => Some(result),
        };
        if let Some(live) = live {
            live.accepting.send_replace(false);
        }
        if let Some(error) = storage_error {
            return Err(error);
        }
        let Some(response) = response.filter(|_| !stale) else {
            for (_, (publisher, prefix)) in streams {
                publisher.finish(Value::String(prefix));
            }
            return Ok(None);
        };
        let status = if response.is_ok() {
            "complete"
        } else {
            "provider_error"
        };
        let payload = last_payload(&mut updated);
        payload.insert(
            Value::sym("parts"),
            Value::Map(
                streams
                    .iter()
                    .map(|((channel, index), (_, prefix))| {
                        (part_key(channel, *index), string(prefix))
                    })
                    .collect(),
            ),
        );
        payload.insert(Value::sym("status"), Value::sym(status));
        // Users may have allocated configuration event IDs while the provider was running.
        // Reserve these before minting IDs for the assistant's completed response batch.
        if let Some(live) = live {
            let current = ready_minds(&live.latest.borrow());
            let Some(extra) = checkpoint
                .borrow()
                .additions(current.as_ref().and_then(|m| m.get(id)))
            else {
                return Ok(None);
            };
            for config in extra {
                if let Value::List(fields) = config.datum()
                    && let Some(id) = fields.front().and_then(text)
                {
                    turn.ids.insert(id.to_owned());
                }
            }
        }
        let mut append = |kind, mut data: Map| {
            data.insert(Value::sym("request_id"), request.clone());
            updated.push_back(event(&turn.fresh_id(), kind, data));
        };
        let halted = response.as_ref().is_ok_and(|r| r.reason == "end_turn");
        match response {
            Err(error) => append(
                "finish",
                map([
                    ("reason", Value::sym("provider_error")),
                    ("detail", string(&error)),
                ]),
            ),
            Ok(response) => {
                if let Some(summary) = response.summary {
                    append("thinking", map([("text", Value::String(summary))]));
                }
                if let Some(answer) = response.answer {
                    append(
                        "statement",
                        map([
                            ("role", Value::sym("assistant")),
                            ("text", Value::String(answer)),
                        ]),
                    );
                }
                for ProviderCall { source, wire_id } in response.calls {
                    let mut data = map([
                        ("tool", string(tool::CLAVE.name)),
                        ("status", Value::sym("queued")),
                        (
                            "source",
                            clave_core::read(&source)
                                .map(Value::source)
                                .unwrap_or_else(|_| string(&source)),
                        ),
                        ("source_text", Value::String(source)),
                    ]);
                    if let Some(id) = wire_id {
                        data.insert(Value::sym("provider_call_id"), string(&id));
                    }
                    append("tool_call", data);
                }
                append("usage", response.usage);
                let mut finish = map([
                    ("reason", Value::sym(response.reason)),
                    ("raw_reason", string(&response.raw_reason)),
                ]);
                if let Some(replay) = response.replay {
                    finish.insert(Value::sym("replay"), Value::String(replay.data));
                    finish.insert(Value::sym("replay_provider"), string(replay.provider));
                }
                append("finish", finish);
            }
        }
        let mut checkpoint = checkpoint.into_inner();
        let previous = checkpoint.previous.clone();
        let Some(terminal) = checkpoint.update(updated.clone())? else {
            return Ok(None);
        };
        for (_, (publisher, prefix)) in streams {
            publisher.finish(Value::String(prefix));
        }
        if !halted || terminal.global("on-halt").is_none() {
            return Ok(Some(terminal));
        }
        // r[impl minds.halt-dispatch] r[impl minds.halt]
        // Keep the terminal batch private until the hook finishes. Background jobs can advance the live root.
        let hook = run_halt(&terminal, id).await;
        checkpoint.previous = previous.clone();
        let Some(latest) = checkpoint.update(updated.clone())? else {
            return Ok(None);
        };
        match hook.and_then(|after| tool::tool_updates(id, &latest, &terminal, &after, None)) {
            Ok(next) => return Ok(Some(next)),
            Err(reason) => {
                last_payload(&mut updated).insert(Value::sym("halt_error"), string(&reason));
                checkpoint.previous = previous;
                return checkpoint.update(updated);
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.tool-lifecycle] r[verify minds.tool-entry]
    #[test]
    fn inline_batch_replays_calls_then_literal_results_after_handoff() {
        let call = |id, source, status, result: Option<Value>| {
            let mut data = map([
                ("tool", string("clave")),
                ("request_id", string("request1")),
                ("source_text", string(source)),
                ("status", Value::sym(status)),
            ]);
            if let Some(result) = result {
                data.insert(Value::sym("result"), result);
            }
            event(id, "tool_call", data)
        };
        let mut history: Vector<Value> = [
            event(
                "config01",
                "configure",
                map([
                    ("provider", string("test")),
                    ("model", string("tool")),
                    ("thinking_level", Value::sym("none")),
                ]),
            ),
            event(
                "user0001",
                "statement",
                map([("role", Value::sym("user")), ("text", string("input"))]),
            ),
            call("call0001", "x", "ok", Some(Value::list([Value::num(7.)]))),
            call("call0002", "y", "error", Some(string("missing"))),
        ]
        .into_iter()
        .collect();
        assert!(Turn::read(&history).is_none());
        history.push_back(event(
            "finish01",
            "finish",
            map([
                ("request_id", string("request1")),
                ("reason", Value::sym("tool_use")),
            ]),
        ));
        let turn = Turn::read(&history).unwrap();
        assert!(turn.pending && turn.calls.is_empty());
        assert!(
            matches!(turn.messages.as_slice(), [Message::Text("user", _), Message::Call(_), Message::Call(_),
            Message::Result { status: "ok", output: ok, .. }, Message::Result {status: "error", output: err, ..}]
            if ok == "'(7)" && err == "missing")
        );
        history.set(2, call("call0001", "x", "queued", None));
        assert!(
            Turn::read(&history).is_none(),
            "terminal result followed an unfinished predecessor"
        );
        history.set(3, call("call0002", "y", "queued", None));
        let turn = Turn::read(&history).unwrap();
        assert_eq!(turn.calls.len(), 2);
        assert!(!turn.calls.front().unwrap().started);
    }

    // r[verify minds.checkpoint-isolation]
    #[test]
    fn a_stale_provider_batch_cannot_recreate_a_deleted_or_replaced_history() {
        let mind = string("mind0001");
        let history = Value::list([string("original")]);
        let original = Scope::initial()
            .with_binding(
                "minds",
                Value::Map([(mind.clone(), history.clone())].into_iter().collect()),
            )
            .unwrap();
        let (published, latest) = tokio::sync::watch::channel(original.clone());
        let live = LiveTool {
            active: Default::default(),
            jobs: tokio::sync::mpsc::unbounded_channel().0,
            latest,
            accepting: tokio::sync::watch::channel(false).0,
        };
        for newer in [
            Map::new(),
            [(mind.clone(), Value::list([string("replacement")]))]
                .into_iter()
                .collect(),
        ] {
            published.send_replace(
                original
                    .clone()
                    .with_binding("minds", Value::Map(newer))
                    .unwrap(),
            );
            let mut checkpoint = HistoryCheckpoint {
                scope: &original,
                live: Some(&live),
                mind: &mind,
                previous: history.clone(),
            };
            assert!(
                checkpoint
                    .update([string("stale")].into_iter().collect())
                    .unwrap()
                    .is_none()
            );
        }
    }

    // r[verify minds.startup]
    #[test]
    fn provider_request_places_project_context_before_conversation() {
        let turn = Turn {
            messages: vec![
                Message::Text("user", "question"),
                Message::Text("assistant", "answer"),
            ],
            ..Turn::default()
        };
        assert_eq!(
            Request::new(&turn, "policy", "project").messages,
            [
                Message::Text("system", "policy"),
                Message::Text("user", "project"),
                Message::Text("user", "question"),
                Message::Text("assistant", "answer")
            ]
        );
        assert_eq!(
            Request::new(&turn, "policy", "").messages,
            [
                Message::Text("system", "policy"),
                Message::Text("user", "question"),
                Message::Text("assistant", "answer")
            ]
        );
    }
}

#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_TOOL_BUDGET: std::time::Duration;
}
