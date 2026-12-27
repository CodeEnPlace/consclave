//! The terminal's iroh transport: one-shot submissions, read-only subscriptions, and the cache of settled
//! renderings the chat pane redraws from.
//!
//! The screen never touches the wire. It names a form and receives `clave_lang::Value`s and `String` faults,
//! so a pane can print a fault without a type dependency on the kernel protocol.
//!
//! r[tui.transport]: three shapes of request, separated because the kernel separates them. `run` is the run
//! protocol and can bind; `query` and `watch` are read-only, and the kernel itself refuses a binding in those
//! modes — so reading history or consulting a renderer cannot repeat an effect, whatever form the caller names.
//! A subscription stops when it is dropped, which is what makes "changing chats cancels obsolete
//! subscriptions" true without the screen having to remember to unsubscribe.
use clave_kernel_lib::{
    bind_endpoint_with_relay,
    wire::{self, Frame, Op},
};
use clave_lang::{Value, print, read};
use iroh::{Endpoint, endpoint::Connection};
use std::collections::BTreeMap;
use std::path::Path;

/// The peer to connect to: an explicit `--peer`, else `CLAVE_PEER`.
///
/// r[impl tui.transport]
pub fn peer(explicit: Option<&str>) -> Result<String, String> {
    match explicit {
        Some(peer) => Ok(peer.to_owned()),
        None => match std::env::var("CLAVE_PEER") {
            Ok(peer) if !peer.is_empty() => Ok(peer),
            Ok(_) | Err(std::env::VarError::NotPresent) => {
                Err("no peer: pass --peer or set CLAVE_PEER".into())
            }
            Err(std::env::VarError::NotUnicode(_)) => Err("invalid Unicode in CLAVE_PEER".into()),
        },
    }
}

/// One authenticated connection to a kernel.
///
/// The endpoint is held alongside the connection because dropping it would close the connection under us.
// r[impl tui.transport]
pub struct Client {
    _endpoint: Endpoint,
    connection: Connection,
}

// r[impl tui.transport]
impl Client {
    // r[impl tui.transport]
    pub(crate) fn new(endpoint: Endpoint, connection: Connection) -> Self {
        Self {
            _endpoint: endpoint,
            connection,
        }
    }

    /// Connect as the caller, under `identity`'s key when one is configured and an ephemeral key otherwise.
    // r[impl tui.transport]
    pub async fn connect(peer: &str, identity: Option<&Path>) -> Result<Self, String> {
        let address = wire::address(peer)?;
        let endpoint = bind_endpoint_with_relay(identity, None).await?;
        let connection = wire::connect(&endpoint, address).await?;
        Ok(Self {
            _endpoint: endpoint,
            connection,
        })
    }

    /// A one-shot mutating submission: the run protocol.
    // r[impl tui.transport]
    pub async fn run(&self, source: &str) -> Result<Value, String> {
        self.once(Op::Eval, source).await
    }

    /// A one-shot read-only evaluation. The kernel rejects a binding in this mode.
    // r[impl tui.transport]
    pub async fn query(&self, source: &str) -> Result<Value, String> {
        self.once(Op::Query, source).await
    }

    /// A read-only subscription. Samples arrive until the subscription is dropped or cancelled.
    // r[impl tui.transport]
    pub async fn watch(&self, source: &str) -> Result<Subscription, String> {
        Ok(Subscription {
            reply: Some(wire::request(&self.connection, Op::Watch, source.as_bytes()).await?),
        })
    }

    // r[impl tui.transport]
    async fn once(&self, op: Op, source: &str) -> Result<Value, String> {
        let bytes = wire::once(&self.connection, op, source.as_bytes()).await?;
        value(&bytes)
    }

    /// r[tui.composer]: send as the connected caller and answer with the new entry's event ID.
    ///
    /// A fault is the failure the composer retains its draft on, so it is returned rather than swallowed.
    // r[impl tui.composer]
    pub async fn send(&self, mind: &str, text: &str) -> Result<String, String> {
        match self.run(&crate::actions::send(mind, text)).await? {
            Value::String(id) => Ok(id),
            other => Err(format!("send answered {}", print(&other))),
        }
    }

