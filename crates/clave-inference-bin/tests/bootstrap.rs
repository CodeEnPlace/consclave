//! Registry discovery and startup through the inferer executable.
use clave_kernel_lib::{
    Kernel, bind_endpoint_with_relay, key,
    wire::{self, Op},
};
use clave_lang::{Value, read};
use iroh::{Endpoint, endpoint::Connection, endpoint::presets};
use std::{path::Path, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
    task::LocalSet,
    time::timeout,
};

// r[verify minds.discovery]
fn registry_id() -> String {
    iroh::SecretKey::generate().public().to_string()[..8].to_owned()
}

/// Read one value back from the kernel as the test's own client.
// r[verify minds.discovery]
async fn query(conn: &Connection, form: &str) -> String {
    String::from_utf8(
        wire::once(conn, Op::Query, form.as_bytes())
            .await
            .unwrap_or_else(|e| panic!("query {form}: {e}")),
    )
    .unwrap()
}

/// Evaluate one mutating form as the given client.
// r[verify minds.history-authority]
async fn eval(conn: &Connection, form: &str) -> Result<String, String> {
    wire::once(conn, Op::Eval, form.as_bytes())
        .await
        .map(|bytes| String::from_utf8(bytes).unwrap())
}

/// Put an empty record under a registry ID, creating the map when the deployment has none yet.
// r[verify minds.discovery]
async fn add_record(conn: &Connection, id: &str) {
    if eval(conn, "(do minds 'ok)").await.is_err() {
        eval(conn, "(do (let minds (quote {})) 'ok)").await.unwrap();
    }
    eval(
        conn,
        &format!("(do (let minds (set minds \"{id}\" (quote {{}}))) 'ok)"),
    )
    .await
    .unwrap();
}

// r[verify minds.discovery]
/// The binary under test, with its stdout kept so later attachments can be read as they happen.
struct Inferer {
    process: Child,
    lines: Lines<BufReader<ChildStdout>>,
}

// r[verify minds.discovery]
impl Inferer {
    /// Spawn the binary against one kernel and state directory. No identity arguments exist any more.
    // r[verify minds.discovery]
    fn spawn(peer: &str, state: &Path) -> Self {
        let mut process = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
            .env("CLAVE_PEER", peer)
            .env("CLAVE_RELAY_URL", "file:///invalid-environment-relay")
            .args(["--relay-url", "http://127.0.0.1:9"])
            .arg("--state")
            .arg(state)
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let lines = BufReader::new(process.stdout.take().unwrap()).lines();
        Self { process, lines }
    }

    /// The next line of output, or a panic naming what was being waited for.
    // r[verify minds.discovery]
    async fn line(&mut self, expecting: &str) -> String {
        timeout(Duration::from_secs(20), self.lines.next_line())
            .await
            .unwrap_or_else(|_| panic!("timed out waiting for {expecting}"))
            .unwrap()
            .unwrap_or_else(|| panic!("process exited before {expecting}"))
    }

    /// Spawn and consume the readiness line, which the binary prints once it is subscribed and initialized.
    // r[verify minds.discovery]
    async fn started(peer: &str, state: &Path) -> Self {
        let mut inferer = Self::spawn(peer, state);
        assert_eq!(inferer.line("readiness").await, "ready");
        inferer
    }

    /// The attachment line for one mind: its registry ID and the invocation binding it registered.
    // r[verify minds.provider]
    async fn attachment(&mut self) -> String {
        self.line("an attachment").await
    }

    /// Fail if anything is attached within a grace period. Used where the registry must start nothing.
    // r[verify minds.discovery]
    async fn attaches_nothing(&mut self) {
        if let Ok(line) = timeout(Duration::from_secs(2), self.lines.next_line()).await {
            panic!("expected no attachment, got {line:?}");
        }
    }
}

