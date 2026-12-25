//! Plain S-expression client for an authenticated Clave kernel.
use clave_kernel_lib::{
    bind_endpoint_with_relay,
    wire::{self, Frame, Op, message},
};
use std::{io::Write, path::Path};

// r[impl repl.mode]
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Mode {
    Query,
    Mutation,
    Subscription,
}

// r[impl cli.form]
// r[impl repl.mode]
pub async fn run(
    peer: &str,
    identity: Option<&Path>,
    mode: Mode,
    sexp: &str,
    output: impl Write,
) -> Result<(), String> {
    run_with_relay(peer, identity, None, mode, sexp, output).await
}

// r[impl cli.form]
// r[impl repl.mode]
// r[impl cli.output]
// r[impl server.relay]
pub async fn run_with_relay(
    peer: &str,
    identity: Option<&Path>,
    relay_url: Option<&str>,
    mode: Mode,
    sexp: &str,
    mut output: impl Write,
) -> Result<(), String> {
    let address = wire::address(peer)?;
    let endpoint = bind_endpoint_with_relay(identity, relay_url).await?;
    let result = async {
        let connection = wire::connect(&endpoint, address).await?;
        let op = match mode {
            Mode::Query => Op::Query,
            Mode::Mutation => Op::Eval,
            Mode::Subscription => Op::Watch,
        };
        let mut emit = |bytes: &[u8]| {
            let text = std::str::from_utf8(bytes).map_err(message)?;
            writeln!(output, "{text}").map_err(message)?;
            output.flush().map_err(message)
        };
        if op != Op::Watch {
            return emit(&wire::once(&connection, op, sexp.as_bytes()).await?);
        }
        let mut reply = wire::request(&connection, op, sexp.as_bytes()).await?;
        loop {
            match wire::frame(&mut reply).await? {
                Frame::Sample(data) => emit(&data)?,
                Frame::Done(data) if data.is_empty() => return Ok(()),
                Frame::Done(data) => return emit(&data),
            }
        }
    }
    .await;
    endpoint.close().await;
    result
}
