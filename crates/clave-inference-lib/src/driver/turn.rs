//! Interpret ordered transcript entries as provider messages and pending tool calls.
use crate::mind::{random_id, valid_id};
use crate::providers::{Call, Message};
use clave_lang::Value;
use im::Vector;
use std::collections::{HashSet, VecDeque};

// r[impl minds.scheduler]
pub(crate) type Map = im::OrdMap<Value, Value>;

// r[impl minds.scheduler]
pub(crate) fn string(s: &str) -> Value {
    Value::String(s.to_owned())
}

// r[impl minds.scheduler]
pub(crate) fn map<const N: usize>(fields: [(&str, Value); N]) -> Map {
    fields
        .into_iter()
        .map(|(k, v)| (Value::sym(k), v))
        .collect()
}

// r[impl minds.scheduler]
pub(crate) fn text(v: &Value) -> Option<&str> {
    match v {
        Value::String(s) => Some(s),
        _ => None,
    }
}

// r[impl minds.scheduler]
pub(crate) fn symbol(v: &Value) -> Option<&str> {
    match v {
        Value::Symbol(s) => Some(s),
        _ => None,
    }
}

// r[impl minds.scheduler]
/// A parsed entry envelope. `data` stays borrowed so messages can borrow their text from the transcript.
pub(crate) struct Entry<'a> {
    pub id: &'a str,
    pub kind: &'a str,
    pub data: &'a Map,
}

// r[impl minds.scheduler]
impl<'a> Entry<'a> {
    // r[impl minds.scheduler]
    pub fn read(value: &'a Value) -> Option<Self> {
        let Value::List(fields) = value else {
            return None;
        };
        if fields.len() != 4 {
            return None;
        }
        let id = text(&fields[0])?;
        if !valid_id(id) || !matches!(fields[1], Value::Number(_)) {
            return None;
        }
        let Value::Map(data) = &fields[3] else {
            return None;
        };
        Some(Self {
            id,
            kind: symbol(&fields[2])?,
            data: &data.entries,
        })
    }

    // r[impl minds.scheduler]
    pub fn field(&self, name: &str) -> Option<&'a Value> {
        self.data.get(&Value::sym(name))
    }
}

// r[impl minds.scheduler]
/// What the transcript says about the conversation so far, and whether it wants another provider request.
///
/// `startup` is the captured system and initial user prompt. Setup writes that entry before `run_mind` is
/// called and the prompts are mind-locked thereafter, so the driver reads it and never reconstructs it.
#[derive(Default)]
pub(crate) struct Turn<'a> {
    pub consumed: usize,
    pub messages: Vec<Message<'a>>,
    pub calls: VecDeque<Call<'a>>,
    pub startup: Option<(&'a str, &'a str)>,
    /// A turn is open: the last thing in the transcript was input, not a completed assistant answer.
    pub pending: bool,
    /// The previous request ended in `pause_turn`, so the next one resumes rather than starts.
    pub paused: bool,
    /// A request is in flight. Nothing may be dispatched while this is set.
    pub active: bool,
    pub ids: HashSet<String>,
}

