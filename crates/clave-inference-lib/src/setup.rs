//! Mind identity files and authenticated attachment to registry records.
// r[impl minds.mailbox]
mod mail;
// r[impl minds.model-change]
mod state;
// r[impl minds.startup]
mod transcript;

use crate::mind::valid_id;
use clave_kernel_lib::{bind_endpoint_with_relay, key, wire};
use iroh::{Endpoint, PublicKey, endpoint::Connection};
use state::Registration;
use std::path::{Path, PathBuf};

// r[impl minds.provider]
/// Everything the driver needs to run one mind.
///
/// The endpoint travels with the connection because dropping it closes the connection underneath the driver: see
/// clave-hand-lib, which keeps both and closes the endpoint when its loop ends. The identity lock is held for as
/// long as the mind runs, so a second process cannot serve the same registry ID from the same state directory.
pub struct MindSetup {
    pub(crate) identity_lock: std::fs::File,
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub mind: String,
    pub binding: String,
    pub(crate) service: Endpoint,
    pub(crate) invocations: Connection,
}

// r[impl minds.discovery]
// r[impl minds.model-change]
// r[impl minds.startup]
/// Seed the registry, the shared globals and the prompt hooks before any mind is registered.
///
/// Takes a detached management connection, one that belongs to no mind, plus the peer and relay it needs to bind
/// a throwaway endpoint of its own for the deployment default: the default tuple must end up owned by a key that
/// is discarded, not by the management client. It claims no admin rights and never writes clave/admin-keys. The
/// registry is seeded as an empty map, which per r[minds.discovery] starts no minds until a record is added.
pub(crate) async fn initialize(
    connection: &Connection,
    peer: &str,
    relay_url: Option<&str>,
) -> Result<(), String> {
    state::initialize(connection, peer, relay_url).await
}

// r[impl minds.provider]
// r[impl minds.discovery]
// r[impl minds.startup]
/// Attach one registered mind to a kernel: resume or provision its key, claim or confirm its record, and only
/// then publish its reverse-call binding.
pub(crate) async fn attach(
    management: &Connection,
    peer: &str,
    state: &Path,
    id: &str,
    relay_url: Option<&str>,
) -> Result<MindSetup, String> {
    if !valid_id(id) && !legacy(id) {
        return Err(format!("{id} is not a registry ID"));
    }
    let address = wire::address(peer)?;
    let registration = state::registration(management, id).await?;
    let identity = identity_for(state, id, &registration)?;
    let endpoint = bind_endpoint_with_relay(Some(&identity), relay_url).await?;
    let identity_lock = std::fs::File::open(&identity).map_err(|err| err.to_string())?;
    identity_lock
        .try_lock()
        .map_err(|err| format!("cannot lock identity file {}: {err}", identity.display()))?;
    let mind_key = endpoint.id();
    let service_key = state.join(format!("{id}.parts.key"));
    if key(&service_key).map_err(wire::message)?.public() == mind_key {
        return Err("mind caller and parts service require distinct identity keys".into());
    }
    let connection = wire::connect(&endpoint, address.clone()).await?;
    // The record is claimed or confirmed first. A competing inferer whose key does not match fails here, before
    // it can republish the binding of a mind that is already running.
    state::ensure(&connection, peer, relay_url, id, &mind_key, &registration).await?;
    let service = bind_endpoint_with_relay(Some(&service_key), relay_url).await?;
    let invocations = wire::register_provider(&service, address).await?;
    let binding = publish(&connection, id, &service.id()).await?;
    Ok(MindSetup {
        identity_lock,
        endpoint,
        connection,
        mind: id.to_owned(),
        binding,
        service,
        invocations,
    })
}

// r[impl minds.provider]
/// The mind's caller key owns the record; the separate service key receives its parts calls.
async fn publish(
    connection: &Connection,
    id: &str,
    service_key: &PublicKey,
) -> Result<String, String> {
    let binding = format!("minds/{id}/invocation");
    let registration =
        format!("(do (let {binding} (clave/external-mutation \"{service_key}\")) 'ok)");
    let ack = wire::once(connection, wire::Op::Eval, registration.as_bytes()).await?;
    if ack != b"ok" {
        return Err("unexpected mind registration reply".into());
    }
    Ok(binding)
}

// r[impl minds.provider]
/// Whether an ID is a registry ID from before stable IDs, which is the mind's own public key in hex.
pub(crate) fn legacy(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

// r[impl minds.provider]
/// The key file this mind must use.
///
/// A compact ID's own slot is preferred and provisioned when the mind is new. A record that is already owned must
/// resume with the key it was registered under: its slot, or any key file in the state directory whose public key
/// matches. A missing key for an owned record is an error, never a reprovision, because provisioning a fresh key
/// would strand the record's transcript behind a lock nobody holds.
fn identity_for(state: &Path, id: &str, registration: &Registration) -> Result<PathBuf, String> {
    let slot = state.join(format!("{id}.key"));
    let Registration::Owned { key: required, .. } = registration else {
        return Ok(slot);
    };
    if slot.exists() && public_key(&slot).is_ok_and(|key| key == *required) {
        return Ok(slot);
    }
    if !legacy(id) {
        return Err(format!(
            "missing or mismatched identity for registered mind {id}"
        ));
    }
    search(state, required)?.ok_or_else(|| {
        format!(
            "registered mind {id} needs key {required}, which is not in {}",
            state.display()
        )
    })
}

// r[impl minds.provider]
/// The hex public key a key file holds.
fn public_key(path: &Path) -> Result<String, String> {
    key(path)
        .map(|secret| secret.public().to_string())
        .map_err(|err| format!("{}: {err}", path.display()))
}

// r[impl minds.provider]
/// Find the key file in the state directory whose public key is the one wanted, including an old `mind.key` or
/// any custom filename. Only existing files are read: nothing here creates a key.
fn search(state: &Path, wanted: &str) -> Result<Option<PathBuf>, String> {
    let entries = match std::fs::read_dir(state) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("{}: {err}", state.display())),
    };
    for entry in entries {
        let entry = entry.map_err(wire::message)?;
        if !entry.file_type().map_err(wire::message)?.is_file() {
            continue;
        }
        let path = entry.path();
        // An iroh secret key is exactly 32 bytes; anything else in the directory is not a candidate.
        if !path.is_file() || std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) != 32 {
            continue;
        }
        if public_key(&path).is_ok_and(|key| key == wanted) {
            return Ok(Some(path));
        }
    }
    Ok(None)
}
