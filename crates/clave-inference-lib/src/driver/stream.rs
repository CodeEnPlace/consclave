//! The volatile half of a streaming response.
//!
//! r[minds.stream-volatile]: a streaming response occupies one transcript entry with a stable ID, and its
//! external invocation publishes cumulative provisional content. One invocation serves the whole request and
//! publishes a single map of every part, so a reader peeks one value and sees the running total.
//!
//! The entry carrying it is the one transcript entry the driver builds as an *evaluated* form rather than
//! quoted data, and the handle is *called* rather than merely constructed: a quoted
//! `(clave/external-mutation ...)` is an inert four-element list, and an uncalled handle is an external
//! reference, not a result. Only running the call stores a Volatile under the entry's stable ID. Every other
//! entry the driver writes is inert quoted data.
//!
//! Providers hand us deltas (channel, provider block index, new text); the cumulative total is assembled
//! here, because only the driver can decide what one entry's content is across vendors that number their
//! blocks differently.
use clave_kernel_lib::wire::{self, Op, Request};
use clave_lang::{Value, print, read};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};

// r[impl minds.stream-volatile]
type Key = (String, usize);

// r[impl minds.stream-volatile]
/// Every part's running total, and whether the provider call has ended.
#[derive(Clone, Default, PartialEq)]
struct Snapshot {
    parts: BTreeMap<Key, String>,
    terminal: Option<Result<(), String>>,
}

// r[impl minds.stream-volatile]
impl Snapshot {
    // r[impl minds.stream-volatile]
    /// The provisional or final value a reader sees: one plain map keyed `(channel index)`.
    fn value(&self) -> Value {
        Value::Map(
            self.parts
                .iter()
                .map(|((channel, index), text)| {
                    (
                        Value::list([Value::sym(channel), Value::num(*index as f64)]),
                        Value::String(text.clone()),
                    )
                })
                .collect::<im::OrdMap<_, _>>()
                .into(),
        )
    }
}

// r[impl minds.stream-volatile]
/// One request's cumulative content. Shared between the turn pushing deltas and the task answering readers.
///
/// One request means one invocation and therefore one publication point, not one per part.
#[derive(Clone)]
pub(crate) struct Parts(Arc<watch::Sender<Snapshot>>);

// r[impl minds.stream-volatile]
impl Parts {
    // r[impl minds.stream-volatile]
    fn new() -> Self {
        Self(Arc::new(watch::channel(Snapshot::default()).0))
    }

    /// Append a provider delta and publish the new total. Empty deltas are dropped: republishing an
    /// unchanged value would wake every reader for nothing.
    // r[impl minds.stream-volatile]
    pub fn push(&self, channel: &str, index: usize, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.0.send_modify(|snapshot| {
            snapshot
                .parts
                .entry((channel.to_owned(), index))
                .or_default()
                .push_str(delta);
        });
    }

    /// Mark the request complete. Readers still attached receive the final map as their terminal value.
    // r[impl minds.stream-volatile]
    pub fn finish(&self, result: Result<(), String>) {
        self.0
            .send_modify(|snapshot| snapshot.terminal = Some(result));
    }

    // r[impl minds.stream-volatile]
    /// The cumulative content, for writing the completed entry back into the transcript as plain data.
    pub fn value(&self) -> Value {
        self.0.borrow().value()
    }
}

// r[impl minds.stream-volatile]
/// Which request, if any, is currently streaming.
///
/// One attachment runs one turn at a time, so one accept loop serves whichever request is live. A call
/// naming any other request — an entry left behind by an interrupted run, or a restarted process — is
/// answered with a fault rather than with this request's content.
#[derive(Clone)]
pub(crate) struct Active {
    pub route: String,
    current: Arc<Mutex<Option<(String, Parts)>>>,
}

// r[impl minds.stream-volatile]
impl Active {
    // r[impl minds.stream-volatile]
    pub fn new(route: String) -> Self {
        Self {
            route,
            current: Default::default(),
        }
    }

    // r[impl minds.stream-volatile]
    pub fn begin(&self, request: &str) -> Parts {
        let parts = Parts::new();
        *self.current.lock().expect("active stream") = Some((request.to_owned(), parts.clone()));
        parts
    }

    // r[impl minds.stream-volatile]
    pub fn end(&self) {
        *self.current.lock().expect("active stream") = None;
    }

    // r[impl minds.stream-volatile]
    fn get(&self, request: &str) -> Option<Parts> {
        match &*self.current.lock().expect("active stream") {
            Some((active, parts)) if active == request => Some(parts.clone()),
            _ => None,
        }
    }
}

// r[impl minds.stream-volatile]
/// The form that creates the streaming entry.
///
/// Built with `list` and `assoc` around a called `clave/external-mutation` handle, so the kernel runs the
/// invocation and stores the resulting Volatile under this entry's stable ID. The path carries only the
/// agreed route and the request ID, so a caller cannot address anything else in the driver and nothing in it
/// ever becomes a filesystem path.
pub(crate) fn entry_form(
    id: &str,
    at: u128,
    mind: &iroh::PublicKey,
    route: &str,
    request: &str,
) -> String {
    format!(
        "(list \"{id}\" {at} 'stream (assoc (assoc (assoc {{}} 'request_id \"{request}\") 'status 'active) 'parts ((clave/external-mutation \"{mind}\" '(\"{route}\" \"{request}\")))))"
    )
}

