//! Terminal chat over an authenticated connection to a Clave kernel.
use clave_kernel_lib::{bind_endpoint_with_relay, wire};
use std::path::Path;

// r[impl tui.direct-actions]
pub mod actions;
// r[impl tui.transport]
pub mod lisp;
// r[impl tui.transport]
pub mod net;
// r[impl tui.transport]
pub mod ui;

// r[impl tui.transport]
pub async fn run(peer: &str, identity: Option<&Path>, relay: Option<&str>) -> Result<(), String> {
    let address = wire::address(peer)?;
    let endpoint = bind_endpoint_with_relay(identity, relay).await?;
    let result = async {
        let connection = wire::connect(&endpoint, address).await?;
        lisp::install(&connection).await?;
        ui::run(net::Client::new(endpoint.clone(), connection)).await
    }
    .await;
    endpoint.close().await;
    result
}
