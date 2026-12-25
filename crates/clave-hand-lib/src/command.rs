//! Command selector for a dedicated hand. The command string is interpreted by `bash -c`.
use super::Reply;
use clave_kernel_lib::wire::{self, Control, message};
use clave_lang::Value;
use std::{
    os::{fd::OwnedFd, unix::process::ExitStatusExt},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    net::UnixStream,
    process::{Child, Command},
    sync::watch,
    time::Instant,
};

// r[impl hands.bash]
fn result(output: &str, code: Option<i32>) -> Value {
    let mut map = clave_lang::Object::default();
    map.entries.extend([
        (Value::sym("output"), Value::String(output.into())),
        (
            Value::sym("exit-code"),
            code.map_or_else(|| Value::list([]), |c| Value::num(c.into())),
        ),
    ]);
    Value::Map(map)
}

// r[impl hands.bash]
// r[impl hands.timeout]
pub(super) fn parameters(args: &Value) -> Result<(&str, Instant), String> {
    let Value::List(fields) = args else {
        return Err("bash expects (timeout-seconds command-string)".into());
    };
    let (Some(Value::Number(seconds)), Some(Value::String(source))) =
        (fields.front(), fields.get(1))
    else {
        return Err("bash expects (timeout-seconds command-string)".into());
    };
    if fields.len() != 2 {
        return Err("bash expects exactly two command parameters".into());
    }
    let duration = Duration::try_from_secs_f64(seconds.0).map_err(message)?;
    if duration.is_zero() {
        return Err("timeout must be positive".into());
    }
    let deadline = Instant::now()
        .checked_add(duration)
        .ok_or("timeout exceeds clock range")?;
    Ok((source, deadline))
}

// r[impl hands.execution]
pub(super) fn shell(source: &str) -> Command {
    let mut command = Command::new("bash");
    command.arg("-c").arg(source).stdin(Stdio::null());
    command
}

// r[impl hands.execution]
// r[impl hands.bash]
pub(super) async fn run(
    args: &Value,
    control: Option<Control>,
    reply: &mut Reply,
) -> Result<Value, String> {
    let (source, deadline) = parameters(args)?;
    let (reader, writer) = std::os::unix::net::UnixStream::pair().map_err(message)?;
    reader.set_nonblocking(true).map_err(message)?;
    let reader = UnixStream::from_std(reader).map_err(message)?;
    let writer = OwnedFd::from(writer);
    let child = shell(source)
        .stdout(writer.try_clone().map_err(message)?)
        .stderr(writer)
        .kill_on_drop(true)
        .spawn()
        .map_err(message)?;
    let (tx, rx) = watch::channel(String::new());

    // Monitoring runs independently of QUIC flow control: a slow reader cannot suspend the child deadline.
    let (outcome, sent) = tokio::join!(
        monitor(child, reader, deadline, tx),
        samples(rx, control, reply)
    );
    sent?;
    outcome
}

// r[impl hands.timeout]
// r[impl hands.bash]
async fn monitor(
    mut child: Child,
    mut reader: UnixStream,
    deadline: Instant,
    tx: watch::Sender<String>,
) -> Result<Value, String> {
    let (cancel, failed) = tokio::sync::oneshot::channel();
    let capture = async {
        let result = capture_output(&mut reader, &tx).await;
        if result.is_err() {
            let _ = cancel.send(());
        }
        result
    };
    let supervise = async {
        let failure = tokio::select! {
            biased;
            _=tokio::time::sleep_until(deadline)=>None,
            _=tx.closed()=>Some("caller disconnected"),
            Ok(())=failed=>Some("output capture failed"),
            status=child.wait()=>{
                let status=status.map_err(message)?;
                return Ok(status.code().unwrap_or_else(||128+status.signal().unwrap_or(0)));
            }
        };
        child.start_kill().map_err(message)?;
        child.wait().await.map_err(message)?;
        match failure {
            Some(reason) => Err(reason.to_owned()),
            None => Ok(124),
        }
    };
    let (captured, status) = tokio::join!(capture, supervise);
    captured?;
    Ok(result(&tx.borrow(), Some(status?)))
}

// r[impl hands.text-output]
async fn capture_output(reader: &mut UnixStream, tx: &watch::Sender<String>) -> Result<(), String> {
    let mut chunk = [0; 8192];
    let mut pending = Vec::new();
    loop {
        let n = reader.read(&mut chunk).await.map_err(message)?;
        pending.extend_from_slice(&chunk[..n]);
        let mut pos = 0;
        let mut decoded = String::new();
        while pos < pending.len() {
            let tail = &pending[pos..];
            match std::str::from_utf8(tail) {
                Ok(s) => {
                    decoded.push_str(s);
                    pos = pending.len();
                }
                Err(e) => {
                    let valid = &tail[..e.valid_up_to()];
                    if !valid.is_empty() {
                        decoded.push_str(std::str::from_utf8(valid).unwrap());
                        pos += valid.len();
                    }
                    if let Some(len) = e.error_len() {
                        decoded.push('\u{fffd}');
                        pos += len;
                    } else if n == 0 {
                        decoded.push('\u{fffd}');
                        pos = pending.len();
                    } else {
                        break;
                    }
                }
            }
        }
        pending.drain(..pos);
        if !decoded.is_empty() {
            tx.send_modify(|out| out.push_str(&decoded));
        }
        if tx.borrow().len() > 64 * 1024 * 1024 {
            return Err("command output exceeds control frame limit".into());
        }
        if n == 0 {
            break;
        }
    }
    Ok(())
}

// r[impl hands.bash]
async fn samples(
    mut rx: watch::Receiver<String>,
    mut control: Option<Control>,
    reply: &mut Reply,
) -> Result<(), String> {
    loop {
        let current = result(&rx.borrow_and_update(), None);
        reply.sample(&current).await?;
        loop {
            tokio::select! {
                changed=rx.changed()=>{
                    if changed.is_err(){return Ok(());}
                    break;
                }
                _=reply.0.stopped()=>return Err("caller disconnected".into()),
                ping=async{wire::ping_control(control.as_mut().unwrap()).await},if control.is_some()=>{
                    if ping?{break;}control=None;
                }
            }
        }
    }
}

// r[verify hands.text-output]
#[tokio::test]
async fn capture_limit_counts_decoded_utf8_bytes() {
    use tokio::io::AsyncWriteExt;

    let limit = 64 * 1024 * 1024;
    let mut accumulated = "x".repeat(limit - 3);
    accumulated.reserve_exact(4);
    let (output, _latest) = watch::channel(accumulated);
    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    writer.write_all(&[0xff]).await.unwrap();
    drop(writer);
    capture_output(&mut reader, &output).await.unwrap();
    assert_eq!(output.borrow().len(), limit);
    assert!(output.borrow().ends_with('�'));

    let (mut reader, mut writer) = UnixStream::pair().unwrap();
    writer.write_all(b"x").await.unwrap();
    drop(writer);
    assert_eq!(
        capture_output(&mut reader, &output).await.unwrap_err(),
        "command output exceeds control frame limit"
    );
}
