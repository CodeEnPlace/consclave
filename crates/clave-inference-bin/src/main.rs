use clap::Parser;
use clave_inference_lib::{driver, setup};
use std::{
    io::{self, Write},
    path::PathBuf,
    process::ExitCode,
};

// r[impl minds.provider]
/// Identity file used when none is named, inside the state directory.
const DEFAULT_SLOT: &str = "mind.key";

// r[impl minds.provider]
// r[impl server.relay]
/// Serve Clave minds against a kernel. Each identity file is one mind.
#[derive(Parser)]
struct Cli {
    /// Kernel public key, optionally followed by @IP:PORT.
    #[arg(long, env = "CLAVE_PEER")]
    peer: String,
    /// Directory holding mind identities. A missing directory is created.
    #[arg(long, default_value = ".clave-inference")]
    state: PathBuf,
    /// Persistent mind identity, repeatable, one mind each. A missing file is created, and its public key is the
    /// mind's ID. A bare name resolves inside the state directory. Defaults to one mind in the state directory.
    #[arg(long = "identity", env = "CLAVE_IDENTITY")]
    identities: Vec<PathBuf>,
    /// Home iroh relay URL. Overrides CLAVE_RELAY_URL.
    #[arg(long)]
    relay_url: Option<String>,
}

// r[impl minds.provider]
async fn run(cli: Cli) -> Result<(), String> {
    std::fs::create_dir_all(&cli.state).map_err(|err| format!("{}: {err}", cli.state.display()))?;
    let identities = match cli.identities.as_slice() {
        [] => vec![cli.state.join(DEFAULT_SLOT)],
        named => named.iter().map(|path| cli.state.join(path)).collect(),
    };
    let mut minds = Vec::new();
    for identity in &identities {
        minds.push(setup::attach(&cli.peer, identity, cli.relay_url.as_deref()).await?);
    }
    {
        let mut out = io::stdout().lock();
        for mind in &minds {
            writeln!(out, "{} {}", mind.mind, mind.binding).map_err(|err| err.to_string())?;
        }
        out.flush().map_err(|err| err.to_string())?;
    }
    let mut drivers = tokio::task::JoinSet::new();
    for mind in minds {
        drivers.spawn_local(driver::run_mind(mind));
    }
    let mut failed = false;
    while let Some(outcome) = drivers.join_next().await {
        if let Err(reason) = outcome
            .map_err(|err| err.to_string())
            .and_then(|result| result)
        {
            eprintln!("{reason}");
            failed = true;
        }
    }
    if failed {
        Err("inference driver stopped with errors".into())
    } else {
        Ok(())
    }
}

// r[impl cli.output]
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match tokio::task::LocalSet::new()
        .run_until(run(Cli::parse()))
        .await
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