// r[impl minds.stream-volatile]
/// The request an invocation body `((path ...) (arguments ...))` addresses, if it is well formed.
///
/// The driver's invocation takes no arguments. Anything else — a different route, wrong arity, or any
/// argument at all — yields `None`, so this binding can never be used to feed the driver provider or tool
/// input from another caller.
fn addressed(body: &[u8], route: &str) -> Option<String> {
    let Ok(Value::List(call)) = std::str::from_utf8(body)
        .map_err(drop)
        .and_then(|s| read(s).map_err(drop))
    else {
        return None;
    };
    let (Some(Value::List(path)), Some(Value::List(arguments))) = (call.front(), call.get(1))
    else {
        return None;
    };
    let component = |i: usize| match path.get(i) {
        Some(Value::String(s)) => Some(s.as_str()),
        _ => None,
    };
    (call.len() == 2 && path.len() == 2 && arguments.is_empty() && component(0)? == route)
        .then(|| component(1).map(str::to_owned))?
}

/// Answer reverse calls for this attachment until it ends. One loop, whatever request is live.
// r[impl minds.stream-volatile]
pub(crate) async fn serve(mut incoming: mpsc::Receiver<Request>, active: Active) {
    let mut serving = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            req = incoming.recv(), if serving.len() < 32 => {
                let Some(req) = req else { break };
                serving.spawn(publish(req, active.clone()));
            }
            Some(_) = serving.join_next(), if !serving.is_empty() => {}
        }
    }
    serving.shutdown().await;
}

// r[impl minds.stream-volatile]
async fn publish(mut req: Request, active: Active) -> Result<(), String> {
    let parts = match addressed(&req.body, &active.route).filter(|_| req.op == Op::Eval) {
        Some(request) => active.get(&request),
        None => None,
    };
    let Some(parts) = parts else {
        // r[impl minds.stream-volatile]
        // An interrupted response faults rather than replaying its request, so a handle left in an older
        // entry must fault too, even across a restart.
        return req
            .finish(Err("this inference stream is no longer active".into()))
            .await;
    };
    let mut watcher = parts.0.subscribe();
    loop {
        let snapshot = watcher.borrow_and_update().clone();
        if let Some(result) = &snapshot.terminal {
            return req
                .finish(
                    result
                        .clone()
                        .map(|()| print(&snapshot.value()).into_bytes()),
                )
                .await;
        }
        wire::sample(&mut req.reply, print(&snapshot.value()).as_bytes()).await?;
        if watcher.changed().await.is_err() {
            return req.finish(Err("inference driver stopped".into())).await;
        }
    }
}

// r[verify minds.stream-volatile]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.stream-volatile]
    #[test]
    fn deltas_accumulate_per_channel_and_index_into_one_cumulative_map() {
        let parts = Parts::new();
        parts.push("text", 0, "Hel");
        parts.push("text", 0, "lo");
        parts.push("text", 1, "second");
        parts.push("tool_arguments", 0, "{\"a\":");
        parts.push("text", 0, "");
        assert_eq!(
            print(&parts.value()),
            "{(text 0) \"Hello\" (text 1) \"second\" (tool_arguments 0) \"{\\\"a\\\":\"}",
            "one key per (channel, index); vendors number their blocks independently"
        );
    }

    // r[verify minds.stream-volatile]
    #[test]
    fn the_streaming_entry_calls_its_invocation_rather_than_quoting_or_naming_it() {
        let mind = iroh::SecretKey::generate().public();
        let form = entry_form("aaaaaaaa", 1700000000000, &mind, "mind", "req00001");
        assert_eq!(
            form,
            format!(
                "(list \"aaaaaaaa\" 1700000000000 'stream (assoc (assoc (assoc {{}} 'request_id \"req00001\") 'status 'active) 'parts ((clave/external-mutation \"{mind}\" '(\"mind\" \"req00001\")))))"
            ),
            "a quoted handle is inert data and an uncalled handle is a reference: only the call stores a Volatile"
        );
        assert!(read(&form).is_ok(), "the kernel must be able to read it");
    }

    // r[verify minds.stream-volatile]
    #[test]
    fn only_an_argument_free_call_on_the_agreed_route_addresses_a_request() {
        assert_eq!(
            addressed(br#"(("mind" "req00001") ())"#, "mind"),
            Some("req00001".to_owned())
        );
        for rejected in [
            r#"(("other" "req00001") ())"#,
            r#"(("mind") ())"#,
            r#"(("mind" "req00001" "text") ())"#,
            // An argument would mean a caller trying to feed the driver input of its own.
            r#"(("mind" "req00001") ("injected"))"#,
            r#"(("mind" "req00001"))"#,
        ] {
            assert_eq!(
                addressed(rejected.as_bytes(), "mind"),
                None,
                "accepted {rejected}"
            );
        }
    }

    // r[verify minds.stream-volatile]
    #[test]
    fn only_the_live_request_resolves_to_its_parts() {
        let active = Active::new("mind".into());
        assert!(active.get("req00001").is_none(), "nothing is live yet");
        let parts = active.begin("req00001");
        parts.push("text", 0, "hello");
        assert!(active.get("req00001").is_some());
        assert!(
            active.get("req00002").is_none(),
            "an entry from an interrupted run must not be served this request's content"
        );
        active.end();
        assert!(active.get("req00001").is_none(), "nothing is live again");
    }
}
