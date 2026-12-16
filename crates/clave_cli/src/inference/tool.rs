//! A request batch is committed before evaluation. The result event and the expression's root share one commit.
use super::{Map, Message, Turn, event, map, string, text};
use clave_core::{Scope, Value, eval, write_source};
use im::Vector;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Call<'a> {
    pub started: bool,
    pub id: &'a str,
    pub wire_id: &'a str,
    pub request_id: &'a str,
    pub source: &'a str,
}

#[derive(PartialEq)]
pub(super) struct ToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    pub required_string_argument: &'static str,
}

pub(super) const CLAVE: ToolDefinition = ToolDefinition {
    name: "clave",
    description: "Evaluate one Clave S-expression in the shared state. Successful calls can change global bindings.",
    required_string_argument: "source",
};

// r[impl minds.tool]
pub(crate) fn protect(before: &Scope, after: &Scope) -> Result<(), String> {
    let Some(old) = super::ready_minds(before) else {
        return Ok(());
    };
    let current = super::ready_minds(after);
    if matches!(&current, Some(m) if old.ptr_eq(m)) {
        return Ok(());
    }
    for (id, history) in &old {
        let Value::List(events) = history.datum() else {
            continue;
        };
        let unchanged = matches!(&current, Some(m) if m.get(id) == Some(history));
        if !unchanged
            && matches!(events.back().map(Value::datum), Some(Value::List(fields))
            if fields.get(2).and_then(super::symbol) == Some("stream")
            && matches!(fields.get(3).map(Value::datum), Some(Value::Map(data))
                if data.get(&Value::sym("status")).and_then(super::symbol) == Some("active")))
        {
            return Err("cannot change a mind history during an active stream".into());
        }
        if !unchanged && Turn::read(events).is_some_and(|t| !t.calls.is_empty()) {
            return Err("cannot change a mind history with outstanding tool calls".into());
        }
    }
    Ok(())
}

// r[impl minds.tool]
pub(super) async fn execute(
    scope: &Scope,
    mind_id: &Value,
    events: &Vector<Value>,
    call: Call<'_>,
    result_id: &str,
    save: &mut impl FnMut(Scope) -> Result<(), String>,
    live: Option<&super::LiveTool>,
) -> Result<Scope, String> {
    // r[impl observation.history]
    let (index, event_fields) = events
        .iter()
        .enumerate()
        .find_map(|(i, event)| {
            let Value::List(fields) = event.datum() else {
                return None;
            };
            (fields.front().and_then(text) == Some(call.id)).then_some((i, fields))
        })
        .ok_or("missing pending invocation")?;
    let Some(Value::Map(data)) = event_fields.get(3).map(Value::datum) else {
        return Err("invalid pending invocation".into());
    };
    let mut scope = scope.clone();
    let evaluation = if call.started {
        Err("tool evaluation interrupted by restart".to_owned())
    } else {
        let mut history = events.clone();
        let source = match data.get(&Value::sym("source")) {
            Some(source @ Value::Source(_)) => Ok(source.clone()),
            _ => clave_core::read(call.source).map(|parsed| {
                let source = Value::source(parsed);
                let data = data
                    .update(Value::sym("source"), source.clone())
                    .update(Value::sym("source_text"), string(call.source));
                history.set(
                    index,
                    Value::List(event_fields.update(3, Value::Map(data)).into()),
                );
                source
            }),
        };
        let mut turn = Turn::read(events).ok_or("invalid pending turn")?;
        turn.ids.insert(result_id.to_owned());
        history.push_back(event(
            &turn.fresh_id(),
            "tool_start",
            map([("call_id", string(call.id))]),
        ));
        let Some(minds) = super::ready_minds(&scope) else {
            return Err("lost pending tool history".into());
        };
        scope = scope.with_binding(
            "minds",
            Value::Map(minds.update(mind_id.clone(), Value::List(history.into()))),
        )?;
        // A restart after this commit must never repeat an effect, even before its first suspension.
        save(scope.clone())?;
        match source {
            Ok(source) => eval::submit_recorded(scope.clone(), source).await,
            Err(reason) => Err(reason),
        }
    };
    let mut root = scope.clone();
    let mut published = false;
    let output = match evaluation {
        Ok((candidate, value)) => match protect(&scope, &candidate) {
            Err(reason) => Err(reason),
            Ok(()) => {
                root = candidate;
                let mut terminal = eval::settle(value);
                let result = match futures::poll!(&mut terminal) {
                    std::task::Poll::Ready(result) => result,
                    std::task::Poll::Pending => {
                        if !root.same_root(&scope) {
                            save(root.clone())?;
                        }
                        published = true;
                        if let Some(live) = live {
                            live.accepting.send_replace(true);
                        }
                        let result = terminal.await;
                        if let Some(live) = live {
                            live.accepting.send_replace(false);
                            root = live.latest.borrow().clone();
                        }
                        result
                    }
                };
                result.and_then(|v| write_source(&v))
            }
        },
        Err(reason) => Err(reason),
    };
    let (status, output) = match output {
        Ok(text) => ("ok", text),
        Err(reason) => {
            if !published {
                root = scope.clone();
            }
            ("error", reason)
        }
    };
    let Some(minds) = super::ready_minds(&root) else {
        return Err("lost pending tool history".into());
    };
    let Some(Value::List(current)) = minds.get(mind_id).map(Value::datum) else {
        return Err("lost pending tool history".into());
    };
    let mut history = current.clone();
    history.push_back(event(
        result_id,
        "tool_result",
        map([
            ("request_id", string(call.request_id)),
            ("call_id", string(call.id)),
            ("status", Value::sym(status)),
            ("output", Value::String(output)),
        ]),
    ));
    root.with_binding(
        "minds",
        Value::Map(minds.update(mind_id.clone(), Value::List(history))),
    )
}

pub(super) async fn next(
    scope: &Scope,
    minds: &Map,
    save: &mut impl FnMut(Scope) -> Result<(), String>,
    live: Option<&super::LiveTool>,
) -> Result<Option<Scope>, String> {
    for (id, history) in minds {
        let Value::List(events) = history.datum() else {
            continue;
        };
        if !text(id).is_some_and(super::valid_id) {
            continue;
        }
        if let Some(mut turn) = Turn::read(events)
            && let Some(call) = turn.calls.front().copied()
        {
            return execute(scope, id, events, call, &turn.fresh_id(), save, live)
                .await
                .map(Some);
        }
    }
    Ok(None)
}

// The local provider accepts a batch of source strings so the ordinary tool protocol can be exercised offline.
pub(super) fn test_response(messages: &[Message<'_>]) -> (Vec<String>, Option<String>) {
    let Some(user) = messages
        .iter()
        .rposition(|m| matches!(m, Message::Text("user", _)))
    else {
        return (vec![], None);
    };
    let outputs: Vec<_> = messages[user + 1..]
        .iter()
        .filter_map(|m| match m {
            Message::Result {
                status: "ok",
                output,
                ..
            } => Some((*output).to_owned()),
            Message::Result { output, .. } => {
                Some(format!("(error {})", clave_core::print(&string(output))))
            }
            _ => None,
        })
        .collect();
    if !outputs.is_empty() {
        return (vec![], Some(outputs.join(" ")));
    }
    let Message::Text(_, source) = messages[user] else {
        unreachable!()
    };
    if let Ok(Value::List(items)) = clave_core::read(source)
        && items.front() == Some(&Value::sym("calls"))
    {
        let batch: Option<Vec<_>> = items
            .iter()
            .skip(1)
            .map(|v| text(v).map(str::to_owned))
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
