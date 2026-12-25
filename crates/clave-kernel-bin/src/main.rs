use clap::{Parser, Subcommand};
use clave_kernel_lib::{
    Kernel, bind_endpoint_with_relay,
    wire::{self, Frame, Op, message},
};
use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
};

// r[impl server.identity]
// r[impl server.relay]
#[derive(Parser)]
struct Cli {
    /// Private identity file. A missing file is created with mode 0600.
    #[arg(long, global = true)]
    identity: Option<PathBuf>,
    /// Home iroh relay URL. Overrides CLAVE_RELAY_URL.
    #[arg(long, global = true)]
    relay_url: Option<String>,
    #[command(subcommand)]
    command: Command,
}
// r[impl server.transport]
// r[impl blob.transfer]
#[derive(Subcommand)]
enum Command {
    Serve {
        directory: PathBuf,
    },
    Eval {
        peer: String,
        form: String,
    },
    Watch {
        peer: String,
        form: String,
    },
    BlobPut {
        peer: String,
        file: PathBuf,
    },
    BlobGet {
        peer: String,
        hash: String,
        file: PathBuf,
    },
}

// r[impl server.session]
// r[impl server.identity]
// r[impl blob.transfer]
async fn run(cli: Cli) -> Result<(), String> {
    let identity = match &cli.command {
        Command::Serve { directory } => {
            fs::create_dir_all(directory).map_err(message)?;
            Some(
                cli.identity
                    .unwrap_or_else(|| directory.join("identity.key")),
            )
        }
        _ => cli.identity,
    };
    let endpoint = bind_endpoint_with_relay(identity.as_deref(), cli.relay_url.as_deref()).await?;
    let (peer, op, body) = match cli.command {
        Command::Serve { directory } => {
            let mut kernel = Kernel::start(endpoint, &directory).await?;
            let addr = kernel.addr();
            let id = addr.id;
            match addr.ip_addrs().next() {
                Some(ip) => println!("{id}@{ip}"),
                None => println!("{id}"),
            }
            io::stdout().flush().map_err(message)?;
            tokio::select! {r=tokio::signal::ctrl_c()=>r.map_err(message)?,r=kernel.stopped()=>return r}
            return kernel.shutdown().await;
        }
        Command::Eval { peer, form } => (peer, Op::Eval, form.into_bytes()),
        Command::Watch { peer, form } => (peer, Op::Watch, form.into_bytes()),
        Command::BlobPut { peer, file } => {
            let conn = endpoint
                .connect(wire::address(&peer)?, wire::BLOB_ALPN)
                .await
                .map_err(message)?;
            let id = clave_kernel_lib::upload(&conn, &file).await?;
            println!("#blob:{:016x}", u64::from_be_bytes(id));
            endpoint.close().await;
            return Ok(());
        }
        Command::BlobGet { peer, hash, file } => {
            let hex = hash.strip_prefix("#blob:").unwrap_or(&hash);
            if hex.len() != 16 {
                return Err("expected 16 hex digits".into());
            }
            let id = u64::from_str_radix(hex, 16).map_err(message)?.to_be_bytes();
            let conn = endpoint
                .connect(wire::address(&peer)?, wire::BLOB_ALPN)
                .await
                .map_err(message)?;
            clave_kernel_lib::download(&conn, id, &file).await?;
            endpoint.close().await;
            return Ok(());
        }
    };
    let conn = wire::connect(&endpoint, wire::address(&peer)?).await?;
    let mut stream = wire::request(&conn, op, &body).await?;
    loop {
        match wire::frame(&mut stream).await? {
            Frame::Sample(v) => println!("{}", std::str::from_utf8(&v).map_err(message)?),
            Frame::Done(v) if v.is_empty() => break,
            Frame::Done(v) => {
                println!("{}", std::str::from_utf8(&v).map_err(message)?);
                break;
            }
        }
    }
    endpoint.close().await;
    Ok(())
}
// r[impl server.session]
#[tokio::main(flavor = "current_thread")]
async fn run_cli(cli: Cli) -> std::process::ExitCode {
    match tokio::task::LocalSet::new().run_until(run(cli)).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

// r[impl kernel.evaluation-stack]
fn main() -> std::process::ExitCode {
    let cli = Cli::parse();
    if matches!(cli.command, Command::Serve { .. }) {
        // A current-thread Tokio runtime evaluates mutations on the thread that drives it.
        match std::thread::Builder::new()
            .name("clave-kernel".into())
            .stack_size(Kernel::STACK_BYTES)
            .spawn(move || run_cli(cli))
        {
            Ok(owner) => owner
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(error) => {
                eprintln!("could not start kernel thread: {error}");
                std::process::ExitCode::FAILURE
            }
        }
    } else {
        run_cli(cli)
    }
}
