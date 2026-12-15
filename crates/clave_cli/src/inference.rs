//! Provider calls live outside Lisp evaluation. Each completed request becomes one durable root update.
use chrono::{DateTime, SecondsFormat, Utc};
use clave_core::{Outcome, Scope, Value, evaluate};
use futures::future::LocalBoxFuture;
use im::{OrdMap, Vector};
use std::collections::HashSet;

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
    match v {
        Value::String(s) => Some(s),
        _ => None,
    }
}

fn symbol(v: &Value) -> Option<&str> {
    match v {
        Value::Symbol(s) => Some(s),
        _ => None,
    }
}

fn valid_id(s: &str) -> bool {
    s.len() == 8
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

#[derive(Default)]
struct Turn<'a> {
    provider: Option<&'a str>,
    model: Option<&'a str>,
    thinking_level: Option<&'a str>,
    statements: Vec<(&'a str, &'a str)>,
    pending: bool,
    paused: bool,
    ids: HashSet<String>,
}

// r[impl minds.events]
impl<'a> Turn<'a> {
    fn read(events: &'a Vector<Value>) -> Option<Self> {
        let mut turn = Self::default();
        for value in events {
            let Value::List(event) = value else {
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
            let Value::Map(data) = &event[3] else {
                return None;
            };
            let field = |name| data.get(&Value::sym(name));
            if let Some(id) = field("request_id") {
                turn.ids.insert(text(id)?.into());
            }
            match symbol(&event[2])? {
                "configure" => {
                    if let Some(v) = field("provider") {
                        turn.provider = Some(text(v)?);
                    }
                    if let Some(v) = field("model") {
                        turn.model = Some(text(v)?);
                    }
                    if let Some(v) = field("thinking_level") {
                        turn.thinking_level = Some(symbol(v)?);
                    }
                }
                "statement" => {
                    let role = symbol(field("role")?)?;
                    turn.statements.push((role, text(field("text")?)?));
                    match role {
                        "user" => {
                            turn.pending = true;
                            turn.paused = false;
                        }
                        "assistant" => turn.pending = false,
                        "system" => (),
                        _ => return None,
                    }
                }
                "finish" => {
                    turn.paused = symbol(field("reason")?)? == "pause_turn";
                    turn.pending = turn.paused;
                }
                "thinking" | "usage" => (),
                _ => return None,
            }
        }
        Some(turn)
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

pub(crate) fn host() -> Result<Scope, String> {
    Scope::initial().with_binding("mind/record", Value::Native("mind/record".into(), record))
}

// r[impl minds.commands]
fn record(mut scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        let mut args = Vec::with_capacity(forms.len());
        for form in forms {
            let (next, value) = evaluate(scope, form).await?;
            scope = next;
            args.push(value);
        }
        let Some(Value::Map(mut minds)) = scope.global("minds") else {
            return Err("mind/record requires a global minds map".into());
        };
        let failed = |reason| Value::list([Value::sym("error"), string(reason)]);
        let (id, history, result) = match args.as_slice() {
            [Value::Symbol(kind), Value::String(model)] if kind == "configure" => {
                let id = loop {
                    let id = string(&random_id());
                    if !minds.contains_key(&id) {
                        break id;
                    }
                };
                let config = event(
                    &random_id(),
                    "configure",
                    map([
                        ("provider", string("test")),
                        ("model", string(model)),
                        ("thinking_level", Value::sym("none")),
                    ]),
                );
                (id.clone(), Vector::unit(config), id)
            }
            [
                Value::Symbol(kind),
                id @ Value::String(_),
                Value::String(msg),
            ] if kind == "statement" => {
                let Some(history) = minds.get(id) else {
                    return Ok((scope, failed("unknown mind")));
                };
                let Value::List(events) = history else {
                    return Ok((scope, failed("invalid mind history")));
                };
                let Some(mut turn) = Turn::read(events) else {
                    return Ok((scope, failed("invalid mind history")));
                };
                let event_id = turn.fresh_id();
                let mut updated = events.clone();
                updated.push_back(event(
                    &event_id,
                    "statement",
                    map([("role", Value::sym("user")), ("text", string(msg))]),
                ));
                (
                    id.clone(),
                    updated,
                    Value::list([Value::sym("ok"), string(&event_id)]),
                )
            }
            _ => return Err("expected a model string or a mind ID and message string".into()),
        };
        minds.insert(id, Value::List(history));
        Ok((scope.with_binding("minds", Value::Map(minds))?, result))
    })
}

struct Response {
    summary: Option<String>,
    answer: Option<String>,
    usage: Map,
    reason: &'static str,
    raw_reason: &'static str,
}

// r[impl minds.provider]
trait InferenceProvider {
    async fn infer(&self, turn: &Turn<'_>) -> Response;
}

struct TestProvider;

impl InferenceProvider for TestProvider {
    async fn infer(&self, turn: &Turn<'_>) -> Response {
        let pause = turn.model == Some("pause-once") && !turn.paused;
        let prompt = turn
            .statements
            .iter()
            .rev()
            .find(|(role, _)| *role == "user");
        Response {
            summary: (turn.thinking_level != Some("none")).then(|| "Test provider echo.".into()),
            answer: if pause {
                None
            } else {
                prompt.map(|(_, text)| (*text).into())
            },
            usage: map([(
                "cost",
                Value::Map(map([
                    ("currency", string("USD")),
                    ("micros", Value::num(0.)),
                    ("source", Value::sym("reported")),
                ])),
            )]),
            reason: if pause { "pause_turn" } else { "end_turn" },
            raw_reason: if pause { "pause" } else { "stop" },
        }
    }
}

// r[impl minds.scheduler] r[impl minds.events]
pub(crate) async fn next(scope: &Scope) -> Result<Option<Scope>, String> {
    if scope.global_is_locked("minds") {
        return Ok(None);
    }
    let Some(Value::Map(minds)) = scope.global("minds") else {
        return Ok(None);
    };
    for (id, history) in &minds {
        let Value::List(events) = history else {
            continue;
        };
        if !text(id).is_some_and(valid_id) {
            continue;
        }
        let Some(mut turn) = Turn::read(events) else {
            continue;
        };
        if !turn.pending
            || turn.model.is_none()
            || turn.thinking_level.is_none()
            || !turn.statements.iter().any(|(role, _)| *role == "user")
        {
            continue;
        }
        let response = match turn.provider {
            Some("test") => TestProvider.infer(&turn).await,
            _ => continue,
        };
        let request = string(&turn.fresh_id());
        let mut updated = events.clone();
        let mut append = |kind, mut data: Map| {
            data.insert(Value::sym("request_id"), request.clone());
            updated.push_back(event(&turn.fresh_id(), kind, data));
        };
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
        append("usage", response.usage);
        append(
            "finish",
            map([
                ("reason", Value::sym(response.reason)),
                ("raw_reason", string(response.raw_reason)),
            ]),
        );
        let minds = minds.update(id.clone(), Value::List(updated));
        return scope
            .clone()
            .with_binding("minds", Value::Map(minds))
            .map(Some);
    }
    Ok(None)
}