/// The transcript's single startup entry, as (id, data), with everything the scheduler may have appended ignored.
// r[verify minds.startup]
async fn startup_entry(conn: &Connection, mind: &str) -> (String, clave_lang::Object) {
    let transcript = query(conn, &format!("(get (get minds \"{mind}\") 'transcript)")).await;
    let Value::List(entries) = read(&transcript).unwrap() else {
        panic!("transcript is not a list: {transcript}");
    };
    let mut found = Vec::new();
    for value in &entries {
        let Value::List(entry) = value else {
            panic!("entry is not a list: {transcript}");
        };
        assert_eq!(entry.len(), 4, "malformed entry in {transcript}");
        let Some(Value::String(entry_id)) = entry.get(0) else {
            panic!("entry id is not a string: {transcript}");
        };
        assert_eq!(entry_id.len(), 8, "{transcript}");
        assert!(
            entry_id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()),
            "{transcript}"
        );
        // The driver reads this slot as epoch milliseconds; a formatted string there makes a mind never run.
        let Some(Value::Number(at)) = entry.get(1) else {
            panic!("entry time is not a number: {transcript}");
        };
        assert!(at.into_inner() > 1.7e12, "{at} is not epoch milliseconds");
        if entry.get(2) == Some(&Value::sym("startup")) {
            let Some(Value::Map(data)) = entry.get(3) else {
                panic!("entry data is not a map: {transcript}");
            };
            found.push((entry_id.clone(), data.clone()));
        }
    }
    assert_eq!(found.len(), 1, "expected one startup entry in {transcript}");
    found.pop().unwrap()
}

/// One string field of an entry's data map.
// r[verify minds.startup]
fn field(data: &clave_lang::Object, name: &str) -> String {
    match data.entries.get(&Value::sym(name)) {
        Some(Value::String(text)) => text.clone(),
        other => panic!("{name} is not a string: {other:?}"),
    }
}

/// The hex endpoint key a record advertises, checked for shape and for not being the registry ID.
// r[verify minds.provider]
async fn endpoint_of(conn: &Connection, id: &str) -> String {
    let stored = query(conn, &format!("(get (get minds \"{id}\") 'endpoint)")).await;
    let Value::String(endpoint) = read(&stored).unwrap() else {
        panic!("endpoint is not a string: {stored}");
    };
    assert_eq!(endpoint.len(), 64, "{endpoint} is not a hex public key");
    assert!(
        endpoint.bytes().all(|b| b.is_ascii_hexdigit()),
        "{endpoint} is not hex"
    );
    assert_ne!(endpoint, id, "the endpoint key must not be the registry ID");
    endpoint
}

// r[verify minds.discovery]
/// A running kernel plus the test's own client connection to it.
struct Fixture {
    kernel: Kernel,
    client: Endpoint,
    conn: Connection,
    peer: String,
    store: tempfile::TempDir,
    state: tempfile::TempDir,
}

// r[verify minds.discovery]
impl Fixture {
    // r[verify minds.discovery]
    async fn start() -> Self {
        let store = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), store.path())
            .await
            .unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, addr).await.unwrap();
        Self {
            kernel,
            client,
            conn,
            peer,
            store,
            state,
        }
    }

    // r[verify minds.discovery]
    fn state(&self) -> &Path {
        self.state.path()
    }

    // r[verify minds.discovery]
    async fn shutdown(self) {
        self.kernel.shutdown().await.unwrap();
        drop(self.store);
        drop(self.state);
    }
}

