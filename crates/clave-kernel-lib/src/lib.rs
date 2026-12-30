#![recursion_limit = "256"]
//! Authenticated Clave kernel process, external RPC and durable state.
// r[impl blob.store]
mod blobs;
// r[impl server.identity]
mod identity;
// r[impl server.session]
mod kernel;
// r[impl external.samples]
mod pending;
// r[impl external.invocation]
mod runtime;
// r[impl writer.source]
pub mod snapshot;
// r[impl archive.dump]
mod archive;
// r[impl server.durability]
mod storage;
// r[impl wasm.call]
mod wasm;
// r[impl server.transport]
pub mod wire;

pub use blobs::{BlobStore, download, upload};
pub use clave_lang::{now, random_id};
pub use identity::key;
pub use kernel::Kernel;

// r[impl server.relay]
/// Bind an endpoint using the deployment's home relay and persisted identity.
pub async fn bind_endpoint(identity: Option<&std::path::Path>) -> Result<iroh::Endpoint, String> {
    bind_endpoint_with_relay(identity, None).await
}

// r[impl server.relay]
/// Bind with an explicit home relay, falling back to CLAVE_RELAY_URL and iroh defaults.
pub async fn bind_endpoint_with_relay(
    identity: Option<&std::path::Path>,
    relay_url: Option<&str>,
) -> Result<iroh::Endpoint, String> {
    use iroh::{Endpoint, RelayMode, RelayUrl, endpoint::presets};
    use std::env::{VarError, var};

    let mut builder = Endpoint::builder(presets::N0);
    let (value, setting) = match relay_url {
        Some(url) => (Ok(url.to_owned()), "--relay-url"),
        None => (var("CLAVE_RELAY_URL"), "CLAVE_RELAY_URL"),
    };
    match value {
        Ok(value) => {
            let url = value
                .parse::<RelayUrl>()
                .ok()
                .filter(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
                .ok_or_else(|| format!("{setting} must be an HTTP or HTTPS URL with a host"))?;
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
