use clap::Parser;
use clave_tui_lib::run;
use std::{path::PathBuf, process::ExitCode};

// r[impl tui.transport]
/// Chat with minds on a Clave kernel.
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
}
// r[impl tui.transport]
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(&cli.peer, cli.identity.as_deref(), cli.relay_url.as_deref()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
