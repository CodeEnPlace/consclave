//! Mind bootstrap: endpoint identity, kernel attachment, seeded state and the captured startup prompts.
//!
//! A mind is its own iroh endpoint: the hex public key is the mind ID, the transcript identity and the authority
//! its Lisp calls act with. Identity files come from the command line only, so no path ever originates in kernel
//! state. One process can bootstrap several independent minds by attaching each of its identity files.
// r[impl minds.model-change]
mod state;
// r[impl minds.startup]
mod transcript;

use clave_kernel_lib::{bind_endpoint_with_relay, wire};
use iroh::{Endpoint, PublicKey, endpoint::Connection};
use std::path::Path;

// r[impl minds.provider]
/// Reverse-call route a mind serves, mirroring the `hand` route of clave-hand-lib.
pub const ROUTE: &str = "mind";

// r[impl minds.provider]
/// Everything the driver needs to run one mind.
///
/// The endpoint travels with the connection because dropping it closes the connection underneath the driver: see
/// clave-hand-lib, which keeps both and closes the endpoint when its loop ends.
pub struct MindSetup {
    pub(crate) identity_lock: std::fs::File,
    pub endpoint: Endpoint,
    pub connection: Connection,
    pub mind: PublicKey,
    pub binding: String,
}

// r[impl minds.provider]
// r[impl minds.startup]
/// Attach one mind to a kernel: bind its persistent identity, register its external invocation, seed the shared
/// mind state when absent and capture this mind's startup prompts exactly once.
pub async fn attach(
    peer: &str,
    identity: &Path,
    relay_url: Option<&str>,
) -> Result<MindSetup, String> {
    let address = wire::address(peer)?;
    let endpoint = bind_endpoint_with_relay(Some(identity), relay_url).await?;
    let identity_lock = std::fs::File::open(identity).map_err(|err| err.to_string())?;
    identity_lock
        .try_lock()
        .map_err(|err| format!("cannot lock identity file {}: {err}", identity.display()))?;
    let connection = wire::connect(&endpoint, address).await?;
    let mind = endpoint.id();
    let binding = format!("minds/{mind}/invocation");
    let registration =
        format!("(begin (let {binding} (clave/external-mutation \"{mind}\" '(\"{ROUTE}\"))) 'ok)");
    let ack = wire::once(&connection, wire::Op::Eval, registration.as_bytes()).await?;
    if ack != b"ok" {
        return Err("unexpected mind registration reply".into());
    }
    state::ensure(&connection, peer, relay_url, &mind).await?;
    Ok(MindSetup {
        identity_lock,
        endpoint,
        connection,
        mind,
        binding,
    })
}
