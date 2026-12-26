//! The per-mind driver: watch the transcript, decide whether a request is due, run one turn at a time.
//!
//! Setup hands over a mind that is already real — identity persisted, record created, transcript locked to
//! the mind's own key, prompts captured into a startup entry, reverse-call binding registered. From there the
//! driver does one thing in a loop: read the transcript, ask whether r[minds.scheduler] wants a request, and
//! if so run exactly one.
// r[impl minds.history-authority]
mod state;
// r[impl minds.stream-volatile]
mod stream;
// r[impl minds.scheduler]
mod turn;

use crate::catalog::ModelConfig;
use crate::mind::{self, now};
use crate::providers::{InferenceProvider, Provider, Request, Response};
use clave_kernel_lib::wire::{self, Frame, Op};
use clave_lang::{Value, print};
use iroh::{PublicKey, endpoint::Connection};
use state::{commit, data_entry};
use turn::{Turn, map, string};

use crate::setup::MindSetup;

/// Serve one mind until its connection ends.
///
/// Returns `Ok(())` when the kernel closes the subscription, and `Err` only for a fault the driver cannot
/// record in the transcript — a malformed transcript, or a kernel that will not talk to us. A provider
/// failure is not one of those: it becomes an entry and the loop continues.
// r[impl minds.provider]
// r[impl minds.scheduler]
pub async fn run_mind(setup: MindSetup) -> Result<(), String> {
    let MindSetup {
        identity_lock: _identity_lock,
        route,
        endpoint,
        connection,
        mind,
        ..
    } = setup;
    let active = stream::Active::new(route);
    let (tx, incoming) = tokio::sync::mpsc::channel(16);
    let result = tokio::select! {
        result = watch_model(&connection, &mind) => result,
        result = drive(&connection, &mind, endpoint.id(), &active) => result,
        () = wire::accept_streams(connection.clone(), tx) => Ok(()),
        () = stream::serve(incoming, active.clone()) => Ok(()),
    };
    active.end();
    endpoint.close().await;
    result
}

