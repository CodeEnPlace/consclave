#![feature(ip)]
mod hand_runner;
mod hands;
mod inference;
mod network;
mod snapshots;
mod store;

use clap::{Parser, Subcommand};
use std::{path::PathBuf, process::ExitCode};

/// Evaluate Clave expressions locally or over iroh.
#[derive(Parser)]
#[command(name = "clave", version, disable_help_subcommand = true)]
struct Args {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Evaluate one expression and commit the updated state to the same file.
    Probe {
        /// A missing file starts with the bundled prelude.
        state_file: PathBuf,
        #[arg(allow_hyphen_values = true)]
        sexp: String,
    },
    /// Serve a persistent state over iroh. Prints the public endpoint ID on startup.
    Serve { state_file: PathBuf },
    /// Register this host as a long-running hand.
    Hand {
        #[arg(long, env = "CLAVE_PEER")]
        peer: String,
        #[arg(long)]
        hostname: Option<String>,
        #[arg(long = "allow-command")]
        allowed: Vec<String>,
        #[arg(long, default_value = ".clave-hand")]
        identity: PathBuf,
    },
    /// Watch read-only expressions and print one value per line.
    Query {
        #[arg(long, env = "CLAVE_PEER")]
        peer: String,
        #[arg(required = true, num_args = 1.., allow_hyphen_values = true)]
        sexps: Vec<String>,
    },
    /// Submit one expression to a running server.
    Run {
        /// Server's public iroh endpoint ID. Overrides CLAVE_PEER.
        #[arg(long, env = "CLAVE_PEER")]
        peer: String,
        #[arg(allow_hyphen_values = true)]
        sexp: String,
    },
}

async fn execute(command: Command) -> Result<ExitCode, String> {
    match command {
        Command::Probe { state_file, sexp } => {
            let result = store::probe(&state_file, &sexp)
                .await
                .map_err(|reason| format!("{}: {reason}", state_file.display()))?;
            println!("{result}");
        }
        Command::Serve { state_file } => {
            let store = store::Store::open(&state_file)
                .await
                .map_err(|reason| format!("{}: {reason}", state_file.display()))?;
            network::serve(store).await?;
        }
        Command::Hand {
            peer,
            hostname,
            allowed,
            identity,
        } => network::hand::run(&peer, hostname, allowed, &identity).await?,
        Command::Query { peer, sexps } => return network::query::run(&peer, sexps).await,
        Command::Run { peer, sexp } => return network::run(&peer, &sexp).await,
    }
    Ok(ExitCode::SUCCESS)
}

// r[impl cli.output] r[impl server.transport]
#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match execute(Args::parse().command).await {
        Ok(status) => status,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
