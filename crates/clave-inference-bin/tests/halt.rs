//! Halting a live mind through the terminal's Lisp hook, against a real kernel and driver.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Frame, Op},
};
use clave_tui_lib::actions;
use iroh::{Endpoint, endpoint::presets};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    task::LocalSet,
    time::timeout,
};

/// A running kernel, an admin connection, a running inferer and one attached mind.
// r[verify minds.halt]
struct Deployment {
    kernel: Kernel,
    _client: Endpoint,
    connection: iroh::endpoint::Connection,
    driver: tokio::process::Child,
    mind: String,
    _state: tempfile::TempDir,
    _keys: tempfile::TempDir,
}

// r[verify minds.halt]
impl Deployment {
    /// Seed the deployment, start the inferer and wait for the mind's startup turn to settle.
    ///
    /// The startup prompt answers in one word, so the mind is idle before the test's own statement arrives
    /// and nothing from the startup turn can be mistaken for the halted one.
    // r[verify minds.halt]
    async fn start(mind: &str) -> Self {
        let state = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path())
            .await
            .unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let connection = wire::connect(&client, addr).await.unwrap();
        let init = format!(
            r#"(do (let clave/admin-keys '("{}") minds/default-model '(test stream none)
                minds/AGENTS.md (fn (id) "ready")) true)"#,
            client.id()
        );
        wire::once(&connection, Op::Eval, init.as_bytes())
            .await
            .unwrap();
        let mut driver = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
            .arg("--peer")
            .arg(peer)
            .arg("--state")
            .arg(keys.path())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut output = BufReader::new(driver.stdout.take().unwrap()).lines();
        assert_eq!(output.next_line().await.unwrap().as_deref(), Some("ready"));
        clave_tui_lib::lisp::install(&connection).await.unwrap();
        let create = format!(r#"(do (let minds (set minds "{mind}" {{}})) true)"#);
        wire::once(&connection, Op::Eval, create.as_bytes())
            .await
            .unwrap();
        assert!(output.next_line().await.unwrap().unwrap().starts_with(mind));
        let deployment = Self {
            kernel,
            _client: client,
            connection,
            driver,
            mind: mind.to_owned(),
            _state: state,
            _keys: keys,
        };
        deployment
            .await_transcript("role assistant text \"ready\"")
            .await;
        deployment
    }

    // r[verify minds.halt]
    fn transcript_form(&self) -> String {
        format!(r#"(get (get minds "{}") 'transcript)"#, self.mind)
    }

    // r[verify minds.halt]
    async fn eval(&self, form: &str) -> String {
        let bytes = wire::once(&self.connection, Op::Eval, form.as_bytes())
            .await
            .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    /// Wait until nothing in the registry is still streaming.
    ///
    /// Reading a whole transcript forces every value in it, including a live entry's own invocation, which
    /// blocks until the driver answers it. Every read below goes through here so a test can never deadlock
    /// against the response it is waiting for.
    // r[verify minds.halt]
    async fn await_quiet(&self) {
        let mut live = wire::request(&self.connection, Op::Watch, b"(clave/is-volatile minds)")
            .await
            .unwrap();
        loop {
            match wire::frame(&mut live).await.unwrap() {
                Frame::Sample(sample) if sample == b"false" => return,
                Frame::Sample(_) => (),
                Frame::Done(_) => panic!("liveness subscription closed"),
            }
        }
    }

    /// The settled transcript, read once nothing is live.
    // r[verify minds.halt]
    async fn transcript(&self) -> String {
        self.await_quiet().await;
        let bytes = wire::once(
            &self.connection,
            Op::Query,
            self.transcript_form().as_bytes(),
        )
        .await
        .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    /// Wait until the settled transcript contains `needle`.
    // r[verify minds.halt]
    async fn await_transcript(&self, needle: &str) {
        timeout(Duration::from_secs(25), async {
            loop {
                if self.transcript().await.contains(needle) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{needle} never reached the transcript"));
    }

    // r[verify minds.halt]
    async fn shutdown(mut self) {
        self.driver.kill().await.unwrap();
        self.kernel.shutdown().await.unwrap();
    }
}

/// Wait until the mind's answer has started arriving, so the halt lands on a request in flight.
// r[verify minds.halt]
async fn await_live(deployment: &Deployment) {
    let mut live = wire::request(
        &deployment.connection,
        Op::Watch,
        b"(clave/is-volatile minds)",
    )
    .await
    .unwrap();
    timeout(Duration::from_secs(20), async {
        loop {
            match wire::frame(&mut live).await.unwrap() {
                Frame::Sample(sample) if sample == b"true" => return,
                Frame::Sample(_) => (),
                Frame::Done(_) => panic!("liveness subscription closed"),
            }
        }
    })
    .await
    .expect("the answer never became live");
}

// r[verify minds.halt]
#[tokio::test(flavor = "current_thread")]
async fn halting_cancels_the_live_request_and_the_next_statement_resumes_inference() {
    LocalSet::new()
        .run_until(timeout(Duration::from_secs(45), async {
            let deployment = Deployment::start("halt0001").await;
            let words = "alpha beta gamma delta epsilon zeta eta theta";
            deployment.eval(&actions::send("halt0001", words)).await;
            await_live(&deployment).await;
            deployment
                .eval(
                    r#"(do (let minds (set minds "halt0001" (set (get minds "halt0001") 'transcript
                (append (tui/transcript "halt0001") '("stop0001" 1 terminate {}))))) true)"#,
                )
                .await;
            deployment.await_transcript("reason halted").await;
            let history = deployment.transcript().await;
            assert!(
                history.contains("status halted"),
                "the cancelled entry is not marked halted: {history}"
            );
            assert!(
                !history.contains(&format!(r#"role assistant text "{words}""#)),
                "a halted request still answered: {history}"
            );
            // r[minds.halt]: nothing reschedules the halted turn, so the prompt stays unanswered.
            tokio::time::sleep(Duration::from_secs(2)).await;
            let settled = deployment.transcript().await;
            assert!(
                !settled.contains(&format!(r#"role assistant text "{words}""#)),
                "the halted turn was scheduled again: {settled}"
            );
            assert_eq!(settled.matches("status halted").count(), 1, "{settled}");
            deployment.eval(&actions::send("halt0001", "resumed")).await;
            deployment
                .await_transcript(r#"role assistant text "resumed""#)
                .await;
            deployment.shutdown().await;
        }))
        .await
        .expect("halt scenario exceeded its deadline");
}

// r[verify minds.halt]
#[tokio::test(flavor = "current_thread")]
async fn termination_still_cancels_when_new_input_already_follows_it() {
    LocalSet::new()
        .run_until(timeout(Duration::from_secs(45), async {
            let deployment = Deployment::start("halt0004").await;
            deployment
                .eval(&actions::send(
                    "halt0004",
                    "one two three four five six seven eight",
                ))
                .await;
            await_live(&deployment).await;
            deployment
                .eval(&format!(
                    "(do {} {})",
                    actions::halt("halt0004"),
                    actions::send("halt0004", "new turn")
                ))
                .await;
            deployment
                .await_transcript(r#"role assistant text "new turn""#)
                .await;
            let history = deployment.transcript().await;
            assert!(history.contains("reason halted"), "{history}");
            assert!(
                !history
                    .contains(r#"role assistant text "one two three four five six seven eight""#),
                "{history}"
            );
            deployment.shutdown().await;
        }))
        .await
        .expect("terminate and resume exceeded the deadline");
}

// r[verify minds.halt]
#[tokio::test(flavor = "current_thread")]
async fn repeated_halts_leave_the_mind_ready_for_the_next_statement() {
    LocalSet::new()
        .run_until(timeout(Duration::from_secs(45), async {
            let deployment = Deployment::start("halt0002").await;
            let words = "one two three four five six seven eight";
            deployment.eval(&actions::send("halt0002", words)).await;
            // No wait: the halts race the dispatch deliberately, and the outcome must not depend on who wins.
            for _ in 0..3 {
                deployment.eval(&actions::halt("halt0002")).await;
            }
            tokio::time::sleep(Duration::from_secs(3)).await;
            let history = deployment.transcript().await;
            assert!(
                !history.contains(&format!(r#"role assistant text "{words}""#)),
                "a halted turn answered anyway: {history}"
            );
            assert_eq!(history.matches(" terminate {})").count(), 3, "{history}");
            deployment
                .eval(&actions::send("halt0002", "after the halts"))
                .await;
            deployment
                .await_transcript(r#"role assistant text "after the halts""#)
                .await;
            deployment.shutdown().await;
        }))
        .await
        .expect("halt scenario exceeded its deadline");
}

// r[verify minds.halt]
// r[verify minds.tool]
#[tokio::test(flavor = "current_thread")]
async fn a_halt_abandons_a_tool_call_that_has_not_started() {
    LocalSet::new()
        .run_until(timeout(Duration::from_secs(45), async {
            let deployment = Deployment::start("halt0003").await;
            // A handed-off call and the halt land in one write, so the driver only ever sees them together.
            let batch = format!(
                r#"(do (let minds (set minds "halt0003" (set (get minds "halt0003") 'transcript
                    (append (append (append (append {}
                        '("hsay0001" 1 statement {{role user text "run it"}}))
                        '("hcall001" 2 tool_call {{tool "clave" status queued
                            source "(do (let halt/ran true) 42)" request_id "hreq0001"}}))
                        '("hfin0001" 3 finish {{request_id "hreq0001" reason tool_use}}))
                        '("hhalt001" 4 terminate {{}}))))) true)"#,
                deployment.transcript_form()
            );
            deployment.eval(&batch).await;
            deployment.await_transcript("tool_result").await;
            let history = deployment.transcript().await;
            assert!(
                history.contains("status error"),
                "the abandoned call was not recorded as a fault: {history}"
            );
            // r[minds.halt]: the call never ran, so the binding it would have made is still absent.
            let probe = wire::once(&deployment.connection, Op::Query, b"halt/ran").await;
            assert!(
                probe.as_ref().err().is_some_and(|e| e.contains("unbound")),
                "the halted call ran anyway: {probe:?}"
            );
            tokio::time::sleep(Duration::from_secs(2)).await;
            let settled = deployment.transcript().await;
            assert!(
                !settled.contains(r#"role assistant text "run it""#),
                "the halted turn continued into a request: {settled}"
            );
            deployment.shutdown().await;
        }))
        .await
        .expect("halt scenario exceeded its deadline");
}

// r[verify minds.halt]
#[tokio::test(flavor = "current_thread")]
async fn halt_only_appends_a_terminate_event_even_without_an_attached_driver() {
    LocalSet::new()
        .run_until(timeout(Duration::from_secs(30), async {
            let state = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let connection = wire::connect(&client, kernel.addr()).await.unwrap();
            clave_tui_lib::lisp::install(&connection).await.unwrap();
            // The terminal can record the event before a driver attaches.
            let legacy = r#"(do (let minds (set minds "legacy01"
                {transcript (("aaaaaaaa" 1 statement {role user text "hello"}))})) true)"#;
            wire::once(&connection, Op::Eval, legacy.as_bytes())
                .await
                .unwrap();
            let id = wire::once(&connection, Op::Eval, actions::halt("legacy01").as_bytes()).await.unwrap();
            let value = wire::once(&connection, Op::Query, br#"(list (keys (get minds "legacy01"))
                (map (fn (entry) (get entry 0)) (tui/transcript "legacy01")) (get (get (tui/transcript "legacy01") -1) 2))"#).await.unwrap();
            assert_eq!(String::from_utf8(value).unwrap(), format!(r#"((transcript) ("aaaaaaaa" {}) terminate)"#, String::from_utf8(id).unwrap()));
            kernel.shutdown().await.unwrap();
        }))
        .await
        .expect("the compatibility check exceeded its deadline");
}
