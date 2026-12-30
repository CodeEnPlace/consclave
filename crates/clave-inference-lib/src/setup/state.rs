//! Seeded mind state: the registry, the default model tuple, the editable prompt hooks, the shared ceiling map
//! and each mind's own record inside the registry.
//!
//! Records are keyed by the mind's stable registry ID, not by its key, so a mind keeps its place in the registry
//! for life while its `endpoint` field carries the hex public key its calls act with.
//!
//! Two authorities write here. A mind writes its own record, because r[minds.history-authority] gives it the lock
//! on its transcript. The default tuple and the ceiling entries are written and locked by a throwaway endpoint
//! whose key is discarded immediately and never persisted, so afterwards neither the mind nor this process can
//! change a ceiling: only a kernel admin can. Nothing here claims admin rights.
use crate::mind::{mutate, query, record};
use clave_kernel_lib::{
    bind_endpoint_with_relay,
    wire::{self, Op},
};
use clave_lang::{Value, print};
use iroh::{PublicKey, endpoint::Connection};

/// The registry: mind records keyed by stable registry ID.
// r[impl minds.discovery]
pub(super) const MINDS: &str = "minds";
/// Shared map of ceilings, keyed by registry ID.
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

/// Whether a read-only form resolves. Only an unbound name answers `false`; every other failure,
/// a dropped connection included, propagates rather than being read as absence.
///
/// The probe discards the value it reached, because a prompt hook or any other non-plain value cannot cross the
/// wire and its presence would otherwise be reported as a transport failure.
// r[impl minds.provider]
pub(super) async fn present(connection: &Connection, form: &str) -> Result<bool, String> {
    let probe = format!("(do {form} 'ok)");
    match wire::once(connection, Op::Query, probe.as_bytes()).await {
        Ok(_) => Ok(true),
        Err(reason) if reason.contains("unbound symbol") => Ok(false),
        Err(reason) => Err(reason),
    }
}

/// A registry ID as a quoted string key.
// r[impl minds.discovery]
fn key(mind: &str) -> String {
    print(&Value::String(mind.to_owned()))
}