    /// r[tui.inline-completion]: candidates for `index` within `expression`, read-only so completing never
    /// evaluates the form being completed.
    // r[impl tui.inline-completion]
    pub async fn completions(&self, expression: &str, index: usize) -> Result<Value, String> {
        self.query(&format!(
            "(tui/inline-sexp-helper-completions '{expression} {index})"
        ))
        .await
    }
}

/// The sidebar tree.
// r[impl tui.sidebar]
pub fn sidebar() -> String {
    "(tui/ordered-sidebar)".into()
}

/// One conversation's entry IDs, in transcript order.
// r[impl tui.messages]
pub use crate::actions::event_ids;

/// One entry's presentation.
// r[impl tui.tool-renderer]
pub fn render_event(mind: &str, id: &str) -> String {
    format!("(tui/render-event {} {})", string(mind), string(id))
}

/// A live subscription. Dropping it stops the kernel sending: the receive stream closing is the cancellation.
// r[impl tui.transport]
pub struct Subscription {
    reply: Option<wire::Reply>,
}

// r[impl tui.transport]
impl Subscription {
    /// The next sample, or `None` once the subscription has ended.
    ///
    /// A fault is reported once and ends the subscription: a watch whose form faults will not start working.
    // r[impl tui.transport]
    pub async fn next(&mut self) -> Option<Result<Value, String>> {
        let reply = self.reply.as_mut()?;
        match wire::frame(reply).await {
            // A watch's every value is a sample; it ends with an empty terminal frame when the stream closes.
            Ok(Frame::Sample(bytes)) => Some(value(&bytes)),
            Ok(Frame::Done(_)) => {
                self.reply = None;
                None
            }
            Err(reason) => {
                self.reply = None;
                Some(Err(reason))
            }
        }
    }

    /// Stop the subscription explicitly. Dropping it does the same thing.
    // r[impl tui.transport]
    pub fn cancel(self) {}
}

// r[impl tui.tool-renderer]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    Plain,
    Markdown,
}

/// How a renderer presented one entry.
///
/// r[tui.tool-renderer]: the client receives only this, never the entry itself, so the screen cannot
/// accidentally re-dispatch an invocation it is displaying.
// r[impl tui.tool-renderer]
#[derive(Clone, Debug, PartialEq)]
pub struct Presentation {
    /// False while the entry is still being produced; true once this rendering is the settled one.
    pub settled: bool,
    pub format: TextFormat,
    pub color: String,
    pub text: String,
}

// r[impl tui.tool-renderer]
impl Presentation {
    /// Read a renderer sample: `(live|final color text [format])`.
    // r[impl tui.tool-renderer]
    fn parse(sample: &Value) -> Result<Self, String> {
        if matches!(sample, Value::Symbol(s) if s == "false" || s == "null")
            || matches!(sample, Value::List(xs) if xs.is_empty())
        {
            return Ok(Self {
                settled: true,
                format: TextFormat::Plain,
                color: String::new(),
                text: String::new(),
            });
        }
        let Value::List(parts) = sample else {
            return Err("expected (live|final color text [format])".into());
        };
        let (
            Some(Value::Symbol(marker)),
            Some(Value::Symbol(color)),
            Some(Value::String(text)),
            3 | 4,
        ) = (parts.front(), parts.get(1), parts.get(2), parts.len())
        else {
            return Err("expected (live|final color text [format])".into());
        };
        let format = match parts.get(3) {
            None => TextFormat::Plain,
            Some(Value::Symbol(s)) if s == "plain" => TextFormat::Plain,
            Some(Value::Symbol(s)) if s == "markdown" => TextFormat::Markdown,
            _ => return Err("expected plain or markdown rendering format".into()),
        };
        let settled = match marker.as_str() {
            "final" => true,
            "live" => false,
            _ => return Err(format!("unknown rendering marker {marker}")),
        };
        Ok(Self {
            settled,
            format,
            color: color.clone(),
            text: text.clone(),
        })
    }
}

/// Which entry a rendering belongs to: one mind, one event ID.
// r[impl tui.event-cache]
pub type Key = (String, String);

