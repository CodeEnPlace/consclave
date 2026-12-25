use clap::Parser;
use clave_repl_lib::{Mode, run_with_relay};
use std::{io, path::PathBuf, process::ExitCode};

// r[impl cli.form]
// r[impl repl.mode]
// r[impl server.relay]
/// Evaluate one Clave form on a kernel.
#[derive(Parser)]
struct Cli {
    /// Kernel public key, optionally followed by @IP:PORT.
    #[arg(long, env = "CLAVE_PEER")]
    peer: String,

    /// Persistent client identity file. A missing file is created.
    #[arg(long, env = "CLAVE_IDENTITY")]
    identity: Option<PathBuf>,
    /// Home iroh relay URL. Overrides CLAVE_RELAY_URL.
    #[arg(long)]
    relay_url: Option<String>,

    #[arg(value_enum)]
    mode: Mode,

    #[arg(allow_hyphen_values = true)]
    sexp: String,
}

// r[impl cli.output]
// r[impl cli.form]
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run_with_relay(
        &cli.peer,
        cli.identity.as_deref(),
        cli.relay_url.as_deref(),
        cli.mode,
        &cli.sexp,
        io::stdout().lock(),
    )
    .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
