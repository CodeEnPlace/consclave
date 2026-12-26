use clap::Parser;
use clave_inference_lib::registry;
use std::{path::PathBuf, process::ExitCode};

// r[impl minds.provider]
// r[impl server.relay]
/// Discover and serve minds registered with a Clave kernel.
#[derive(Parser)]
struct Cli {
    /// Kernel public key, optionally followed by @IP:PORT.
    #[arg(long, env = "CLAVE_PEER")]
    peer: String,
    /// Directory holding mind identities. A missing directory is created.
    #[arg(long, default_value = ".clave-inference")]
    state: PathBuf,
    /// Home iroh relay URL. Overrides CLAVE_RELAY_URL.
    #[arg(long)]
    relay_url: Option<String>,
}

// r[impl cli.output]
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match tokio::task::LocalSet::new()
        .run_until(registry::run(
            &cli.peer,
            &cli.state,
            cli.relay_url.as_deref(),
        ))
        .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