/// The settled renderings the chat pane redraws from, and the subscriptions still producing one.
///
/// r[tui.event-cache]: an entry is watched only until its first final rendering, and a settled rendering is
/// kept for its mind and event ID, so redrawing, reordering, scrolling and switching chats all read it back
/// instead of re-watching. Live samples replace the pending rendering for the same key, which is what updates
/// an existing row rather than adding one.
// r[impl tui.event-cache]
#[derive(Default)]
pub struct Events {
    settled: BTreeMap<Key, Presentation>,
    pending: BTreeMap<Key, Presentation>,
    live: BTreeMap<Key, Subscription>,
}

// r[impl tui.event-cache]
impl Events {
    // r[impl tui.event-cache]
    pub fn new() -> Self {
        Self::default()
    }

    /// Declare the visible set for `mind`.
    ///
    /// Everything outside it stops: r[tui.transport] cancels obsolete subscriptions on a chat change, and
    /// passing the whole visible set makes it impossible for the screen to leak one by forgetting to say so.
    /// Entries that already have a settled rendering are never re-watched.
    // r[impl tui.event-cache]
    // r[impl tui.transport]
    pub async fn visible(
        &mut self,
        client: &Client,
        mind: &str,
        ids: &[String],
    ) -> Result<(), String> {
        let wanted: Vec<Key> = ids.iter().map(|id| (mind.to_owned(), id.clone())).collect();
        self.live.retain(|key, _| wanted.contains(key));
        self.pending.retain(|key, _| wanted.contains(key));
        for key in wanted {
            if self.settled.contains_key(&key) || self.live.contains_key(&key) {
                continue;
            }
            let subscription = client.watch(&render_event(&key.0, &key.1)).await?;
            self.live.insert(key, subscription);
        }
        Ok(())
    }

    /// The rendering to draw for one entry: its settled one, else the latest live sample.
    // r[impl tui.event-cache]
    pub fn get(&self, mind: &str, id: &str) -> Option<&Presentation> {
        let key = (mind.to_owned(), id.to_owned());
        self.settled.get(&key).or_else(|| self.pending.get(&key))
    }

    /// Whether anything is still being watched. `changed` answers `None` when nothing is.
    // r[impl tui.event-cache]
    pub fn watching(&self) -> usize {
        self.live.len()
    }

    /// Await the next rendering from any visible entry.
    ///
    /// A settled rendering ends its own subscription: that is "watched until its first final rendering".
    /// `None` means nothing is being watched, not that nothing ever will be.
    // r[impl tui.event-cache]
    pub async fn changed(&mut self) -> Option<(Key, Result<Presentation, String>)> {
        if self.live.is_empty() {
            return None;
        }
        let next = futures::future::select_all(self.live.iter_mut().map(|(key, subscription)| {
            Box::pin(async move { (key.clone(), subscription.next().await) })
        }));
        let ((key, sample), _, _) = next.await;
        let result = match sample {
            Some(Ok(sample)) => Presentation::parse(&sample),
            Some(Err(reason)) => Err(reason),
            // The kernel closed the stream without a final rendering. Nothing more is coming for this entry.
            None => {
                self.live.remove(&key);
                return Some((key, Err("the rendering stream closed".into())));
            }
        };
        match &result {
            Ok(rendering) if rendering.settled => {
                self.live.remove(&key);
                self.pending.remove(&key);
                self.settled.insert(key.clone(), rendering.clone());
            }
            Ok(rendering) => {
                self.pending.insert(key.clone(), rendering.clone());
            }
            Err(_) => {
                self.live.remove(&key);
            }
        }
        Some((key, result))
    }
}

/// A Clave string literal, so a mind ID or a draft cannot break out of the form it is placed in.
// r[impl tui.composer]
pub(crate) fn string(text: &str) -> String {
    print(&Value::String(text.into()))
}

// r[impl tui.transport]
fn value(bytes: &[u8]) -> Result<Value, String> {
    read(std::str::from_utf8(bytes).map_err(wire::message)?).map_err(wire::message)
}

// r[verify tui.transport]
#[cfg(test)]
mod tests {
    use super::*;
    use clave_kernel_lib::Kernel;
    use iroh::endpoint::presets;
    use std::time::Duration;
    use tokio::{task::LocalSet, time::timeout};

