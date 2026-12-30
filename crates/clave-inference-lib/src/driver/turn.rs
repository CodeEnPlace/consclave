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

    // r[impl minds.tool]
    fn call(&self, started: bool, synthetic: bool) -> Option<Call<'a>> {
        Some(Call {
            started,
            synthetic,
            id: self.id,
            wire_id: self
                .field("provider_call_id")
                .and_then(text)
                .unwrap_or(self.id),
            request_id: text(self.field("request_id")?)?,
            source: text(self.field("source")?)?,
            retry_safe: synthetic && self.field("retry-safe") == Some(&Value::sym("true")),
        })
    }

    // r[impl minds.tool]
    fn result(&self, call: Call<'a>) -> Option<Message<'a>> {
        let output = match symbol(self.field("status")?)? {
            "ok" => Ok(self.field("output")?),
            "error" => Err(text(self.field("output")?)?),
            "blocked" => Err(text(self.field("diagnostic")?)?),
            _ => return None,
        };
        Some(Message::Result { call, output })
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
    /// The turn was halted and nothing has since given the mind new input.
    // r[impl minds.halt]
    pub halted: bool,
    pub ids: HashSet<String>,
}

/// Why a queued call must be recorded as a fault instead of being run, if it must.
///
/// r[minds.halt] lets a tool that is already running finish, so only a call this driver has not claimed is
/// abandoned. r[minds.tool-recovery] owns the other case: a claimed call whose process died.
// r[impl minds.halt]
// r[impl minds.tool-recovery]
pub(crate) fn blocked(call: &Call<'_>, halted: bool) -> Option<&'static str> {
    if call.started && !call.retry_safe {
        Some("tool execution interrupted; outcome unknown")
    } else if halted && !call.started {
        Some("halted before the call ran")
    } else {
        None
    }
}

// r[impl minds.scheduler]
// r[impl minds.tool]
impl<'a> Turn<'a> {
    // r[impl minds.scheduler]
    pub fn read(entries: &'a Vector<Value>) -> Option<Self> {
        Self::default().read_from(entries)
    }

    // r[impl tui.history-replay]
    fn read_from(mut self, entries: &'a Vector<Value>) -> Option<Self> {
        let turn = &mut self;
        let mut assistant_request = None;
        let mut response_start = 0;
        let mut last_request = None;
        let mut handed_off = false;
        let mut finished = HashSet::new();
        for value in entries.iter().skip(turn.consumed) {
            let entry = Entry::read(value)?;
            if !turn.ids.insert(entry.id.into()) {
                return None;
            }
            // Presentation metadata and config observations can land between any two provider or tool entries.
            // r[impl tui.sidebar-metadata]
            if matches!(entry.kind, "model_change" | "sidebar") {
                turn.consumed += 1;
                continue;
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
                && !matches!(
                    entry.kind,
                    "tool_result" | "usage" | "finish" | "tool_call" | "terminate" | "halt"
                )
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
                            turn.halted = false;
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
                    turn.pending = !turn.halted;
                    turn.paused = false;
                }
                // r[impl minds.halt]
                // A halt closes the turn: the request it cancelled is finished, a call it beat to the
                // runner is abandoned, and only new input makes the mind ask for anything again.
                "terminate" | "halt" => {
                    assistant_request = None;
                    turn.pending = false;
                    turn.paused = false;
                    turn.halted = true;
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
                    let call = entry.call(status == "running", synthetic)?;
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
                    turn.messages.push(entry.result(call)?);
                    if turn.calls.is_empty() {
                        handed_off = false;
                    }
                    // r[impl minds.synthetic-tool]
                    // A terminal hook's call is input in its own right, like a completed tool result: the
                    // model has never seen it, so its outcome opens a turn rather than continuing one.
                    if call.synthetic && !turn.halted {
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
                        // r[impl minds.halt]
                        "complete" | "interrupted" | "provider_error" | "halted" => (),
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
            .then_some(self)
    }

    // r[impl tui.history-replay]
    pub(super) fn from_history(history: &'a super::state::History) -> Option<Self> {
        if history.branch == Value::sym("false") {
            return Self::read(&history.entries);
        }
        let boundary = match &history.tail {
            Value::String(tail) => {
                1 + history
                    .entries
                    .iter()
                    .position(|v| Entry::read(v).is_some_and(|e| e.id == tail))?
            }
            Value::Symbol(s) if s == "false" => 0,
            _ => return None,
        };
        let mut turn = Self {
            consumed: boundary,
            halted: true,
            ..Self::default()
        };
        if let Some(start) = Entry::read(&history.startup) {
            turn.startup = Some((
                text(start.field("system")?)?,
                text(start.field("context")?)?,
            ));
        }
        // An edited prefix is context only. Pair tools by ID and omit incomplete exchanges and stale vendor signatures.
        let prefix = || history.entries.iter().take(boundary);
        let results: HashSet<_> = prefix()
            .filter_map(Entry::read)
            .filter(|e| e.kind == "tool_result")
            .filter_map(|e| e.field("call_id").and_then(text))
            .collect();
        let mut calls = std::collections::HashMap::new();
        for value in prefix() {
            let entry = Entry::read(value)?;
            turn.ids.insert(entry.id.to_owned());
            if let Some(request) = entry.field("request_id").and_then(text) {
                turn.ids.insert(request.to_owned());
            }
            match entry.kind {
                "startup" => {
                    turn.startup = Some((
                        text(entry.field("system")?)?,
                        text(entry.field("context")?)?,
                    ))
                }
                "statement" => turn.messages.push(Message::Text(
                    symbol(entry.field("role")?)?,
                    text(entry.field("text")?)?,
                )),
                "tool_completion" => turn.messages.push(Message::Text(
                    "tool_completion",
                    text(entry.field("text")?)?,
                )),
                "tool_call" if results.contains(entry.id) => {
                    let call =
                        entry.call(true, entry.field("origin") == Some(&Value::sym("terminal")))?;
                    calls.insert(entry.id, call);
                    turn.messages.push(Message::Call(call));
                }
                "tool_result" => {
                    if let Some(call) = calls.remove(text(entry.field("call_id")?)?) {
                        turn.messages.push(entry.result(call)?);
                    }
                }
                _ => (),
            }
        }
        turn.read_from(&history.entries)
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

// r[verify minds.synthetic-tool]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.synthetic-tool]
    fn entry(id: &str, kind: &str, fields: Map) -> Value {
        Value::list([
            string(id),
            Value::num(0.0),
            Value::sym(kind),
            Value::Map(fields.into()),
        ])
    }

    // r[verify tui.history-replay]
    #[test]
    fn forked_tool_exchanges_are_context_and_never_pending_work() {
        use super::super::state::History;
        let mut prefix = idle();
        let startup = prefix[0].clone();
        prefix.push(synthetic(
            "bbbbbbbb",
            "queued",
            [
                ("retry-safe", Value::sym("true")),
                ("attempt", Value::num(1.0)),
            ],
        ));
        let mut history = History {
            entries: prefix.into_iter().collect(),
            branch: string("branch01"),
            tail: string("bbbbbbbb"),
            startup,
        };
        let cut = Turn::from_history(&history).unwrap();
        assert!(cut.calls.is_empty() && cut.halted && !cut.needs_inference());
        assert!(!cut.messages.iter().any(|m| matches!(m, Message::Call(_))));
        history.entries.push_back(result(
            "bbbbbbbb",
            "bbbbbbbb",
            Value::list([Value::sym("original"), Value::sym("result")]),
        ));
        history.tail = string("cccccccc");
        history.entries.push_back(entry(
            "dddddddd",
            "statement",
            map([("role", Value::sym("user")), ("text", string("continue"))]),
        ));
        let resumed = Turn::from_history(&history).unwrap();
        assert!(resumed.calls.is_empty() && resumed.needs_inference());
        assert!(
            resumed.messages.iter().any(
                |m| matches!(m, Message::Result { output: Ok(value), .. } if **value == Value::list([Value::sym("original"), Value::sym("result")]))
            )
        );
    }

    /// An idle transcript: prompts captured, one answer given, nothing outstanding.
    // r[verify minds.synthetic-tool]
    fn idle() -> Vec<Value> {
        vec![
            entry(
                "aaaaaaaa",
                "startup",
                map([("system", string("policy")), ("context", string(""))]),
            ),
            entry(
                "aaaaaaab",
                "statement",
                map([("role", Value::sym("assistant")), ("text", string("done"))]),
            ),
        ]
    }

    // r[verify minds.synthetic-tool]
    fn synthetic(id: &str, status: &str, fields: [(&str, Value); 2]) -> Value {
        let mut data = map([
            ("tool", string(crate::providers::CLAVE.name)),
            ("status", Value::sym(status)),
            ("source", string("(mail/take \"abcdefgh\" \"bbbbbbbb\")")),
            ("origin", Value::sym("terminal")),
            ("request_id", string(id)),
        ]);
        for (name, value) in fields {
            data.insert(Value::sym(name), value);
        }
        entry(id, "tool_call", data)
    }

    // r[verify minds.synthetic-tool]
    fn result(call: &str, request: &str, output: Value) -> Value {
        entry(
            "cccccccc",
            "tool_result",
            map([
                ("call_id", string(call)),
                ("request_id", string(request)),
                ("status", Value::sym("ok")),
                ("output", output),
            ]),
        )
    }

    // r[verify minds.tool]
    // r[verify tui.history-replay]
    #[test]
    fn current_and_forked_histories_accept_only_string_faults() {
        use super::super::state::History;
        let mut prefix = idle();
        let startup = prefix[0].clone();
        prefix.push(synthetic(
            "bbbbbbbb",
            "running",
            [
                ("retry-safe", Value::sym("true")),
                ("attempt", Value::num(1.)),
            ],
        ));
        for output in [string("boom"), Value::num(3.)] {
            let mut entries: Vector<_> = prefix.clone().into();
            entries.push_back(entry(
                "cccccccc",
                "tool_result",
                map([
                    ("call_id", string("bbbbbbbb")),
                    ("request_id", string("bbbbbbbb")),
                    ("status", Value::sym("error")),
                    ("output", output.clone()),
                ]),
            ));
            let history = History {
                entries,
                branch: string("branch01"),
                tail: string("cccccccc"),
                startup: startup.clone(),
            };
            for turn in [Turn::read(&history.entries), Turn::from_history(&history)] {
                if matches!(output, Value::String(_)) {
                    assert!(matches!(
                        turn.unwrap().messages.last(),
                        Some(Message::Result {
                            output: Err("boom"),
                            ..
                        })
                    ));
                } else {
                    assert!(turn.is_none());
                }
            }
        }
    }

    // r[verify tui.sidebar-metadata]
    #[test]
    fn sidebar_metadata_is_inert_at_idle_and_during_tool_calls() {
        let metadata = |id| entry(id, "sidebar", map([("name", string("New name"))]));
        let mut entries = idle();
        entries.push(metadata("dddddddd"));
        let transcript = entries.clone().into();
        let idle = Turn::read(&transcript).unwrap();
        assert!(!idle.needs_inference());
        entries.push(synthetic(
            "bbbbbbbb",
            "queued",
            [("a", string("")), ("b", string(""))],
        ));
        entries.push(metadata("eeeeeeee"));
        let transcript = entries.clone().into();
        let pending = Turn::read(&transcript).unwrap();
        assert_eq!(pending.calls.len(), 1);
        assert_eq!(pending.messages.len(), idle.messages.len() + 1);
        entries.push(result("bbbbbbbb", "bbbbbbbb", string("output")));
        let transcript = entries.into();
        let resolved = Turn::read(&transcript).unwrap();
        assert!(resolved.needs_inference());
        assert_eq!(resolved.messages.len(), pending.messages.len() + 1);
    }

    // r[verify minds.synthetic-tool]
    #[test]
    fn a_terminal_hooks_call_is_claimed_and_its_result_reopens_the_turn() {
        let mut entries = idle();
        entries.push(synthetic(
            "bbbbbbbb",
            "queued",
            [
                ("retry-safe", Value::sym("true")),
                ("unused", Value::sym("no")),
            ],
        ));
        let transcript: Vector<Value> = entries.clone().into();
        let turn = Turn::read(&transcript).expect("a terminal call stands on its own");
        let call = *turn
            .calls
            .front()
            .expect("the call is queued for the runner");
        assert_eq!(turn.calls.len(), 1);
        assert!(call.synthetic && !call.started && call.retry_safe);
        assert_eq!(call.id, "bbbbbbbb");
        assert_eq!(call.request_id, "bbbbbbbb");
        assert_eq!(call.wire_id, "bbbbbbbb");
        // Nothing is dispatched while the call is outstanding, and the call is in provider history.
        assert!(!turn.needs_inference());
        assert_eq!(turn.messages.last(), Some(&Message::Call(call)));

        entries.push(result(
            "bbbbbbbb",
            "bbbbbbbb",
            clave_lang::read("(message \"hello\")").unwrap(),
        ));
        let transcript: Vector<Value> = entries.into();
        let turn = Turn::read(&transcript).expect("a completed terminal call is readable");
        assert!(turn.calls.is_empty());
        assert!(turn.needs_inference(), "its result starts the next request");
        assert_eq!(
            &turn.messages[turn.messages.len() - 2..],
            &[
                Message::Call(call),
                Message::Result {
                    call,
                    output: Ok(&clave_lang::read("(message \"hello\")").unwrap()),
                },
            ]
        );
    }

    /// Only an explicit promise from the hook that wrote the call allows it to run again.
    // r[verify minds.synthetic-tool]
    #[test]
    fn an_interrupted_terminal_call_is_retried_only_where_it_says_it_is_safe() {
        for (marker, retry_safe) in [
            (Value::sym("true"), true),
            (Value::sym("false"), false),
            (string("true"), false),
            (Value::sym("unused"), false),
        ] {
            let mut entries = idle();
            entries.push(synthetic(
                "bbbbbbbb",
                "running",
                [("retry-safe", marker.clone()), ("unused", Value::sym("no"))],
            ));
            let transcript: Vector<Value> = entries.into();
            let turn = Turn::read(&transcript).expect("an interrupted terminal call is readable");
            let call = *turn
                .calls
                .front()
                .expect("it is still the runner's to settle");
            assert!(call.started);
            assert_eq!(
                call.retry_safe,
                retry_safe,
                "{}",
                clave_lang::print(&marker)
            );
        }
    }

    // r[verify minds.synthetic-tool]
    #[test]
    fn only_a_single_self_identified_terminal_call_is_accepted() {
        let rejected: [Vec<Value>; 5] = [
            // A terminal call must be its own request: anything else is attributing work to a model.
            vec![synthetic(
                "bbbbbbbb",
                "queued",
                [("request_id", string("dddddddd")), ("x", Value::sym("y"))],
            )],
            // An unknown origin, and a status the runner has no rule for.
            vec![synthetic(
                "bbbbbbbb",
                "queued",
                [("origin", Value::sym("shell")), ("x", Value::sym("y"))],
            )],
            vec![synthetic(
                "bbbbbbbb",
                "done",
                [("x", Value::sym("y")), ("z", Value::sym("w"))],
            )],
            // Two outstanding terminal calls: the hook may queue one call per terminal point.
            vec![
                synthetic(
                    "bbbbbbbb",
                    "queued",
                    [("x", Value::sym("y")), ("z", Value::sym("w"))],
                ),
                synthetic(
                    "bbbbbbbc",
                    "queued",
                    [("x", Value::sym("y")), ("z", Value::sym("w"))],
                ),
            ],
            // Without the terminal origin the same entry is a forged model call.
            vec![synthetic(
                "bbbbbbbb",
                "queued",
                [("origin", Value::sym("model")), ("x", Value::sym("y"))],
            )],
        ];
        for tail in rejected {
            let mut entries = idle();
            entries.extend(tail);
            let transcript: Vector<Value> = entries.into();
            assert!(
                Turn::read(&transcript).is_none(),
                "{}",
                clave_lang::print(transcript.back().unwrap())
            );
        }
    }

    // r[verify minds.halt]
    fn halt(id: &str) -> Value {
        entry(id, "halt", Map::new())
    }

    /// A halted turn asks for nothing more, and nothing but new input changes that.
    // r[verify minds.halt]
    #[test]
    fn a_halt_closes_the_turn_until_the_next_user_statement() {
        let mut entries = vec![
            entry(
                "aaaaaaaa",
                "startup",
                map([("system", string("policy")), ("context", string(""))]),
            ),
            entry(
                "aaaaaaab",
                "statement",
                map([("role", Value::sym("user")), ("text", string("go"))]),
            ),
            entry(
                "aaaaaaac",
                "stream",
                map([
                    ("request_id", string("dddddddd")),
                    ("status", Value::sym("halted")),
                ]),
            ),
            entry(
                "aaaaaaad",
                "finish",
                map([
                    ("request_id", string("dddddddd")),
                    ("reason", Value::sym("halted")),
                ]),
            ),
        ];
        let transcript: Vector<Value> = entries.clone().into();
        let open = Turn::read(&transcript).expect("a cancelled request is readable");
        assert!(!open.needs_inference(), "the cancelled request is finished");
        assert!(!open.halted, "the halt entry has not arrived yet");

        entries.push(halt("aaaaaaae"));
        let transcript: Vector<Value> = entries.clone().into();
        let stopped = Turn::read(&transcript).expect("a halted transcript is readable");
        assert!(stopped.halted && !stopped.pending && !stopped.needs_inference());

        entries.push(entry(
            "aaaaaaaf",
            "statement",
            map([("role", Value::sym("user")), ("text", string("again"))]),
        ));
        let transcript: Vector<Value> = entries.into();
        let resumed = Turn::read(&transcript).expect("input after a halt is readable");
        assert!(
            resumed.needs_inference() && !resumed.halted,
            "the next user statement resumes inference"
        );
    }

    /// r[minds.halt]: the runner abandons a call it has not claimed and leaves a claimed one alone.
    // r[verify minds.halt]
    // r[verify minds.tool-recovery]
    #[test]
    fn a_halt_abandons_a_call_that_has_not_started_and_no_other() {
        let call = |started, retry_safe| Call {
            started,
            synthetic: retry_safe,
            retry_safe,
            id: "bbbbbbbb",
            wire_id: "bbbbbbbb",
            request_id: "dddddddd",
            source: "(+ 1 2)",
        };
        assert_eq!(
            blocked(&call(false, false), true),
            Some("halted before the call ran")
        );
        assert_eq!(blocked(&call(false, false), false), None);
        assert_eq!(
            blocked(&call(true, false), false),
            Some("tool execution interrupted; outcome unknown"),
            "a halt is not what decides a claimed call's outcome"
        );
        assert_eq!(
            blocked(&call(true, false), true),
            blocked(&call(true, false), false)
        );
        assert_eq!(
            blocked(&call(true, true), true),
            None,
            "a retry-safe call may still recover its result"
        );
    }

    /// A tool already running when the halt arrives records its result, and the mind then stops.
    // r[verify minds.halt]
    // r[verify minds.tool]
    #[test]
    fn a_tool_running_at_the_halt_keeps_its_result_and_leaves_the_mind_idle() {
        let mut data = map([
            ("tool", string(crate::providers::CLAVE.name)),
            ("status", Value::sym("running")),
            ("source", string("(+ 1 2)")),
            ("request_id", string("dddddddd")),
            ("origin", Value::sym("model")),
        ]);
        data.insert(Value::sym("unused"), Value::sym("no"));
        let transcript: Vector<Value> = vec![
            entry(
                "aaaaaaaa",
                "startup",
                map([("system", string("policy")), ("context", string(""))]),
            ),
            entry(
                "aaaaaaab",
                "statement",
                map([("role", Value::sym("user")), ("text", string("run it"))]),
            ),
            entry("bbbbbbbb", "tool_call", data),
            entry(
                "eeeeeeee",
                "finish",
                map([
                    ("request_id", string("dddddddd")),
                    ("reason", Value::sym("tool_use")),
                ]),
            ),
            halt("ffffffff"),
            result("bbbbbbbb", "dddddddd", Value::num(3.)),
        ]
        .into();
        let turn = Turn::read(&transcript).expect("a result landing after a halt is readable");
        assert!(turn.calls.is_empty());
        assert!(
            !turn.needs_inference(),
            "the halted turn does not continue into another request"
        );
        assert!(matches!(
            turn.messages.last(),
            Some(Message::Result { output: Ok(value), .. }) if **value == Value::num(3.)
        ));
    }

    // r[verify minds.synthetic-tool]
    // r[verify minds.tool]
    #[test]
    fn a_models_own_call_is_never_retry_safe() {
        let mut data = map([
            ("tool", string(crate::providers::CLAVE.name)),
            ("status", Value::sym("running")),
            ("source", string("(+ 1 2)")),
            ("request_id", string("dddddddd")),
            (
                "recovery",
                string("(mail/receipt \"abcdefgh\" \"bbbbbbbb\")"),
            ),
        ]);
        data.insert(Value::sym("provider_call_id"), string("call_1"));
        let transcript: Vector<Value> = vec![
            entry(
                "aaaaaaaa",
                "startup",
                map([("system", string("policy")), ("context", string(""))]),
            ),
            entry("bbbbbbbb", "tool_call", data),
            entry(
                "eeeeeeee",
                "finish",
                map([
                    ("request_id", string("dddddddd")),
                    ("reason", Value::sym("tool_use")),
                ]),
            ),
        ]
        .into();
        let turn = Turn::read(&transcript).expect("a handed-off model call is executable");
        let call = *turn.calls.front().expect("the model's call is queued");
        assert!(!call.synthetic && call.started);
        assert_eq!(call.wire_id, "call_1");
        assert!(
            !call.retry_safe,
            "a model cannot promise its own idempotence"
        );
    }
}
