//! A request batch is committed before evaluation. The terminal result and the expression's root share one commit.
mod authority;
#[cfg(test)]
mod publication_tests;
pub(super) use authority::{check_selection, owner, permit_child, restricted};

use super::{Map, Message, Turn, event, map, string, text};
use clave_core::{Scope, Value, eval, write_source};
use im::Vector;
use std::time::{Duration, Instant};

const TOOL_BUDGET: Duration = Duration::from_secs(300);

// r[impl minds.tool-deadline]
async fn bounded<T>(
    until: Instant,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    let remaining = until.saturating_duration_since(Instant::now());
    let timer = futures_timer::Delay::new(remaining);
    futures::pin_mut!(timer, work);
    match futures::future::select(timer, work).await {
        futures::future::Either::Right((result, _)) if Instant::now() < until => result,
        _ => Err("tool evaluation timed out".into()),
    }
}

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

// r[impl minds.history-authority] r[impl minds.history-edit]
pub(super) fn tool_updates(
    owner: &Value,
    latest: &Scope,
    before: &Scope,
    after: &Scope,
    expected_claim: Option<(&str, &Value)>,
) -> Result<Scope, String> {
    // Hooks are shared code invoked automatically for every mind.
    if ["on-halt", "mind/on-startup"]
        .iter()
        .any(|name| after.global_written_since(before, name))
    {
        return Err("a mind tool cannot replace shared lifecycle hooks".into());
    }
    let merged = latest.merge_updates(before, after);
    if !after.global_written_since(before, "minds") {
        return Ok(merged);
    }
    let old = super::ready_minds(before);
    let next = super::ready_minds(after);
    let (Some(old), Some(next)) = (old, next) else {
        return Err("a mind tool must preserve the minds registry".into());
    };
    let mut current =
        super::ready_minds(latest).ok_or("minds registry replaced during tool execution")?;
    for key in old.keys().chain(next.keys()) {
        if key == owner || old.get(key) == next.get(key) {
            continue;
        }
        if old.contains_key(key) || current.contains_key(key) {
            return Err("a mind tool may only edit its own history".into());
        }
        let history = next.get(key).ok_or("missing new child")?;
        authority::verify_child(after, key, history, current.get(owner), next.get(owner))?;
        current.insert(key.clone(), history.clone());
    }
    if old.get(owner) != next.get(owner) {
        if old.get(owner) != current.get(owner) || expected_claim.is_some_and(|(id, expected)| {
            !matches!(current.get(owner).map(Value::datum), Some(Value::List(history)) if claim(history, id).as_ref() == Some(expected))
        }) {
            return Err("tool history replaced during evaluation".into());
        }
        authority::verify_change(after, current.get(owner), next.get(owner))?;
        match next.get(owner) {
            Some(history) => {
                current.insert(owner.clone(), history.clone());
            }
            None => {
                current.remove(owner);
            }
        }
    }
    merged.with_binding("minds", Value::Map(current))
}

// The live result is installed after the durable claim. It is not part of claim identity.
fn claim(history: &Vector<Value>, call_id: &str) -> Option<Value> {
    history.iter().rev().find_map(|event| {
        let Value::List(fields) = event.datum() else {
            return None;
        };
        let Value::Map(data) = fields.get(3)?.datum() else {
            return None;
        };
        match fields.get(2).and_then(super::symbol)? {
            "tool_call"
                if fields.front().and_then(text) == Some(call_id)
                    && data.get(&Value::sym("status")).and_then(super::symbol)
                        == Some("running") =>
            {
                Some(Value::List(
                    fields
                        .update(
                            3,
                            Value::Map(
                                data.without(&Value::sym("result"))
                                    .without(&Value::sym("background")),
                            ),
                        )
                        .into(),
                ))
            }
            "tool_start" | "tool_wait"
                if data.get(&Value::sym("call_id")).and_then(text) == Some(call_id) =>
            {
                Some(event.clone())
            }
            _ => None,
        }
    })
}

fn amend(
    history: &mut Vector<Value>,
    index: usize,
    status: &str,
    result: Option<Value>,
) -> Result<(), String> {
    let Value::List(fields) = history[index].datum() else {
        return Err("invalid tool entry".into());
    };
    let Some(Value::Map(data)) = fields.get(3).map(Value::datum) else {
        return Err("invalid tool payload".into());
    };
    let mut data = data.update(Value::sym("status"), Value::sym(status));
    if let Some(value) = result {
        data.insert(Value::sym("result"), value);
    }
    history.set(
        index,
        Value::List(fields.update(3, Value::Map(data)).into()),
    );
    Ok(())
}

