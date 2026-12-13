use clap::Parser;
use clave_core::{Session, Value, print};
use std::{
    fs,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// Evaluate one Clave prelude, then one or more single-form scripts in order.
#[derive(Parser)]
#[command(name = "clave", version)]
struct Args {
    /// Evaluate this file to establish initial bindings.
    #[arg(long, value_name = "FILE")]
    prelude: PathBuf,
    /// Evaluate one script. Repeat in execution order to share bindings across files.
    #[arg(long, required = true, value_name = "FILE")]
    script: Vec<PathBuf>,
}

// r[impl cli.script] r[impl cli.prelude]
async fn file(session: &mut Session, path: &Path) -> Result<Value, String> {
    let source = fs::read_to_string(path).map_err(|err| format!("{}: {err}", path.display()))?;
    session
        .submit(&source)
        .await
        .map_err(|err| format!("{}: {}", path.display(), print(&err)))
}

// r[impl cli.files] r[impl cli.abort] r[impl cli.output]
async fn execute(args: Args) -> Result<(), String> {
    let mut session = Session::default();
    let mut result = file(&mut session, &args.prelude).await?;
    for path in args.script {
        result = file(&mut session, &path).await?;
    }
    println!("{}", print(&result));
    Ok(())
}

fn main() -> ExitCode {
    match futures::executor::block_on(execute(Args::parse())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("{reason}");
            ExitCode::FAILURE
        }
    }
}