// r[verify minds.discovery]
// r[verify minds.provider]
// r[verify minds.startup]
#[tokio::test(flavor = "current_thread")]
async fn an_empty_registry_starts_nothing_and_a_new_record_starts_one_mind() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::start().await;
            let mut inferer = Inferer::started(&fixture.peer, fixture.state()).await;

            // r[verify minds.discovery] an empty map starts no minds, and readiness does not wait for one.
            inferer.attaches_nothing().await;
            assert_eq!(query(&fixture.conn, "minds").await, "{}");

            // r[verify minds.discovery] an empty record under a fresh ID starts exactly one mind.
            let id = registry_id();
            add_record(&fixture.conn, &id).await;
            assert_eq!(
                inferer.attachment().await,
                format!("{id} minds/{id}/invocation")
            );
            inferer.attaches_nothing().await;

            // r[verify minds.provider] the mind's key is persisted under its registry ID and advertised in the
            // record, and the two identifiers are not the same thing.
            let endpoint = endpoint_of(&fixture.conn, &id).await;
            let stored = key(&fixture.state().join(format!("{id}.key")))
                .unwrap()
                .public()
                .to_string();
            assert_eq!(stored, endpoint);
            let parts = key(&fixture.state().join(format!("{id}.parts.key")))
                .unwrap()
                .public()
                .to_string();
            assert_ne!(parts, endpoint);
            assert_eq!(
                query(&fixture.conn, &format!("(uneval minds/{id}/invocation)")).await,
                format!(r#"(clave/external-mutation "{parts}")"#)
            );

            // r[verify minds.history-authority] the record is locked to the key that owns the transcript.
            assert_eq!(
                query(&fixture.conn, &format!("(clave/locked-by minds \"{id}\")")).await,
                format!("\"{endpoint}\"")
            );

            // r[verify minds.startup] prompts were captured once, using the registry ID.
            let (_, data) = startup_entry(&fixture.conn, &id).await;
            assert!(!field(&data, "system").is_empty());
            assert!(!field(&data, "context").is_empty());

            // r[verify minds.model-change] the mind inherited the seeded default as its ceiling.
            assert_eq!(
                query(&fixture.conn, "minds/default-model").await,
                "(test echo none)"
            );
            assert_eq!(
                query(&fixture.conn, &format!("(get minds/ceilings \"{id}\")")).await,
                "(test echo none)"
            );

            let mut rival = Command::new(env!("CARGO_BIN_EXE_clave-inference"))
                .arg("--peer")
                .arg(&fixture.peer)
                .arg("--state")
                .arg(fixture.state())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut errors = BufReader::new(rival.stderr.take().unwrap()).lines();
            timeout(Duration::from_secs(15), async {
                while let Some(line) = errors.next_line().await.unwrap() {
                    if line.contains(&id) && line.contains("lock identity file") {
                        return;
                    }
                }
                panic!("competing inferer exited before checking the identity file");
            })
            .await
            .unwrap();
            rival.kill().await.unwrap();
            inferer.process.kill().await.unwrap();
            fixture.shutdown().await;
        })
        .await;
}

// r[verify minds.discovery]
// r[verify minds.startup]
// r[verify minds.model-change]
#[tokio::test(flavor = "current_thread")]
async fn a_registered_mind_resumes_on_restart_without_a_second_prompt() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::start().await;
            let id = registry_id();
            add_record(&fixture.conn, &id).await;

            // r[verify minds.discovery] a record that predates the process is started at boot.
            let mut inferer = Inferer::started(&fixture.peer, fixture.state()).await;
            assert_eq!(
                inferer.attachment().await,
                format!("{id} minds/{id}/invocation")
            );
            let endpoint = endpoint_of(&fixture.conn, &id).await;
            let (entry_id, data) = startup_entry(&fixture.conn, &id).await;
            inferer.process.kill().await.unwrap();

            // r[verify minds.discovery] a restart resumes the registered mind with its original key, and
            // r[verify minds.startup] captures no second prompt: same entry, same ID, same text.
            let mut again = Inferer::started(&fixture.peer, fixture.state()).await;
            assert_eq!(
                again.attachment().await,
                format!("{id} minds/{id}/invocation")
            );
            again.attaches_nothing().await;
            assert_eq!(endpoint_of(&fixture.conn, &id).await, endpoint);
            let (resumed_id, resumed) = startup_entry(&fixture.conn, &id).await;
            assert_eq!(resumed_id, entry_id);
            assert_eq!(field(&resumed, "system"), field(&data, "system"));
            assert_eq!(field(&resumed, "context"), field(&data, "context"));

            // r[verify minds.model-change] the default and the ceiling survive the restart.
            assert_eq!(
                query(&fixture.conn, "minds/default-model").await,
                "(test echo none)"
            );
            assert_eq!(
                query(&fixture.conn, &format!("(get minds/ceilings \"{id}\")")).await,
                "(test echo none)"
            );

            again.process.kill().await.unwrap();
            fixture.shutdown().await;
        })
        .await;
}

