//! cargo run -p clave-kernel-lib --example echo -- PEER [IDENTITY_FILE]
use clave_kernel_lib::{
    bind_endpoint,
    wire::{self, Op},
};
use std::path::Path;
use tokio::sync::mpsc;

// r[impl external.handle]
// r[impl external.invocation]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let peer = args.next().ok_or("expected a kernel peer address")?;
    let identity = args.next();
    let endpoint = bind_endpoint(identity.as_deref().map(Path::new)).await?;
    let actor = bind_endpoint(None).await?;
    if actor.id() == endpoint.id() {
        return Err("echo caller and service require distinct identity keys".into());
    }
    let addr = wire::address(&peer)?;
    let conn = wire::connect(&actor, addr.clone()).await?;
    let service = wire::register_provider(&endpoint, addr).await?;
    let (tx, mut incoming) = mpsc::channel(16);
    tokio::spawn(wire::accept_streams(service, tx));
    let bind = format!(
        r#"(do (let echo (clave/external-query "{}")) true)"#,
        endpoint.id()
    );
    wire::once(&conn, Op::Eval, bind.as_bytes()).await?;
    println!("echo attached as {}", endpoint.id());
    while let Some(mut req) = incoming.recv().await {
        let result = if req.op == Op::Query {
            Ok(req.body)
        } else {
            Err("echo expects a query".into())
        };
        wire::finish(&mut req.reply, result).await?;
    }
    Ok(())
}