// r[impl minds.scheduler]
// r[impl minds.tool]
impl<'a> Turn<'a> {
    // r[impl minds.scheduler]
    pub fn read(entries: &'a Vector<Value>) -> Option<Self> {
        let mut turn = Self::default();
        let mut assistant_request = None;
        let mut response_start = 0;
        let mut last_request = None;
        let mut handed_off = false;
        let mut finished = HashSet::new();
        for value in entries {
            let entry = Entry::read(value)?;
            if !turn.ids.insert(entry.id.into()) {
                return None;
            }
            let request = entry.field("request_id").and_then(text);
            if let Some(id) = request {
                turn.ids.insert(id.into());
            }
            if last_request != request {
                response_start = turn.messages.len();
                last_request = request;
            }
            // A pending tool call blocks everything except its own completion. Ordering here is what keeps a
            // model's call adjacent to its result when the conversation is replayed to a provider.
            if !turn.calls.is_empty()
                && !matches!(entry.kind, "tool_result" | "usage" | "finish" | "tool_call")
            {
                if (handed_off || turn.calls.front().is_some_and(|call| call.synthetic))
                    && entry.kind == "statement"
                {
                    break;
                }
                return None;
            }
            turn.consumed += 1;
            match entry.kind {
                // r[impl minds.startup]
                "startup" if turn.startup.is_none() => {
                    turn.pending = true;
                    turn.startup = Some((
                        text(entry.field("system")?)?,
                        text(entry.field("context")?)?,
                    ));
                }
                "statement" => {
                    let role = symbol(entry.field("role")?)?;
                    turn.messages
                        .push(Message::Text(role, text(entry.field("text")?)?));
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
                // A completed tool result is input in its own right: it can start the next request.
                "tool_completion" => {
                    turn.messages.push(Message::Text(
                        "tool_completion",
                        text(entry.field("text")?)?,
                    ));
                    turn.pending = true;
                    turn.paused = false;
                }
                // r[impl minds.tool]
                // r[impl minds.synthetic-tool]
                "tool_call" => {
                    let request = request?;
                    let synthetic = match entry.field("origin") {
                        Some(origin) => match symbol(origin)? {
                            "terminal" => true,
                            "model" => false,
                            _ => return None,
                        },
                        None => false,
                    };
                    // A model's call is legitimate only inside a request it actually asked in. A terminal
                    // hook has no such request, so its call stands alone: it is its own request, and only
                    // one of them may be outstanding. Everything else is a forged or replayed call.
                    let legitimate = if synthetic {
                        request == entry.id
                            && !turn.active
                            && !turn.pending
                            && turn.startup.is_some()
                            && turn.calls.is_empty()
                    } else {
                        turn.pending || assistant_request == Some(request)
                    };
                    let status = symbol(entry.field("status")?)?;
                    if !legitimate
                        || !matches!(status, "queued" | "running")
                        || finished.contains(request)
                        || text(entry.field("tool")?)? != crate::providers::CLAVE.name
                    {
                        return None;
                    }
                    let call = Call {
                        started: status == "running",
                        synthetic,
                        id: entry.id,
                        wire_id: entry
                            .field("provider_call_id")
                            .and_then(text)
                            .unwrap_or(entry.id),
                        request_id: request,
                        source: text(entry.field("source")?)?,
                        retry_safe: synthetic
                            && entry.field("retry-safe") == Some(&Value::sym("true")),
                    };
                    turn.calls.push_back(call);
                    turn.messages.push(Message::Call(call));
                }
                // r[impl minds.tool]
                "tool_result" => {
                    let call = turn.calls.pop_front()?;
                    if text(entry.field("call_id")?)? != call.id
                        || text(entry.field("request_id")?)? != call.request_id
                    {
                        return None;
                    }
                    let status = symbol(entry.field("status")?)?;
                    if !matches!(status, "ok" | "error") {
                        return None;
                    }
                    turn.messages.push(Message::Result {
                        call,
                        status,
                        output: text(entry.field("output")?)?.into(),
                    });
                    if turn.calls.is_empty() {
                        handed_off = false;
                    }
                    // r[impl minds.synthetic-tool]
                    // A terminal hook's call is input in its own right, like a completed tool result: the
                    // model has never seen it, so its outcome opens a turn rather than continuing one.
                    if call.synthetic {
                        turn.pending = true;
                        turn.paused = false;
                    }
                }
                // r[impl minds.stream-volatile]
                // An entry still marked active means a request was in flight. The driver closes it before
                // dispatching anything new; `active` is what tells it to.
                "stream" => {
                    request?;
                    match symbol(entry.field("status")?)? {
                        "active" => turn.active = true,
                        "complete" | "interrupted" | "provider_error" => (),
                        _ => return None,
                    }
                }
                "finish" => {
                    // r[impl minds.remote]
                    // Opaque vendor content for the immediately preceding response, so a provider switch can
                    // drop another vendor's reasoning rather than replaying it as text.
                    if let Some(data) = entry.field("replay").and_then(text) {
                        let count = turn.messages.len() - response_start;
                        turn.messages.push(Message::Replay {
                            provider: text(entry.field("replay_provider")?)?,
                            data,
                            count,
                        });
                    }
                    let reason = symbol(entry.field("reason")?)?;
                    if let Some(request) = request
                        && !finished.insert(request)
                    {
                        return None;
                    }
                    let open = turn.pending || (request.is_some() && request == assistant_request);
                    assistant_request = None;
                    handed_off = reason == "tool_use" && !turn.calls.is_empty();
                    if !handed_off && !turn.calls.is_empty() {
                        return None;
                    }
                    // r[impl minds.stream-volatile]
                    // An interrupted or faulted request is finished, not retried. Nothing reopens the turn,
                    // so the request is never replayed.
                    turn.paused = open && reason == "pause_turn";
                    turn.pending = turn.paused || handed_off;
                }
                "thinking" | "usage" => (),
                _ => return None,
            }
        }
        // r[impl minds.synthetic-tool]
        // A model's call is only executable once its request handed off; a terminal hook's call needs no
        // such authorisation, since nothing is still generating it.
        (turn.calls.is_empty() || handed_off || turn.calls.iter().all(|call| call.synthetic))
            .then_some(turn)
    }

    /// r[minds.scheduler]: user input or a completed tool result starts inference; an active request, an
    /// empty transcript or a completed assistant answer does not.
    // r[impl minds.scheduler]
    pub fn needs_inference(&self) -> bool {
        !self.active && self.pending && self.calls.is_empty() && self.startup.is_some()
    }

    // r[impl minds.scheduler]
    /// An identifier no entry in this transcript already uses, including request identifiers.
    pub fn fresh_id(&mut self) -> String {
        loop {
            let id = random_id();
            if self.ids.insert(id.clone()) {
                return id;
            }
        }
    }
}
