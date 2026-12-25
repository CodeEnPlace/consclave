//! Binary stdout stays off the control stream. The kernel receives a blob only after successful completion.
use super::{Reply, command};
use clave_kernel_lib::{upload, wire::message};
use clave_lang::Value;
use iroh::endpoint::Connection;
use std::{os::unix::process::ExitStatusExt, process::Stdio};
use tokio::{io::AsyncReadExt, process::ChildStderr};

// r[impl hands.blob-error]
const STDERR_LIMIT: usize = 4096;

// r[impl hands.blob-error]
// A descendant can retain stdout or stderr after bash exits. Cancel the entire command group on timeout or disconnect.
struct CommandGroup(Option<libc::pid_t>);

// r[impl hands.blob-error]
impl Drop for CommandGroup {
    // r[impl hands.blob-error]
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            // SAFETY: the child starts its own process group with this positive PID as its group ID.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
    }
}

// r[impl hands.blob-error]
async fn capture_stderr(mut pipe: ChildStderr, diagnostic: &mut Vec<u8>) -> std::io::Result<()> {
    let mut chunk = [0; 8192];
    loop {
        let n = pipe.read(&mut chunk).await?;
        if n == 0 {
            return Ok(());
        }
        let keep = n.min(STDERR_LIMIT - diagnostic.len());
        diagnostic.extend_from_slice(&chunk[..keep]);
    }
}

// r[impl hands.blob]
// r[impl hands.timeout]
// r[impl hands.blob-error]
pub(super) async fn run(
    args: &Value,
    conn: &Connection,
    reply: &mut Reply,
) -> Result<Value, String> {
    let (source, deadline) = command::parameters(args)?;
    let spool = tempfile::NamedTempFile::new().map_err(message)?;
    let mut output = tokio::fs::File::from_std(spool.reopen().map_err(message)?);
    let mut child = command::shell(source)
        .process_group(0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(message)?;
    let mut group = CommandGroup(child.id().map(|pid| pid as libc::pid_t));
    let mut stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let mut diagnostic = Vec::new();

    let finished = tokio::select! {
        result = async {
            let (status, _, ()) = tokio::try_join!(
                child.wait(),
                tokio::io::copy(&mut stdout, &mut output),
                capture_stderr(stderr, &mut diagnostic),
            )?;
            Ok::<_, std::io::Error>(status)
        } => Some(result.map_err(message)?),
        _ = tokio::time::sleep_until(deadline) => None,
        _ = reply.0.stopped() => return Err("caller disconnected".into()),
    };
    let code = match finished {
        Some(status) => {
            group.0 = None;
            status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
        }
        None => {
            drop(group);
            child.wait().await.map_err(message)?;
            124
        }
    };
    if code != 0 {
        return Err(format!(
            "bash-blob exited with code {code}: {}",
            String::from_utf8_lossy(&diagnostic)
        ));
    }
    let id = upload(conn, spool.path()).await?;
    Ok(Value::Blob(id))
}
