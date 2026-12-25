//! Authenticated Clave kernel process, external RPC and durable state.
mod blobs;
mod identity;
mod kernel;
mod natives;
mod pending;
mod runtime;
mod snapshot;
mod storage;
pub mod wire;

pub use blobs::{BlobStore, download, upload};
pub use identity::key;
pub use kernel::Kernel;

/// Bind an endpoint using the deployment's home relay and persisted identity.
pub async fn bind_endpoint(identity: Option<&std::path::Path>) -> Result<iroh::Endpoint, String> {
    use iroh::{Endpoint, RelayMode, RelayUrl, endpoint::presets};
    use std::env::{VarError, var};

    let mut builder = Endpoint::builder(presets::N0);
    match var("CLAVE_RELAY_URL") {
        Ok(value) => {
            let url: RelayUrl = value.parse().map_err(|_| "invalid CLAVE_RELAY_URL")?;
            if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
                return Err("CLAVE_RELAY_URL must be an HTTP or HTTPS URL with a host".into());
            }
            builder = builder.relay_mode(RelayMode::custom([url]));
        }
        Err(VarError::NotPresent) => {}
        Err(VarError::NotUnicode(_)) => return Err("invalid Unicode in CLAVE_RELAY_URL".into()),
    }
    if let Some(path) = identity {
        builder = builder.secret_key(key(path).map_err(wire::message)?);
    }
    builder.bind().await.map_err(wire::message)
}
