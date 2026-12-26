//! Discover registered minds without forcing any pending transcript content.
use crate::{driver, mind::valid_id, setup};
use clave_kernel_lib::{
    bind_endpoint_with_relay,
    wire::{self, Frame, Op},
};
use clave_lang::{Value, read};
use iroh::endpoint::Connection;
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    path::{Path, PathBuf},
};
use tokio::task::JoinHandle;

// r[impl minds.discovery]
struct RunningMind(JoinHandle<()>);

// r[impl minds.discovery]
impl Drop for RunningMind {
    // r[impl minds.discovery]
    fn drop(&mut self) {
        self.0.abort();
    }
}

// r[impl minds.discovery]
pub async fn run(peer: &str, state: &Path, relay_url: Option<&str>) -> Result<(), String> {
    std::fs::create_dir_all(state).map_err(wire::message)?;
    let endpoint = bind_endpoint_with_relay(None, relay_url).await?;
    let connection = wire::connect(&endpoint, wire::address(peer)?).await?;
    setup::initialize(&connection, peer, relay_url).await?;
    let mut watch = wire::request(&connection, Op::Watch, b"(keys minds)").await?;
    let mut active = HashMap::new();
    let mut first = true;
    while let Frame::Sample(bytes) = wire::frame(&mut watch).await? {
        let Value::List(keys) =
            read(std::str::from_utf8(&bytes).map_err(wire::message)?).map_err(wire::message)?
        else {
            return Err("expected a list of mind IDs".into());
        };
        let ids: HashSet<_> = keys
            .iter()
            .filter_map(|key| match key {
                Value::String(id) if valid_id(id) || setup::legacy(id) => Some(id.as_str()),
                _ => None,
            })
            .collect();
        if first {
            report("ready")?;
            first = false;
        }
        active.retain(|id: &String, _| ids.contains(id.as_str()));
        for id in ids {
            active.entry(id.to_owned()).or_insert_with(|| {
                RunningMind(tokio::task::spawn_local(serve(
                    connection.clone(),
                    peer.to_owned(),
                    state.to_owned(),
                    id.to_owned(),
                    relay_url.map(str::to_owned),
                )))
            });
        }
    }
    drop(active);
    endpoint.close().await;
    Ok(())
}

// r[impl minds.discovery]
async fn serve(
    management: Connection,
    peer: String,
    state: PathBuf,
    id: String,
    relay_url: Option<String>,
) {
    let result = async {
        let mind = setup::attach(&management, &peer, &state, &id, relay_url.as_deref()).await?;
        report(&format!("{id} {}", mind.binding))?;
        driver::run_mind(mind).await
    }
    .await;
    if let Err(reason) = result {
        eprintln!("mind {id}: {reason}");
    }
}

// r[impl minds.discovery]
fn report(line: &str) -> Result<(), String> {
    let mut out = io::stdout().lock();
    writeln!(out, "{line}")
        .and_then(|()| out.flush())
        .map_err(wire::message)
}