fn position(history: &Vector<Value>, id: &str) -> Option<usize> {
    history
        .iter()
        .position(|e| matches!(e.datum(), Value::List(f) if f.front().and_then(text)==Some(id)))
}

// A placeholder already replayed to the provider stays fixed. Deliver the eventual value as new input.
fn finish_inline(
    root: &Scope,
    mind: &Value,
    id: &str,
    expected: Option<&Value>,
    status: &str,
    output: Value,
) -> Result<Scope, String> {
    let Some(minds) = super::ready_minds(root) else {
        return Ok(root.clone());
    };
    let Some(Value::List(events)) = minds.get(mind).map(Value::datum) else {
        return Ok(root.clone());
    };
    let Some(mut turn) = Turn::read(events) else {
        return Ok(root.clone());
    };
    let background = turn.background.iter().any(|c| c.id == id);
    if expected.is_none()
        || claim(events, id).as_ref() != expected
        || !(background || turn.calls.front().is_some_and(|c| c.id == id))
    {
        return Ok(root.clone());
    }
    let mut history = events.clone();
    let index = position(&history, id).ok_or("missing running invocation")?;
    if background {
        let rendered = write_source(&output)?;
        history.push_back(event(
            &turn.fresh_id(),
            "tool_completion",
            map([
                ("call_id", string(id)),
                (
                    "text",
                    string(&format!(
                        "Background tool call {id} completed ({status}): {rendered}"
                    )),
                ),
            ]),
        ));
    }
    amend(&mut history, index, status, Some(output))?;
    root.clone().with_binding(
        "minds",
        Value::Map(minds.update(mind.clone(), Value::List(history))),
    )
}

fn terminal_output(result: Result<Value, String>) -> (&'static str, Value) {
    match result {
        Ok(value) => ("ok", value),
        Err(reason) => ("error", Value::String(reason)),
    }
}

