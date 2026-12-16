//! A request batch is committed before evaluation. The result event and the expression's root share one commit.
use super::{Map, Message, Turn, event, map, string, text};
use clave_core::{Scope, Value, eval, write_source};
use im::Vector;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Call<'a> {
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
    let Some(Value::Map(old)) = before.global("minds").map(Value::into_datum) else {
        return Ok(());
    };
    let current = after.global("minds").map(Value::into_datum);
    if matches!(&current, Some(Value::Map(m)) if old.ptr_eq(m)) {
        return Ok(());
    }
    for (id, history) in &old {
        let Value::List(events) = history.datum() else {
            continue;
        };
        let unchanged = matches!(&current, Some(Value::Map(m)) if m.get(id) == Some(history));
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
    let evaluation = match data.get(&Value::sym("source")) {
        Some(source @ Value::Source(_)) => eval::recorded(scope.clone(), source.clone()).await,
        _ => match clave_core::read(call.source) {
            Err(reason) => Err(reason),
            Ok(parsed) => {
                // Restored pending entries acquire a new process-local occurrence before dispatch.
                let data = data
                    .update(Value::sym("source"), Value::source(parsed))
                    .update(Value::sym("source_text"), string(call.source));
                let event = event_fields.update(3, Value::Map(data));
                let history = events.update(index, Value::List(event.into()));
                let Some(Value::Map(minds)) = scope.global("minds").map(Value::into_datum) else {
                    return Err("missing minds".into());
                };
                return scope.clone().with_binding(
                    "minds",
                    Value::Map(minds.update(mind_id.clone(), Value::List(history.into()))),
                );
            }
        },
    }
    .and_then(|(root, value)| {
        protect(scope, &root)?;
        Ok((root, write_source(&value)?))
    });
    let (root, status, output) = match evaluation {
        Ok((root, output)) => (root, "ok", output),
        Err(reason) => (scope.clone(), "error", reason),
    };
    let mut history = events.clone();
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
    let Some(Value::Map(minds)) = root.global("minds").map(Value::into_datum) else {
        return Err("lost pending tool history".into());
    };
    root.with_binding(
        "minds",
        Value::Map(minds.update(mind_id.clone(), Value::List(history.into()))),
    )
}

pub(super) async fn next(scope: &Scope, minds: &Map) -> Result<Option<Scope>, String> {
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
            return execute(scope, id, events, call, &turn.fresh_id())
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