// r[verify minds.history-authority]
// r[verify minds.provider]
#[tokio::test(flavor = "current_thread")]
async fn a_second_mind_reads_the_first_transcript_but_cannot_write_it() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::start().await;
            let first = registry_id();
            add_record(&fixture.conn, &first).await;
            let mut inferer = Inferer::started(&fixture.peer, fixture.state()).await;
            assert_eq!(
                inferer.attachment().await,
                format!("{first} minds/{first}/invocation")
            );

            // A second record in the same process: one inferer, two minds, two keys.
            let second = loop {
                let candidate = registry_id();
                if candidate != first {
                    break candidate;
                }
            };
            add_record(&fixture.conn, &second).await;
            assert_eq!(
                inferer.attachment().await,
                format!("{second} minds/{second}/invocation")
            );
            let first_key = endpoint_of(&fixture.conn, &first).await;
            let second_key = endpoint_of(&fixture.conn, &second).await;
            assert_ne!(first_key, second_key, "each mind has its own endpoint");

            // r[verify minds.history-authority] each record is locked to its own mind's key.
            for (id, endpoint) in [(&first, &first_key), (&second, &second_key)] {
                assert_eq!(
                    query(&fixture.conn, &format!("(clave/locked-by minds \"{id}\")")).await,
                    format!("\"{endpoint}\"")
                );
            }

            // r[verify minds.history-authority] the second mind, acting with its own key, can read the first
            // mind's transcript and is refused when it tries to change it.
            let as_second = bind_endpoint_with_relay(
                Some(&fixture.state().join(format!("{second}.key"))),
                Some("http://127.0.0.1:9"),
            )
            .await
            .unwrap();
            assert_eq!(as_second.id().to_string(), second_key);
            let mind_conn = wire::connect(&as_second, fixture.kernel.addr())
                .await
                .unwrap();
            let (entry_id, _) = startup_entry(&mind_conn, &first).await;
            assert_eq!(entry_id.len(), 8);
            let cross_write = format!("(do (let minds (set minds \"{first}\" (quote {{}}))) 'ok)");
            let refusal = eval(&mind_conn, &cross_write)
                .await
                .expect_err("one mind must not overwrite another's record");
            assert!(refusal.contains("key locked by"), "{refusal}");
            // The first mind's own transcript is untouched by the attempt.
            assert_eq!(startup_entry(&fixture.conn, &first).await.0, entry_id);
            as_second.close().await;

            inferer.process.kill().await.unwrap();
            fixture.shutdown().await;
        })
        .await;
}

// r[verify minds.model-change]
#[tokio::test(flavor = "current_thread")]
async fn a_mind_cannot_change_its_ceiling_and_an_admin_can() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::start().await;
            let id = registry_id();
            add_record(&fixture.conn, &id).await;
            let mut inferer = Inferer::started(&fixture.peer, fixture.state()).await;
            assert_eq!(
                inferer.attachment().await,
                format!("{id} minds/{id}/invocation")
            );
            let endpoint = endpoint_of(&fixture.conn, &id).await;
            let raise = format!(
                "(do (let minds/ceilings (set minds/ceilings \"{id}\" (quote (test echo low)))) 'ok)"
            );

            // The ceiling entry was written and locked by a throwaway key, so the mind itself is refused.
            let as_mind = bind_endpoint_with_relay(
                Some(&fixture.state().join(format!("{id}.key"))),
                Some("http://127.0.0.1:9"),
            )
            .await
            .unwrap();
            assert_eq!(as_mind.id().to_string(), endpoint);
            let mind_conn = wire::connect(&as_mind, fixture.kernel.addr()).await.unwrap();
            let refusal = eval(&mind_conn, &raise)
                .await
                .expect_err("a mind must not change its own ceiling");
            assert!(refusal.contains("key locked by"), "{refusal}");
            as_mind.close().await;

            // A kernel admin is allowed. r[locks.admin] lets any authenticated writer create the registry.
            let admin = Endpoint::bind(presets::N0).await.unwrap();
            let admin_conn = wire::connect(&admin, fixture.kernel.addr()).await.unwrap();
            eval(
                &admin_conn,
                &format!(
                    "(do (let clave/admin-keys (quote (\"{}\"))) (lock clave/admin-keys) 'ok)",
                    admin.id()
                ),
            )
            .await
            .unwrap();
            eval(&admin_conn, &raise).await.unwrap();
            assert_eq!(
                query(&admin_conn, &format!("(get minds/ceilings \"{id}\")")).await,
                "(test echo low)"
            );

            inferer.process.kill().await.unwrap();
            fixture.shutdown().await;
        })
        .await;
}