// r[impl minds.tool] r[impl minds.tool-entry] r[impl minds.tool-lifecycle]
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
    let inline = data.contains_key(&Value::sym("status"));
    let mut original_claim = claim(events, call.id);
    let budget = TOOL_BUDGET;
    #[cfg(test)]
    let budget = super::TEST_TOOL_BUDGET.try_with(|d| *d).unwrap_or(budget);
    let mut deadline = Instant::now() + budget;
    let (stop, cancellation) = futures::future::AbortHandle::new_pair();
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
        if inline {
            amend(&mut history, index, "running", None)?;
        } else {
            let mut turn = Turn::read(events).ok_or("invalid pending turn")?;
            turn.ids.insert(result_id.to_owned());
            history.push_back(event(
                &turn.fresh_id(),
                "tool_start",
                map([("call_id", string(call.id))]),
            ));
        }
        original_claim = claim(&history, call.id);
        let Some(minds) = super::ready_minds(&scope) else {
            return Err("lost pending tool history".into());
        };
        scope = scope.with_binding(
            "minds",
            Value::Map(minds.update(mind_id.clone(), Value::List(history.into()))),
        )?;
        // A restart after this commit must never repeat an effect, even before its first suspension.
        save(scope.clone())?;
        deadline = Instant::now() + budget;
        match source {
            Ok(source) => {
                let owner = mind_id.clone();
                let call_id = call.id.to_owned();
                let saved_claim = original_claim.clone();
                let guarded = authority::restricted(scope.clone(), &owner, true).guard_updates(
                    move |latest, before, after| {
                        tool_updates(
                            &owner,
                            latest,
                            before,
                            after,
                            saved_claim.as_ref().map(|event| (call_id.as_str(), event)),
                        )
                    },
                );
                bounded(
                    deadline,
                    eval::submit_recorded_cancellable(guarded, source, cancellation),
                )
                .await
            }
            Err(reason) => Err(reason),
        }
    };
    let mut root = scope.clone();
    let mut published = false;
    let output = match evaluation {
        Ok((candidate, value)) => match tool_updates(mind_id, &scope, &scope, &candidate, None) {
            Err(reason) => Err(reason),
            Ok(candidate) => {
                root = candidate;
                let mut terminal = Box::pin(bounded(deadline, eval::settle(value.clone())));
                match futures::poll!(&mut terminal) {
                    std::task::Poll::Ready(result) => result,
                    std::task::Poll::Pending => {
                        if inline
                            && let Some(minds) = super::ready_minds(&root)
                            && let Some(Value::List(history)) = minds.get(mind_id).map(Value::datum)
                            && claim(history, call.id) == original_claim
                            && let Some(pos) = position(history, call.id)
                        {
                            let mut live_history = history.clone();
                            amend(&mut live_history, pos, "running", Some(value))?;
                            root = root.with_binding(
                                "minds",
                                Value::Map(
                                    minds.update(mind_id.clone(), Value::List(live_history)),
                                ),
                            )?;
                        }
                        if !root.same_root(&scope) {
                            save(root.clone())?;
                        }
                        if inline && let Some(live) = live {
                            let mind = mind_id.clone();
                            let id = call.id.to_owned();
                            let key =
                                (text(&mind).ok_or("invalid mind id")?.to_owned(), id.clone());
                            let active = live.active.clone();
                            active.borrow_mut().insert(key.clone());
                            let job = async move {
                                let (status, output) = terminal_output(terminal.await);
                                stop.abort();
                                Box::new(move |root: &Scope| {
                                    active.borrow_mut().remove(&key);
                                    finish_inline(
                                        root,
                                        &mind,
                                        &id,
                                        original_claim.as_ref(),
                                        status,
                                        output,
                                    )
                                }) as super::ToolCommit
                            };
                            live.jobs
                                .send(Box::pin(job))
                                .map_err(|_| "tool worker stopped")?;
                            return Ok(root);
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
                }
            }
        },
        Err(reason) => Err(reason),
    };
    stop.abort();
    let (status, output) = match output {
        Ok(value) => ("ok", value),
        Err(reason) => {
            if !published {
                root = scope.clone();
            }
            ("error", Value::String(reason))
        }
    };
    if inline {
        return finish_inline(
            &root,
            mind_id,
            call.id,
            original_claim.as_ref(),
            status,
            output,
        );
    }
    let Some(minds) = super::ready_minds(&root) else {
        return Ok(root);
    };
    let Some(Value::List(current)) = minds.get(mind_id).map(Value::datum) else {
        return Ok(root);
    };
    let expected = Call {
        started: true,
        ..call
    };
    if original_claim != claim(current, call.id)
        || !Turn::read(current).is_some_and(|turn| turn.calls.front() == Some(&expected))
    {
        return Ok(root);
    }
    let mut history = current.clone();
    let output = match output {
        Value::String(reason) if status == "error" => reason,
        value => write_source(&value)?,
    };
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
        let Some(mut turn) = Turn::read(events) else {
            continue;
        };
        if turn.waiting_input
            && let Some(call) = turn.calls.front()
            && let Some(index) = position(events, call.id)
            && matches!(events[index].datum(), Value::List(f) if matches!(f[3].datum(), Value::Map(m) if m.contains_key(&Value::sym("status"))))
        {
            let mut history = events.clone();
            for call in &turn.calls {
                let index = position(&history, call.id).ok_or("missing pending call")?;
                let Value::List(fields) = events[index].datum() else {
                    unreachable!()
                };
                let Value::Map(data) = fields[3].datum() else {
                    unreachable!()
                };
                let data = data.update(
                    Value::sym("background"),
                    Value::sym(if call.started { "running" } else { "queued" }),
                );
                history.set(
                    index,
                    Value::List(fields.update(3, Value::Map(data)).into()),
                );
            }
            return scope
                .clone()
                .with_binding(
                    "minds",
                    Value::Map(minds.update(id.clone(), Value::List(history))),
                )
                .map(Some);
        }
        // Deliver the interrupting message before recovering or starting queued background siblings.
        if turn.calls.is_empty()
            && turn.pending
            && turn.provider.and_then(super::Provider::named).is_some()
        {
            continue;
        }
        let mut requests = std::collections::HashSet::new();
        for call in turn
            .calls
            .front()
            .copied()
            .into_iter()
            .chain(turn.background.clone())
        {
            if !requests.insert(call.request_id)
                || live.is_some_and(|live| {
                    live.active
                        .borrow()
                        .contains(&(text(id).unwrap().to_owned(), call.id.to_owned()))
                })
            {
                continue;
            }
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
            Message::Result {
                status: "ok",
                output,
                ..
            } => Some(output.to_string()),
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