/// The lock path protecting one mind's record.
// r[impl minds.history-authority]
fn record_path(mind: &str) -> String {
    format!("{MINDS} {}", key(mind))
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
pub(super) fn concede(result: Result<Value, String>) -> Result<(), String> {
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
pub(super) async fn protect(connection: &Connection, path: &str) -> Result<(), String> {
    if owner(connection, path).await?.is_none() {
        concede(mutate(connection, &format!("(lock {path})")).await)?;
    }
    Ok(())
}

// r[impl minds.model-change]
/// Seed the deployment-wide default tuple and protect it, keeping any value already configured.
async fn seed_default(connection: &Connection) -> Result<(), String> {
    if !present(connection, DEFAULT_MODEL).await? {
        let tuple = print(&crate::catalog::default_config().to_value());
        concede(
            mutate(
                connection,
                &format!("(do (let {DEFAULT_MODEL} (quote {tuple})) (lock {DEFAULT_MODEL}) 'ok)"),
            )
            .await,
        )?;
    }
    protect(connection, DEFAULT_MODEL).await
}

// r[impl minds.discovery]
/// Seed the registry and the ceiling map as empty maps. Both stay unlocked: records and ceiling entries are
/// added one at a time by different authorities, and a locked map would reject every later writer.
async fn seed_maps(connection: &Connection) -> Result<(), String> {
    for name in [MINDS, CEILINGS] {
        if !present(connection, name).await? {
            concede(
                mutate(
                    connection,
                    &format!("(if (clave/is-pure {name}) 'ok (do (let {name} {{}}) 'ok))"),
                )
                .await,
            )?;
        }
    }
    Ok(())
}

// r[impl minds.startup]
/// Seed the prompt hooks when absent. They stay unlocked so a deployment can edit them, and each takes the mind
/// ID and returns a string.
async fn seed_prompts(connection: &Connection) -> Result<(), String> {
    for (name, text) in [
        ("minds/SYSTEM.md", SYSTEM_PROMPT),
        ("minds/AGENTS.md", AGENTS_PROMPT),
    ] {
        if !present(connection, name).await? {
            concede(
                mutate(
                    connection,
                    &format!(
                        "(do (let {name} (fn (mind) {})) 'ok)",
                        print(&Value::String(text.into()))
                    ),
                )
                .await,
            )?;
        }
    }
    Ok(())
}

// r[impl minds.discovery]
// r[impl minds.model-change]
// r[impl minds.startup]
/// Everything a deployment needs before its first mind: an empty registry, the ceiling map, the unlocked prompt
/// hooks, and a default tuple owned by a key that no longer exists.
///
/// The maps and the hooks are seeded on the management connection, which owns nothing it seeds because both maps
/// stay unlocked and both hooks stay editable. The default is seeded through a throwaway endpoint so the
/// management client cannot change it afterwards either.
pub(super) async fn initialize(
    connection: &Connection,
    peer: &str,
    relay_url: Option<&str>,
) -> Result<(), String> {
    seed_maps(connection).await?;
    // r[impl minds.result-budget]
    if !present(connection, "minds/max-lisp-chars").await? {
        mutate(connection, &format!("(if (clave/is-plain minds/max-lisp-chars) true (do (let minds/max-lisp-chars {}) true))", crate::mind::DEFAULT_BUDGET)).await?;
    }
    throwaway(peer, relay_url, async |connection| {
        seed_default(connection).await?;
        super::mail::seed(connection).await
    })
    .await?;
    seed_prompts(connection).await
}

// r[impl minds.model-change]
/// Run one body on a connection whose key exists only for that body.
///
/// The endpoint is bound without an identity path, so nothing it locks can be changed by this process again: a
/// kernel admin becomes the only party who can.
async fn throwaway<F>(peer: &str, relay_url: Option<&str>, body: F) -> Result<(), String>
where
    F: AsyncFnOnce(&Connection) -> Result<(), String>,
{
    let address = wire::address(peer)?;
    let endpoint = bind_endpoint_with_relay(None, relay_url).await?;
    let connection = wire::connect(&endpoint, address).await?;
    let result = body(&connection).await;
    endpoint.close().await;
    result
}

// r[impl minds.model-change]
/// Give one mind a ceiling, under a throwaway authority, so the mind cannot raise it.
async fn seed_ceiling(peer: &str, relay_url: Option<&str>, mind: &str) -> Result<(), String> {
    throwaway(peer, relay_url, async |connection| {
        seed_ceiling_on(connection, mind).await
    })
    .await
}

// r[impl minds.model-change]
/// The throwaway authority's writes. A binding and its lock share one evaluation, so a fault never leaves a
/// seeded value writable, and an already-present ceiling is protected rather than replaced.
async fn seed_ceiling_on(connection: &Connection, mind: &str) -> Result<(), String> {
    let key = key(mind);
    let entry = format!("{CEILINGS} {key}");
    if query(
        connection,
        &format!("(find (fn (k) (= k {key})) (keys {CEILINGS}) false)"),
    )
    .await?
        == Value::sym("false")
    {
        concede(
            mutate(
                connection,
                &format!(
                    "(do (let {CEILINGS} (set {CEILINGS} {key} {DEFAULT_MODEL})) (lock {entry}) 'ok)"
                ),
            )
            .await,
        )?;
    }
    protect(connection, &entry).await
}

// r[impl minds.provider]
// r[impl minds.discovery]
/// What the registry already says about one ID, read before any key is bound.
pub(super) enum Registration {
    New,
    Owned { key: String, legacy: bool },
}

// r[impl minds.discovery]
// r[impl minds.history-authority]
pub(super) async fn registration(
    connection: &Connection,
    id: &str,
) -> Result<Registration, String> {
    let record = record(id);
    let keys = query(connection, &format!("(keys {record})")).await?;
    let Some(owner) = owner(connection, &record_path(id)).await? else {
        return if crate::mind::valid_id(id) && keys == Value::list([]) {
            Ok(Registration::New)
        } else {
            Err(format!(
                "mind {id} needs an empty record or an existing owner"
            ))
        };
    };
    let legacy = super::legacy(id)
        && id == owner
        && matches!(&keys, Value::List(names) if !names.contains(&Value::sym("endpoint")));
    if !legacy && query(connection, &endpoint_field(id)).await? != Value::String(owner.clone()) {
        return Err(format!("mind {id} endpoint differs from its owner"));
    }
    Ok(Registration::Owned { key: owner, legacy })
}

/// The record's stored endpoint key.
// r[impl minds.provider]
fn endpoint_field(mind: &str) -> String {
    format!("(get {} 'endpoint)", record(mind))
}

// r[impl minds.provider]
// r[impl minds.discovery]
// r[impl minds.history-authority]
/// Claim or confirm this mind's record, leaving it owned by this mind's key with that key stored in `endpoint`.
///
/// An empty registration gets its prompts captured and a lock, all
/// in one evaluation. A record that already names a key is confirmed rather than
/// rewritten, and a registry from before stable IDs, whose record is locked by its key but carries no `endpoint`,
/// has that one field added with its transcript untouched.
///
/// The transcript itself is never read back, because forcing one that holds an interrupted pending value faults.
pub(super) async fn ensure(
    connection: &Connection,
    peer: &str,
    relay_url: Option<&str>,
    mind: &str,
    key_of: &PublicKey,
    registration: &Registration,
) -> Result<(), String> {
    let expected = key_of.to_string();
    if let Registration::Owned { key: owner, legacy } = registration {
        if owner != &expected {
            return Err(format!("mind {mind} requires its original key"));
        }
        if *legacy {
            mutate(
                connection,
                &format!(
                    "(do (let {MINDS} (set {MINDS} {} (set {} 'endpoint {}))) 'ok)",
                    key(mind),
                    record(mind),
                    print(&Value::String(expected.clone()))
                ),
            )
            .await?;
        }
    } else {
        seed_ceiling(peer, relay_url, mind).await?;
        let entry = super::transcript::startup_entry(connection, mind).await?;
        let key = key(mind);
        let record = record(mind);
        let form = format!(
            "(if (= (keys {record}) '()) (do (let {MINDS} (set {MINDS} {key}
             (set (set (set (set {record} 'transcript '({entry})) 'observed-model (get {CEILINGS} {key})) 'model (get {CEILINGS} {key})) 'endpoint \"{expected}\")))
             (lock {MINDS} {key}) true) false)"
        );
        if mutate(connection, &form).await? != Value::sym("true") {
            return Err(format!("mind {mind} record changed before initialization"));
        }
    }
    confirm(connection, mind, &expected).await?;
    // r[impl minds.result-budget]
    let archive = crate::mind::tool_archive(mind);
    if !present(connection, &archive).await? {
        mutate(
            connection,
            &format!("(do (let {archive} {{}}) (lock {archive}) true)"),
        )
        .await?;
    }
    if owner(connection, &archive).await? != Some(expected) {
        return Err(format!("{archive} must be owned by its mind"));
    }
    Ok(())
}

// r[impl minds.provider]
// r[impl minds.history-authority]
/// A mind's record must be locked to its own key and must name that key in `endpoint`.
async fn confirm(connection: &Connection, mind: &str, expected: &str) -> Result<(), String> {
    match owner(connection, &record_path(mind)).await? {
        Some(holder) if holder == expected => {}
        Some(holder) => return Err(format!("mind {mind} is locked by {holder}")),
        None => return Err(format!("mind {mind} is unlocked")),
    }
    match query(connection, &endpoint_field(mind)).await? {
        Value::String(stored) if stored == expected => Ok(()),
        Value::String(stored) => Err(format!("mind {mind} resumed with key {stored}")),
        other => Err(format!("mind {mind} endpoint is {}", print(&other))),
    }
}
