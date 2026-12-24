//! cargo run -p clave-kernel-lib --example echo -- PEER [IDENTITY_FILE]
use clave_kernel_lib::{
    key,
    wire::{self, Op, message},
};
use clave_lang::{Value, print, read};
use iroh::{Endpoint, endpoint::presets};
use std::path::Path;
use tokio::sync::mpsc;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let peer = args.next().ok_or("expected a kernel peer address")?;
    let mut endpoint = Endpoint::builder(presets::N0);
    if let Some(path) = args.next() {
        endpoint = endpoint.secret_key(key(Path::new(&path)).map_err(message)?);
    }
    let endpoint = endpoint.bind().await.map_err(message)?;
    let conn = wire::connect(&endpoint, wire::address(&peer)?).await?;
    let (tx, mut incoming) = mpsc::channel(16);
    tokio::spawn(wire::accept_streams(conn.clone(), tx));
    let bind = format!(
        r#"(begin (let echo (clave/external-query "{}" '("echo"))) true)"#,
        endpoint.id()
    );
    wire::once(&conn, Op::Eval, bind.as_bytes()).await?;
    println!("echo attached as {}", endpoint.id());
    while let Some(mut req) = incoming.recv().await {
        let result = (|| {
            if req.op != Op::Query {
                return Err("unsupported operation".into());
            }
            let Value::List(fields) = read(std::str::from_utf8(&req.body).map_err(message)?)?
            else {
                return Err("invalid call".into());
            };
            let expected = Value::list([Value::String("echo".into())]);
            if fields.front() != Some(&expected) {
                return Err("unknown path".into());
            }
            let Some(args @ Value::List(_)) = fields.get(1) else {
                return Err("invalid arguments".into());
            };
            Ok(print(args).into_bytes())
        })();
        wire::finish(&mut req.reply, result).await?;
    }
    Ok(())
}
