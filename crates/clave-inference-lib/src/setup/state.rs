//! Seeded mind state: the default model tuple, the editable prompt functions, the shared ceiling map and each
//! mind's own record inside the shared `minds` map.
//!
//! Two authorities write here. A mind writes its own record, because r[minds.history-authority] gives it the lock
//! on its transcript. The default tuple and the ceiling entries are written and locked by a throwaway endpoint
//! whose key is discarded immediately and never persisted, so afterwards neither the mind nor this process can
//! change a ceiling: only a kernel admin can.
use crate::mind::{mutate, query, record};
use clave_kernel_lib::{
    bind_endpoint_with_relay,
    wire::{self, Op},
};
use clave_lang::{Value, print};
use iroh::{PublicKey, endpoint::Connection};

/// Shared map of mind records, keyed by hex public key.
// r[impl minds.history-authority]
pub(super) const MINDS: &str = "minds";
/// Shared map of ceilings, keyed by hex public key.
// r[impl minds.model-change]
pub(super) const CEILINGS: &str = "minds/ceilings";
/// Deployment-wide default tuple. Its value comes from the catalog, which owns the serialised tuple form.
// r[impl minds.model-change]
const DEFAULT_MODEL: &str = "minds/default-model";

/// Seeded system prompt. Editable afterwards, so this text is a starting point and not a contract.
// r[impl minds.startup]
const SYSTEM_PROMPT: &str = "You are a Clave mind. You act with your own endpoint key's authority.";
/// Seeded initial user prompt.
// r[impl minds.startup]
const AGENTS_PROMPT: &str = "Read your transcript and continue the work it describes.";

/// Whether a read-only form resolves. Only a genuinely absent name or key answers `false`; every other failure,
/// a dropped connection included, propagates rather than being read as absence.
///
/// The probe discards the value it reached, because a prompt function or any other non-plain value cannot cross
/// the wire and its presence would otherwise be reported as a transport failure.
// r[impl minds.provider]
async fn present(connection: &Connection, form: &str) -> Result<bool, String> {
    let probe = format!("(begin {form} 'ok)");
    match wire::once(connection, Op::Query, probe.as_bytes()).await {
        Ok(_) => Ok(true),
        Err(reason) if reason.contains("unbound symbol") || reason.contains("missing key") => {
            Ok(false)
        }
        Err(reason) => Err(reason),
    }
}

/// A hex public key as a quoted string key.
// r[impl minds.provider]
fn hex(mind: &PublicKey) -> String {
    print(&Value::String(mind.to_string()))
}

// r[impl minds.model-change]
/// Seed the shared globals a deployment needs before any mind can run, under a throwaway authority.
///
/// The endpoint is bound without an identity path, so its key exists only for these writes. Locking each ceiling
/// entry to a key that is then discarded leaves kernel admins as the only parties able to change it.
async fn seed_shared(peer: &str, relay_url: Option<&str>, mind: &PublicKey) -> Result<(), String> {
    let address = wire::address(peer)?;
    let endpoint = bind_endpoint_with_relay(None, relay_url).await?;
    let connection = wire::connect(&endpoint, address).await?;
    let result = seed_shared_on(&connection, mind).await;
    endpoint.close().await;
    result
}

/// The hex owner protecting a path, or `None` when nothing on it is locked.
// r[impl minds.history-authority]
async fn owner(connection: &Connection, path: &str) -> Result<Option<String>, String> {
    match query(connection, &format!("(clave/locked-by {path})")).await? {
        Value::String(key) => Ok(Some(key)),
        Value::Symbol(answer) if answer == "false" => Ok(None),
        other => Err(format!("unexpected lock owner {}", print(&other))),
    }
}

/// Accept losing a race to another initializer. Between a probe and a write a concurrent first boot may have
/// seeded and locked the same name; its value stands and ours is not forced over it.
// r[impl minds.model-change]
fn concede(result: Result<Value, String>) -> Result<(), String> {
    match result {
        Ok(_) => Ok(()),
        Err(reason) if reason.contains("key locked by") => Ok(()),
        Err(reason) => Err(reason),
    }
}

// r[impl minds.model-change]
/// Lock a path that a deployment left unlocked, preserving whatever value it holds.
///
/// A preconfigured default or ceiling is kept as configured; only its protection is added, so an unlocked value
/// does not stay editable by every caller.
async fn protect(connection: &Connection, path: &str) -> Result<(), String> {
    if owner(connection, path).await?.is_none() {
        concede(mutate(connection, &format!("(lock {path})")).await)?;
    }
    Ok(())
}

