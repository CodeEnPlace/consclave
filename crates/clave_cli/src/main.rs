use clap::{Parser, Subcommand};
use clave_core::{PRELUDE, Scope, Session, print};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};
use tempfile::NamedTempFile;

/// Evaluate expressions against persistent Clave state.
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
}

// A stable sibling lock covers the entire transaction, including creation and atomic replacement of the state inode.
fn transaction_lock(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path.with_added_extension("lock"))?;
    file.lock()?;
    Ok(file)
}

// r[impl cli.commit]
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let mut temp = NamedTempFile::new_in(path.parent().unwrap_or(Path::new(".")))?;
    writeln!(temp, "{text}")?;
    if let Ok(metadata) = fs::metadata(path) {
        temp.as_file().set_permissions(metadata.permissions())?;
    }
    temp.as_file().sync_all()?;
    temp.persist(path)?;
    Ok(())
}

// r[impl cli.probe] r[impl cli.form] r[impl cli.initial] r[impl cli.abort] r[impl cli.commit]
async fn probe(path: &Path, source: &str) -> Result<String, String> {
    let path = match path.canonicalize() {
        Ok(target) => target,
        Err(err) if err.kind() == io::ErrorKind::NotFound && !path.is_symlink() => path.to_owned(),
        Err(err) => return Err(err.to_string()),
    };
    let _lock = transaction_lock(&path).map_err(|e| e.to_string())?;
    let mut session = match fs::read_to_string(&path) {
        Ok(text) => Session::new(Scope::load_state(&Scope::initial(), &text)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let mut session = Session::default();
            session.submit(PRELUDE).await.map_err(|e| print(&e))?;
            session
        }
        Err(err) => return Err(err.to_string()),
    };
    let result = session.submit(source).await.map_err(|e| print(&e))?;
    replace(&path, &session.root().write_state()?).map_err(|e| e.to_string())?;
    Ok(print(&result))
}

// r[impl cli.output]
fn main() -> ExitCode {
    let Command::Probe { state_file, sexp } = Args::parse().command;
    match futures::executor::block_on(probe(&state_file, &sexp)) {
        Ok(result) => {
            println!("{result}");
            ExitCode::SUCCESS
        }
        Err(reason) => {
            eprintln!("{}: {reason}", state_file.display());
            ExitCode::FAILURE
        }
    }
}