// r[verify minds.model-change]
// r[verify minds.startup]
#[tokio::test(flavor = "current_thread")]
async fn preconfigured_defaults_and_prompts_are_kept_and_protected() {
    LocalSet::new()
        .run_until(async {
            let fixture = Fixture::start().await;

            // A deployment configures its own default and its own prompt functions, all unlocked.
            for form in [
                "(do (let minds/default-model (quote (test echo low))) 'ok)",
                "(do (let minds/SYSTEM.md (fn (mind) (print (list (quote system) mind)))) 'ok)",
                "(do (let minds/AGENTS.md (fn (mind) (print (list (quote context) mind)))) 'ok)",
            ] {
                eval(&fixture.conn, form).await.unwrap();
            }
            assert_eq!(
                query(&fixture.conn, "(clave/locked-by minds/default-model)").await,
                "false"
            );

            let id = registry_id();
            add_record(&fixture.conn, &id).await;
            let mut inferer = Inferer::started(&fixture.peer, fixture.state()).await;
            assert_eq!(
                inferer.attachment().await,
                format!("{id} minds/{id}/invocation")
            );
            let endpoint = endpoint_of(&fixture.conn, &id).await;

            // The configured value stands, and the bootstrap has protected it rather than leaving it editable.
            assert_eq!(
                query(&fixture.conn, "minds/default-model").await,
                "(test echo low)"
            );
            let holder = query(&fixture.conn, "(clave/locked-by minds/default-model)").await;
            assert_ne!(
                holder, "false",
                "a preconfigured default must not stay unlocked"
            );
            assert_ne!(
                holder,
                format!("\"{endpoint}\""),
                "the mind must not own the default"
            );
            assert_ne!(
                holder,
                format!("\"{}\"", fixture.client.id()),
                "nor the configuring client"
            );
            assert_eq!(
                eval(
                    &fixture.conn,
                    "(do (let minds/default-model (quote (test echo none))) 'ok)"
                )
                .await
                .expect_err("the protected default must refuse an ordinary writer"),
                format!("key locked by {}", holder.trim_matches('"'))
            );

            // r[verify minds.model-change] the new mind inherits the configured default, not the catalog's.
            assert_eq!(
                query(&fixture.conn, &format!("(get minds/ceilings \"{id}\")")).await,
                "(test echo low)"
            );

            // r[verify minds.startup] the prompt functions were called with the registry ID, not the key, and
            // they stay unlocked so a deployment can keep editing them.
            let (_, data) = startup_entry(&fixture.conn, &id).await;
            assert_eq!(field(&data, "system"), format!("(system \"{id}\")"));
            assert_eq!(field(&data, "context"), format!("(context \"{id}\")"));
            for name in ["minds/SYSTEM.md", "minds/AGENTS.md"] {
                assert_eq!(
                    query(&fixture.conn, &format!("(clave/locked-by {name})")).await,
                    "false"
                );
            }

            inferer.process.kill().await.unwrap();
            fixture.shutdown().await;
        })
        .await;
}
