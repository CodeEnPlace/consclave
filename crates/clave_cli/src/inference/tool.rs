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
    let Some(Value::Map(old)) = before.global("minds") else {
        return Ok(());
    };
    let current = after.global("minds");
    let locked = after.global_is_locked("minds");
    if !locked && matches!(&current, Some(Value::Map(m)) if old.ptr_eq(m)) {
        return Ok(());
    }
    for (id, history) in &old {
        let Value::List(events) = history else {
            continue;
        };
        let unchanged = matches!(&current, Some(Value::Map(m)) if m.get(id) == Some(history));
        if (!unchanged || locked) && Turn::read(events).is_some_and(|t| !t.calls.is_empty()) {
            return Err("cannot change or lock a mind history with outstanding tool calls".into());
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
    let evaluation = eval::run(scope.clone(), call.source)
        .await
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
    let Some(Value::Map(minds)) = root.global("minds") else {
        return Err("lost pending tool history".into());
    };
    root.with_binding(
        "minds",
        Value::Map(minds.update(mind_id.clone(), Value::List(history))),
    )
}

pub(super) async fn next(scope: &Scope, minds: &Map) -> Result<Option<Scope>, String> {
    for (id, history) in minds {
        let Value::List(events) = history else {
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