// r[impl minds.model-change]
/// The throwaway authority's writes. Each binding and its lock share one evaluation, so a fault never leaves a
/// seeded value writable, and an already-present value is protected rather than replaced.
async fn seed_shared_on(connection: &Connection, mind: &PublicKey) -> Result<(), String> {
    if present(connection, DEFAULT_MODEL).await? {
        protect(connection, DEFAULT_MODEL).await?;
    } else {
        let tuple = print(&crate::catalog::default_config().to_value());
        concede(
            mutate(
                connection,
                &format!(
                    "(begin (let {DEFAULT_MODEL} (quote {tuple})) (lock {DEFAULT_MODEL}) 'ok)"
                ),
            )
            .await,
        )?;
        protect(connection, DEFAULT_MODEL).await?;
    }
    // The ceiling map itself stays unlocked: a later mind's entry is added by a later throwaway key, which a
    // locked map would reject. Each entry carries its own lock instead.
    if !present(connection, CEILINGS).await? {
        concede(
            mutate(
                connection,
                &format!("(begin (let {CEILINGS} (quote {{}})) 'ok)"),
            )
            .await,
        )?;
    }
    let key = hex(mind);
    let entry = format!("{CEILINGS} {key}");
    if present(connection, &format!("(get {CEILINGS} {key})")).await? {
        protect(connection, &entry).await?;
    } else {
        concede(
            mutate(
                connection,
                &format!(
                    "(begin (let {CEILINGS} (assoc {CEILINGS} {key} {DEFAULT_MODEL})) (lock {entry}) 'ok)"
                ),
            )
            .await,
        )?;
        protect(connection, &entry).await?;
    }
    Ok(())
}

// r[impl minds.startup]
/// Seed the prompt functions when absent. They stay unlocked so a deployment can edit them, and each takes the
/// mind ID and returns a string.
async fn seed_prompts(connection: &Connection) -> Result<(), String> {
    for (name, text) in [
        ("minds/SYSTEM.md", SYSTEM_PROMPT),
        ("minds/AGENTS.md", AGENTS_PROMPT),
    ] {
        if !present(connection, name).await? {
            mutate(
                connection,
                &format!(
                    "(begin (let {name} (fn (mind) {})) 'ok)",
                    print(&Value::String(text.into()))
                ),
            )
            .await?;
        }
    }
    Ok(())
}

// r[impl minds.provider]
// r[impl minds.history-authority]
// r[impl minds.model-change]
/// Bring one mind's state into being: shared globals, prompt functions, and the mind's own locked record holding
/// its captured startup entry and the model tuple it inherited.
///
/// An existing record is left exactly as it is. Its transcript is never read back, because forcing a transcript
/// that holds an interrupted pending value would fault.
pub(super) async fn ensure(
    connection: &Connection,
    peer: &str,
    relay_url: Option<&str>,
    mind: &PublicKey,
) -> Result<(), String> {
    seed_shared(peer, relay_url, mind).await?;
    seed_prompts(connection).await?;
    if !present(connection, MINDS).await? {
        mutate(
            connection,
            &format!("(begin (let {MINDS} (quote {{}})) 'ok)"),
        )
        .await?;
    }
    let key = hex(mind);
    if present(connection, &record(mind)).await? {
        // A retained record must still belong to this mind, or its transcript is not ours to append to.
        return match owner(connection, &format!("{MINDS} {key}")).await? {
            Some(holder) if holder == mind.to_string() => Ok(()),
            Some(holder) => Err(format!("mind record {key} is locked by {holder}")),
            None => Err(format!("mind record {key} is unlocked")),
        };
    }
    let entry = super::transcript::startup_entry(connection, mind).await?;
    // One evaluation creates the record, its transcript, its requested model and its lock.
    mutate(
        connection,
        &format!(
            "(begin (let {MINDS} (assoc {MINDS} {key} \
             (assoc (assoc (quote {{}}) (quote transcript) (quote ({entry}))) \
             (quote model) (get {CEILINGS} {key})))) (lock {MINDS} {key}) 'ok)"
        ),
    )
    .await
    .map(|_| ())
}
