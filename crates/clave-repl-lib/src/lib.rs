//! Plain S-expression client for an authenticated Clave kernel.
use clave_kernel_lib::{
    bind_endpoint,
    wire::{self, Frame, Op, message},
};
use std::{io::Write, path::Path};

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum Mode {
    Query,
    Mutation,
    Subscription,
}

pub async fn run(
    peer: &str,
    identity: Option<&Path>,
    mode: Mode,
    sexp: &str,
    mut output: impl Write,
) -> Result<(), String> {
    let address = wire::address(peer)?;
    let endpoint = bind_endpoint(identity).await?;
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
