use clap::Parser;
use clave_hand_lib::Hand;
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

// r[impl hands.registration]
// r[impl server.relay]
/// Register a hand with a Clave kernel and serve its calls.
#[derive(Parser)]
struct Cli {
    /// Kernel public key, optionally followed by @IP:PORT.
    #[arg(long, env = "CLAVE_PEER")]
    peer: String,
    /// Persistent hand service key. Its outbound caller key is stored in FILE.caller.
    #[arg(long, env = "CLAVE_IDENTITY")]
    identity: Option<PathBuf>,
    /// Home iroh relay URL. Overrides CLAVE_RELAY_URL.
    #[arg(long)]
    relay_url: Option<String>,
}

// r[impl hands.registration]
async fn run(cli: Cli) -> Result<(), String> {
    let hand =
        Hand::attach_with_relay(&cli.peer, cli.identity.as_deref(), cli.relay_url.as_deref())
            .await?;
    {
        let mut out = io::stdout().lock();
        writeln!(out, "{}", hand.binding())
            .and_then(|_| out.flush())
            .map_err(|err| err.to_string())?;
    }
    hand.serve().await
}
// r[impl hands.registration]
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("{err}");
            ExitCode::FAILURE
        }
    }
}