    /// A kernel and a client connected to it, with the `tui/` hooks this crate calls defined in Lisp.
    ///
    /// Root owns the real `lisp::install`; the tests define the same names themselves so the transport is
    /// verified against the contract rather than against root's current revision.
    // r[verify tui.transport]
    async fn connected() -> (Kernel, Client) {
        let store = Box::leak(Box::new(tempfile::tempdir().unwrap()));
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path())
            .await
            .unwrap();
        let address = kernel.addr();
        let client = Client::connect(
            &format!(
                "{}@{}",
                address.id,
                address.ip_addrs().next().expect("a direct address")
            ),
            None,
        )
        .await
        .unwrap();
        (kernel, client)
    }

    /// Define a `tui/render-event` that reads each entry's rendering out of a plain `renderings` map, so a
    /// test can settle an entry by writing to it.
    // r[verify tui.event-cache]
    async fn renderer(client: &Client) {
        client
            .run("(begin (let renderings (quote {})) 'ok)")
            .await
            .unwrap();
        client
            .run(
                "(begin (let tui/render-event (fn (mind id) (get renderings (list mind id)))) 'ok)",
            )
            .await
            .unwrap();
    }

    // r[verify tui.event-cache]
    async fn rendering(client: &Client, mind: &str, id: &str, marker: &str, text: &str) {
        client
            .run(&format!(
                "(begin (let renderings (assoc renderings (list \"{mind}\" \"{id}\") \
                 (quote ({marker} blue \"{text}\")))) 'ok)"
            ))
            .await
            .unwrap();
    }

    // r[verify tui.transport]
    #[test]
    fn a_peer_comes_from_the_flag_then_the_environment() {
        assert_eq!(peer(Some("explicit")).as_deref(), Ok("explicit"));
        // SAFETY: nextest runs each test in its own process, so no other test observes this.
        unsafe { std::env::remove_var("CLAVE_PEER") };
        assert!(peer(None).unwrap_err().contains("CLAVE_PEER"));
        unsafe { std::env::set_var("CLAVE_PEER", "from-environment") };
        assert_eq!(peer(None).as_deref(), Ok("from-environment"));
        assert_eq!(
            peer(Some("explicit")).as_deref(),
            Ok("explicit"),
            "the flag wins over the environment"
        );
    }

    // r[verify tui.transport]
    #[tokio::test(flavor = "current_thread")]
    async fn a_query_cannot_bind_what_a_run_can() {
        LocalSet::new()
            .run_until(async {
                let (kernel, client) = connected().await;
                assert_eq!(
                    client.run("(begin (let counter 1) counter)").await.unwrap(),
                    Value::num(1.0)
                );
                assert_eq!(client.query("counter").await.unwrap(), Value::num(1.0));
                let refused = client
                    .query("(begin (let counter 99) counter)")
                    .await
                    .expect_err("a read-only evaluation must refuse a binding");
                assert!(!refused.is_empty(), "the fault must say something");
                assert_eq!(
                    client.query("counter").await.unwrap(),
                    Value::num(1.0),
                    "the refused binding must not have landed"
                );
                kernel.shutdown().await.unwrap();
            })
            .await;
    }

    // r[verify tui.transport]
    #[tokio::test(flavor = "current_thread")]
    async fn a_subscription_samples_until_it_is_dropped() {
        LocalSet::new()
            .run_until(async {
                let (kernel, client) = connected().await;
                client.run("(begin (let counter 1) 'ok)").await.unwrap();
                let mut watch = client.watch("counter").await.unwrap();
                assert_eq!(
                    timeout(Duration::from_secs(15), watch.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap(),
                    Value::num(1.0)
                );
                client.run("(begin (let counter 2) 'ok)").await.unwrap();
                assert_eq!(
                    timeout(Duration::from_secs(15), watch.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap(),
                    Value::num(2.0),
                    "a change must produce a new sample"
                );

                // A faulting form reports once and ends, rather than retrying forever.
                let mut missing = client.watch("absent").await.unwrap();
                assert!(
                    timeout(Duration::from_secs(15), missing.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .is_err()
                );
                assert!(missing.next().await.is_none(), "a fault ends the stream");

                // Cancellation is the receive stream closing; the kernel stops rather than leaking a watcher.
                watch.cancel();
                client.run("(begin (let counter 3) 'ok)").await.unwrap();
                assert_eq!(
                    client.query("counter").await.unwrap(),
                    Value::num(3.0),
                    "the connection stays usable after a subscription is cancelled"
                );
                kernel.shutdown().await.unwrap();
            })
            .await;
    }

    // r[verify tui.composer]
    // r[verify tui.inline-completion]
    #[tokio::test(flavor = "current_thread")]
    async fn a_send_answers_an_event_id_and_a_fault_is_reported_to_the_composer() {
        LocalSet::new()
            .run_until(async {
                let (kernel, client) = connected().await;
                client.run(r#"(begin (let minds {"aaaaaaaa" {transcript ()}} tui/send (fn (mind text) false)) true)"#)
                    .await.unwrap();
                let id = client.send("aaaaaaaa", r#"a "quoted" (form)"#).await.unwrap();
                let ids = client.query(&event_ids("aaaaaaaa")).await.unwrap();
                assert_eq!(ids, Value::list([Value::String(id)]));
                assert_eq!(client.query(r#"(get (get (last (get (get minds "aaaaaaaa") 'transcript)) 3) 'text)"#)
                    .await.unwrap(), Value::String(r#"a "quoted" (form)"#.into()));
                assert!(client.send("missing", "hello").await.is_err());
                // r[verify tui.inline-completion] the helper is consulted read-only, so completing cannot bind.
                client
                    .run(
                        "(begin (let tui/inline-sexp-helper-completions \
                         (fn (form index) (list (list 'first \"a description\") (list 'second)))) 'ok)",
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    print(&client.completions("(+ 1 2)", 0).await.unwrap()),
                    "((first \"a description\") (second))"
                );
                client
                    .run("(begin (let tui/inline-sexp-helper-completions (fn (form index) (let leaked 1))) 'ok)")
                    .await
                    .unwrap();
                assert!(
                    client.completions("(+ 1 2)", 0).await.is_err(),
                    "a helper that binds must be refused, not obeyed"
                );
                kernel.shutdown().await.unwrap();
            })
            .await;
    }

    // r[verify tui.tool-renderer]
    // r[verify tui.event-cache]
    #[tokio::test(flavor = "current_thread")]
    async fn hidden_samples_settle_without_a_row_or_spacer() {
        LocalSet::new().run_until(async {
            let (kernel, client) = connected().await;
            client.run("(begin (let tui/render-event (fn (mind id) (get {a false b null c ()} (read id)))) true)").await.unwrap();
            let ids = ["a".into(), "b".into(), "c".into()];
            let mut events = Events::new();
            events.visible(&client, "aaaaaaaa", &ids).await.unwrap();
            for _ in &ids {
                let (_, result) = timeout(Duration::from_secs(15), events.changed()).await.unwrap().unwrap();
                let p = result.unwrap();
                let row = crate::ui::messages::Row::with_format(ratatui::style::Color::Reset, &p.text, p.format);
                assert!(p.settled);
                assert_eq!(row.spaced_height(80), 0);
            }
            events.visible(&client, "aaaaaaaa", &ids).await.unwrap();
            assert_eq!(events.watching(), 0);
            kernel.shutdown().await.unwrap();
        }).await;
    }

    // r[verify tui.event-cache]
    // r[verify tui.tool-renderer]
    #[tokio::test(flavor = "current_thread")]
    async fn a_settled_rendering_is_reused_and_live_samples_update_the_same_row() {
        LocalSet::new()
            .run_until(async {
                let (kernel, client) = connected().await;
                renderer(&client).await;
                let mut events = Events::new();
                let ids = ["e1".to_owned(), "e2".to_owned()];

                rendering(&client, "aaaaaaaa", "e1", "live", "think").await;
                rendering(&client, "aaaaaaaa", "e2", "final", "done").await;
                events.visible(&client, "aaaaaaaa", &ids).await.unwrap();
                assert_eq!(events.watching(), 2);

                let mut settled = 0;
                while settled < 1 || events.get("aaaaaaaa", "e1").is_none() {
                    let (key, result) = timeout(Duration::from_secs(15), events.changed())
                        .await
                        .unwrap()
                        .expect("something is being watched");
                    let rendering = result.unwrap_or_else(|reason| panic!("{key:?}: {reason}"));
                    settled += usize::from(rendering.settled);
                }
                assert_eq!(
                    events.get("aaaaaaaa", "e1").unwrap(),
                    &Presentation {
                        settled: false,
                        format: TextFormat::Plain,
                        color: "blue".into(),
                        text: "think".into()
                    }
                );
                assert_eq!(
                    events.get("aaaaaaaa", "e2").unwrap().text,
                    "done",
                    "a final rendering is what the row keeps"
                );
                assert_eq!(
                    events.watching(),
                    1,
                    "a settled entry stops being watched; the live one does not"
                );

                // r[verify tui.event-cache] a live sample replaces the pending rendering for the same key.
                rendering(&client, "aaaaaaaa", "e1", "live", "thinking").await;
                loop {
                    let (_, result) = timeout(Duration::from_secs(15), events.changed())
                        .await
                        .unwrap()
                        .unwrap();
                    if result.unwrap().text == "thinking" {
                        break;
                    }
                }
                assert_eq!(events.get("aaaaaaaa", "e1").unwrap().text, "thinking");

                // Settling it ends its subscription too.
                rendering(&client, "aaaaaaaa", "e1", "final", "thought").await;
                while events.watching() > 0 {
                    timeout(Duration::from_secs(15), events.changed())
                        .await
                        .unwrap()
                        .unwrap()
                        .1
                        .unwrap();
                }
                assert_eq!(events.get("aaaaaaaa", "e1").unwrap().text, "thought");

                // r[verify tui.event-cache] switching chats cancels the obsolete subscriptions and switching
                // back reads the settled renderings rather than watching again.
                events.visible(&client, "bbbbbbbb", &[]).await.unwrap();
                assert_eq!(events.watching(), 0);
                events.visible(&client, "aaaaaaaa", &ids).await.unwrap();
                assert_eq!(
                    events.watching(),
                    0,
                    "a settled rendering must never be re-watched"
                );
                assert_eq!(events.get("aaaaaaaa", "e1").unwrap().text, "thought");
                assert_eq!(events.get("aaaaaaaa", "e2").unwrap().text, "done");
                assert!(events.changed().await.is_none(), "nothing is being watched");

                // A rendering that is not a presentation is a fault, not a row.
                assert!(
                    Presentation::parse(&Value::num(1.0)).is_err()
                        && Presentation::parse(
                            &read("{marker done color blue text \"x\"}").unwrap()
                        )
                        .is_err()
                );

                for rejected in [
                    "1",
                    "{marker final color blue text \"x\"}",
                    "(final blue)",
                    "(final blue \"x\" extra)",
                    "(final blue x)",
                    "(done blue \"x\")",
                ] {
                    assert!(
                        Presentation::parse(&read(rejected).unwrap()).is_err(),
                        "accepted {rejected}"
                    );
                }
                assert_eq!(
                    Presentation::parse(&read("(live yellow \"running\")").unwrap()).unwrap(),
                    Presentation {
                        settled: false,
                        format: TextFormat::Plain,
                        color: "yellow".into(),
                        text: "running".into()
                    }
                );
                kernel.shutdown().await.unwrap();
            })
            .await;
    }

    // r[verify tui.sidebar]
    // r[verify tui.messages]
    #[test]
    fn the_forms_name_only_the_hooks_and_quote_their_arguments() {
        assert_eq!(sidebar(), "(tui/ordered-sidebar)");
        assert_eq!(
            event_ids("aaaaaaaa"),
            r#"(map first (get (get minds "aaaaaaaa" {}) 'transcript '()))"#
        );
        assert_eq!(
            render_event("aaaaaaaa", "e1"),
            "(tui/render-event \"aaaaaaaa\" \"e1\")"
        );
        assert_eq!(
            render_event("\") (evil)", "id"),
            "(tui/render-event \"\\\") (evil)\" \"id\")",
            "an ID is data, so it cannot extend the form it appears in"
        );
    }
}