// r[impl minds.model-history]
async fn watch_model(connection: &Connection, mind: &str) -> Result<(), String> {
    let record = mind::record(mind);
    let form = format!("(get {record} 'model '())");
    let mut watch = wire::request(connection, Op::Watch, form.as_bytes()).await?;
    while let Frame::Sample(bytes) = wire::frame(&mut watch).await? {
        let tuple = clave_lang::read(std::str::from_utf8(&bytes).map_err(wire::message)?)?;
        let entry = data_entry(
            &mind::random_id(),
            now(),
            "model_change",
            &Value::Map(map([("model", tuple.clone())]).into()),
        );
        let tuple = print(&tuple);
        // The persisted baseline makes reconnects idempotent; older records acquire their baseline silently.
        let update = format!(
            "(if (= (get {record} 'observed-model false) '{tuple}) true
            (begin (let minds (assoc minds \"{mind}\" (assoc
                (if (get {record} 'observed-model false)
                    (assoc {record} 'transcript (append {} {entry})) {record})
                'observed-model '{tuple}))) true))",
            state::entries(mind)
        );
        mind::mutate(connection, &update).await?;
    }
    Ok(())
}

/// Watch the transcript tail and the deployment's wake value without forcing transcript contents.
// r[impl minds.scheduler]
async fn drive(
    connection: &Connection,
    mind: &str,
    owner: PublicKey,
    active: &stream::Active,
) -> Result<(), String> {
    recover(connection, mind).await?;
    // r[impl minds.halt]
    let record = mind::record(mind);
    let capability = format!(
        "(if (get {record} 'can-halt false) true
         (begin (let minds (assoc minds \"{mind}\" (assoc {record} 'can-halt true))) true))"
    );
    mind::mutate(connection, &capability).await?;
    let wake = format!("(minds/wake \"{mind}\")");
    let watched = format!(
        "(list {} (get {} 'forked-from false) {wake})",
        state::tail_form(mind),
        mind::record(mind)
    );
    let mut watch = wire::request(connection, Op::Watch, watched.as_bytes()).await?;
    let mut observed = None;
    loop {
        // Each step either changes the transcript or decides there is nothing to do. Changing it produces a
        // watch sample of our own, which the next wait absorbs.
        while step(connection, mind, owner, active, &mut observed).await? {}
        match wire::frame(&mut watch).await? {
            Frame::Sample(_) => continue,
            Frame::Done(_) => return Ok(()),
        }
    }
}

/// One decision. `Ok(true)` means the transcript changed and the driver should look again immediately.
// r[impl minds.scheduler]
async fn step(
    connection: &Connection,
    mind: &str,
    owner: PublicKey,
    active: &stream::Active,
    observed: &mut Option<Value>,
) -> Result<bool, String> {
    let history = state::transcript(connection, mind).await?;
    let entries = &history.entries;
    let Some(last) = entries.back() else {
        return Ok(false);
    };
    let tail = turn::Entry::read(last).ok_or("invalid tail entry")?.id;
    let Some(turn) = Turn::from_history(&history) else {
        return Err(format!("mind {mind} has an unreadable transcript"));
    };
    // r[impl minds.tool]
    // A queued call runs before anything else: the model cannot be asked to continue until it has its
    // result, and r[minds.scheduler] only counts a completed result as input.
    if let Some(call) = turn.calls.front().copied() {
        *observed = None;
        return run_tool(connection, mind, &history, call, turn).await;
    }
    if !turn.needs_inference() {
        if turn.active || turn.pending || turn.halted || turn.startup.is_none() {
            return Ok(false);
        }
        return on_terminal(connection, mind, tail, &history.branch, observed).await;
    }
    *observed = None;
    dispatch(connection, mind, owner, active, tail, turn, &history).await
}

// r[impl minds.terminal]
async fn on_terminal(
    connection: &Connection,
    mind: &str,
    tail: &str,
    branch: &Value,
    observed: &mut Option<Value>,
) -> Result<bool, String> {
    // Watch samples can queue while the provider is streaming. Act on the current value, once per idle period.
    let wake = mind::query(connection, &format!("(minds/wake \"{mind}\")")).await?;
    if observed.as_ref() == Some(&wake) {
        return Ok(false);
    }
    let form = format!(
        "(if (= {} {}) (begin (minds/on-terminal \"{mind}\") true) false)",
        state::tail_form(mind),
        print(&Value::String(tail.to_owned()))
    );
    let form = state::on_branch(mind, branch, &form, "false");
    match mind::mutate(connection, &form).await {
        Ok(Value::Symbol(result)) if result == "false" => return Ok(true),
        Err(reason) => eprintln!("mind {mind} terminal hook: {reason}"),
        _ => {}
    }
    *observed = Some(wake);
    Ok(true)
}

/// Run one queued Lisp call as the mind and record its outcome.
///
/// r[minds.tool]: the form runs as that mind — which is exactly what evaluating it on this connection does,
/// since the kernel authenticates it as the mind's own key — and the transcript retains the call and its
/// result or fault.
// r[impl minds.tool]
async fn run_tool(
    connection: &Connection,
    mind: &str,
    history: &state::History,
    call: crate::providers::Call<'_>,
    mut turn: Turn<'_>,
) -> Result<bool, String> {
    let entries = &history.entries;
    let index = entries
        .iter()
        .position(|e| turn::Entry::read(e).is_some_and(|e| e.id == call.id))
        .ok_or("missing queued tool call")?;
    // r[impl minds.tool-recovery]
    // r[impl minds.halt]
    let (status, output) = if let Some(detail) = turn::blocked(&call, turn.halted) {
        ("error", detail.to_owned())
    } else {
        if !call.started && !state::claim_tool(connection, mind, index, call.id, history).await? {
            return Ok(true);
        }
        match mind::mutate(connection, call.source).await {
            Ok(value) => ("ok", print(&value)),
            Err(fault) => ("error", fault),
        }
    };
    let entry = data_entry(
        &turn.fresh_id(),
        now(),
        "tool_result",
        &Value::Map(
            map([
                ("call_id", string(call.id)),
                ("request_id", string(call.request_id)),
                ("status", Value::sym(status)),
                ("output", Value::String(output)),
            ])
            .into(),
        ),
    );
    let index = turn.consumed - 1;
    let anchor = &entries[index];
    let id = turn::Entry::read(anchor)
        .ok_or("missing tool result anchor")?
        .id;
    state::complete(
        connection,
        mind,
        index,
        id,
        Some(&history.branch),
        &format!("'{}", print(anchor)),
        &[entry],
    )
    .await?;
    Ok(true)
}

// r[impl minds.stream-volatile]
async fn recover(connection: &Connection, mind: &str) -> Result<(), String> {
    let field = format!("(get {} 'active-index)", mind::record(mind));
    let index = match mind::query(connection, &field).await {
        Err(reason) if reason == "missing key" => return Ok(()),
        Ok(Value::Symbol(s)) if s == "false" => return Ok(()),
        Ok(Value::Number(n)) if n.0 >= 0.0 && n.0.fract() == 0.0 => n.0 as usize,
        Ok(_) => return Err("invalid active transcript index".into()),
        Err(reason) => return Err(reason),
    };
    // Read the envelope even when the saved invocation inside parts has faulted.
    let entry = format!("(get {} {index})", state::entries(mind));
    let clean = format!("(assoc {entry} 3 (assoc (get {entry} 3) 'parts {{}}))");
    let value = mind::query(connection, &clean).await?;
    let envelope = turn::Entry::read(&value).ok_or("invalid interrupted entry")?;
    let request = envelope
        .field("request_id")
        .and_then(turn::text)
        .ok_or("missing interrupted request ID")?;
    let status = envelope
        .data
        .update(Value::sym("status"), Value::sym("interrupted"));
    let terminal = data_entry(envelope.id, now(), "stream", &Value::Map(status.into()));
    let finish = data_entry(
        &mind::random_id(),
        now(),
        "finish",
        &Value::Map(
            map([
                ("request_id", string(request)),
                ("reason", Value::sym("interrupted")),
            ])
            .into(),
        ),
    );
    state::complete(
        connection,
        mind,
        index,
        envelope.id,
        None,
        &terminal,
        &[finish],
    )
    .await
}

/// What ended a provider request.
// r[impl minds.halt]
enum Stop {
    Provider(String),
    Halted,
}

/// The detail stored on the finish event when the operator cancels the request.
// r[impl minds.halt]
const HALT_DETAIL: &str = "halted by the terminal";

/// The record field a terminal writes to halt the mind.
///
/// Its value is the halt entry's own identifier, so each halt differs from the last. A dispatch reads it
/// before opening its entry and watches it afterwards: any other value means a halt landed on this request.
/// Watching the field rather than the transcript keeps the subscription off the live entry's invocation.
// r[impl minds.halt]
fn halt_form(mind: &str) -> String {
    format!("(get {} 'halt false)", mind::record(mind))
}

/// Resolve when a halt lands after `baseline`.
///
/// Returns only on a halt or a transport failure, so this is always the loser of its `select!` unless the
/// operator actually halted: a subscription the kernel ends leaves the provider to finish on its own.
// r[impl minds.halt]
async fn halted(connection: &Connection, mind: &str, baseline: &Value) -> Result<(), String> {
    let form = halt_form(mind);
    let mut watch = wire::request(connection, Op::Watch, form.as_bytes()).await?;
    while let Frame::Sample(bytes) = wire::frame(&mut watch).await? {
        let value = clave_lang::read(std::str::from_utf8(&bytes).map_err(wire::message)?)?;
        if &value != baseline {
            return Ok(());
        }
    }
    std::future::pending::<()>().await;
    Ok(())
}

/// Run one provider request: open the streaming entry, dispatch, then write the completed batch.
// r[impl minds.provider]
// r[impl minds.remote]
async fn dispatch(
    connection: &Connection,
    mind: &str,
    owner: PublicKey,
    active: &stream::Active,
    tail: &str,
    mut turn: Turn<'_>,
    history: &state::History,
) -> Result<bool, String> {
    let index = history.entries.len();
    let request = turn.fresh_id();
    let stream_id = turn.fresh_id();
    // r[impl minds.model-rank]
    // Clamp against the ceiling as it is right now, not as it was when the mind attached, so an admin
    // change reaches a turn already in progress. An unranked tuple faults before anything is dispatched.
    let model = match clamp(connection, mind).await? {
        Ok(model) => model,
        Err(detail) => {
            let entry = data_entry(
                &turn.fresh_id(),
                now(),
                "finish",
                &Value::Map(
                    map([
                        ("request_id", string(&request)),
                        ("reason", Value::sym("unranked_model")),
                        ("detail", Value::String(detail)),
                    ])
                    .into(),
                ),
            );
            return commit(
                connection,
                mind,
                tail,
                Some(&history.branch),
                None,
                &[entry],
            )
            .await;
        }
    };
    let provider = Provider::named(model.provider())
        .ok_or_else(|| format!("catalog ranked unknown provider {}", model.provider()))?;
    let (system, context) = turn
        .startup
        .expect("needs_inference requires a startup entry");
    let input = Request {
        messages: {
            let mut messages = vec![crate::providers::Message::Text("system", system)];
            if !context.is_empty() {
                messages.push(crate::providers::Message::Text("user", context));
            }
            messages.extend_from_slice(&turn.messages);
            messages
        },
        tools: &[crate::providers::CLAVE],
        model: Some(model.model()),
        thinking_level: Some(model.thinking()),
        paused: turn.paused,
    };

    // r[impl minds.halt]
    // Read before the entry is opened: a halt between the two changes the tail and `open` loses the race
    // instead, so no halt can slip into the gap and be mistaken for the baseline.
    let baseline = &history.halt;
    let parts = active.begin(&request);
    let opened = state::open(
        connection,
        mind,
        tail,
        &history.branch,
        index,
        &stream::entry_form(&stream_id, now(), &owner, &active.route, &request),
    )
    .await?;
    if !opened {
        active.end();
        return Ok(true);
    }

    // r[impl minds.stream-volatile]
    // Deltas accumulate into the entry's one invocation. Nothing is written to the transcript per delta.
    let mut emit = |channel: &str, index: usize, delta: &str| {
        parts.push(channel, index, delta);
        Ok(())
    };
    // r[impl minds.halt]
    let outcome = tokio::select! {
        reason = connection.closed() => return Err(reason.to_string()),
        result = halted(connection, mind, baseline) => { result?; Err(Stop::Halted) }
        result = provider.infer(&input, &mut emit) => result.map_err(Stop::Provider),
    };
    parts.finish(match &outcome {
        Err(Stop::Provider(error)) => Err(error.clone()),
        _ => Ok(()),
    });
    // Let the original invocation settle before retiring its reverse-call route, even for a fast provider.
    let live = format!(
        "(get (get (get {} {index}) 3) 'parts)",
        state::entries(mind)
    );
    match mind::query(connection, &live).await {
        Err(error) if outcome.is_ok() => return Err(error),
        _ => {}
    }
    let entries = finished_entries(&mut turn, &request, &stream_id, &parts, outcome);
    state::complete(
        connection,
        mind,
        index,
        &stream_id,
        Some(&history.branch),
        &entries.0,
        &entries.1,
    )
    .await?;
    active.end();
    Ok(true)
}

/// Resolve the mind's requested tuple against the live ceiling.
///
/// `Err(detail)` is a fault to record rather than a driver failure: an unlisted or over-ceiling tuple is a
/// state problem the mind's owner can fix, and r[minds.model-rank] requires it to fault before dispatch.
// r[impl minds.model-rank]
async fn clamp(connection: &Connection, mind: &str) -> Result<Result<ModelConfig, String>, String> {
    let tuples = format!(
        "(list (get {} 'model) (get minds/ceilings \"{mind}\"))",
        mind::record(mind)
    );
    let Value::List(values) = mind::query(connection, &tuples).await? else {
        return Err("missing model configuration".into());
    };
    let Some(requested) = values.front().and_then(ModelConfig::from_value) else {
        return Ok(Err("the mind's requested model is not ranked".into()));
    };
    let ceiling = values.get(1).ok_or("missing mind ceiling")?;
    let Some(ceiling) = ModelConfig::from_value(ceiling) else {
        return Ok(Err(format!(
            "the mind's ceiling {} is not ranked",
            print(ceiling)
        )));
    };
    Ok(Ok(requested.clamped_to(ceiling)))
}

/// The completed streaming entry and the batch that follows it.
// r[impl minds.tool]
// r[impl minds.stream-volatile]
fn finished_entries(
    turn: &mut Turn<'_>,
    request: &str,
    stream_id: &str,
    parts: &stream::Parts,
    outcome: Result<Response, Stop>,
) -> (String, Vec<String>) {
    // r[impl minds.halt]
    let status = match &outcome {
        Ok(_) => "complete",
        Err(Stop::Provider(_)) => "provider_error",
        Err(Stop::Halted) => "halted",
    };
    let completed = data_entry(
        stream_id,
        now(),
        "stream",
        &Value::Map(
            map([
                ("request_id", string(request)),
                ("status", Value::sym(status)),
                ("parts", parts.value()),
            ])
            .into(),
        ),
    );
    let mut appends = Vec::new();
    let mut append = |turn: &mut Turn<'_>, kind: &str, mut fields: turn::Map| {
        fields.insert(Value::sym("request_id"), string(request));
        appends.push(data_entry(
            &turn.fresh_id(),
            now(),
            kind,
            &Value::Map(fields.into()),
        ));
    };
    match outcome {
        // r[impl minds.halt]
        Err(Stop::Halted) => append(
            turn,
            "finish",
            map([
                ("reason", Value::sym("halted")),
                ("detail", Value::String(HALT_DETAIL.to_owned())),
            ]),
        ),
        Err(Stop::Provider(error)) => append(
            turn,
            "finish",
            map([
                ("reason", Value::sym("provider_error")),
                ("detail", Value::String(error)),
            ]),
        ),
        Ok(response) => {
            if let Some(summary) = response.summary {
                append(turn, "thinking", map([("text", Value::String(summary))]));
            }
            if let Some(answer) = response.answer {
                append(
                    turn,
                    "statement",
                    map([
                        ("role", Value::sym("assistant")),
                        ("text", Value::String(answer)),
                    ]),
                );
            }
            // r[impl minds.tool]
            // Only a batch the provider authorised reaches the transcript; `calls` is already cleared unless
            // the reason is tool_use, so a truncated generation queues nothing.
            for call in response.calls {
                let mut fields = map([
                    ("tool", string(crate::providers::CLAVE.name)),
                    ("status", Value::sym("queued")),
                    ("source", Value::String(call.source)),
                ]);
                if let Some(id) = call.wire_id {
                    fields.insert(Value::sym("provider_call_id"), Value::String(id));
                }
                append(turn, "tool_call", fields);
            }
            append(turn, "usage", usage(&response.usage));
            let mut fields = map([
                ("reason", Value::sym(response.reason)),
                ("raw_reason", Value::String(response.raw_reason)),
            ]);
            if let Some(replay) = response.replay {
                fields.insert(Value::sym("replay"), Value::String(replay.data));
                fields.insert(Value::sym("replay_provider"), string(replay.provider));
            }
            append(turn, "finish", fields);
        }
    }
    (completed, appends)
}

// r[impl minds.remote]
/// Usage as transcript data. The field names are the legacy ones, so the wire-visible map is unchanged even
/// though providers now report plain Rust numbers.
fn usage(usage: &crate::providers::Usage) -> turn::Map {
    let mut fields = turn::Map::new();
    let mut number = |name: &str, value: Option<u64>| {
        if let Some(value) = value {
            fields.insert(Value::sym(name), Value::num(value as f64));
        }
    };
    number("input_tokens", usage.input_tokens);
    number("output_tokens", usage.output_tokens);
    number("cached_input_tokens", usage.cached_input_tokens);
    number("reasoning_output_tokens", usage.reasoning_output_tokens);
    if let Some(cost) = &usage.cost {
        fields.insert(
            Value::sym("cost"),
            Value::Map(
                map([
                    ("currency", string(cost.currency)),
                    ("micros", Value::num(cost.micros as f64)),
                    ("source", string(cost.source)),
                ])
                .into(),
            ),
        );
    }
    fields
}
