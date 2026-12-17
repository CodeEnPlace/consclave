//! Local hand operations. Only the hand operator can configure the permitted Bash source strings.
use std::{
    io,
    net::IpAddr,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::process::ExitStatusExt,
    },
    process::Stdio,
    time::Duration,
};
use tokio::{io::AsyncReadExt, net::UnixStream, process::Command, time};

pub(crate) const MAX_TIMEOUT_SECONDS: u64 = 8 * 60 * 60;

struct Group(i32);

impl Drop for Group {
    fn drop(&mut self) {
        if self.0 != 0 {
            // SAFETY: the child is process-group leader and remains unreaped while this guard is armed.
            unsafe { libc::kill(-self.0, libc::SIGKILL) };
        }
    }
}

fn text(
    buffer: &mut Vec<u8>,
    eof: bool,
    emit: &mut impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    let mut consumed = 0;
    while consumed < buffer.len() {
        match std::str::from_utf8(&buffer[consumed..]) {
            Ok(valid) => {
                emit(valid)?;
                consumed = buffer.len();
            }
            Err(error) => {
                let end = consumed + error.valid_up_to();
                if end > consumed {
                    emit(std::str::from_utf8(&buffer[consumed..end]).unwrap())?;
                }
                consumed = end;
                if let Some(len) = error.error_len() {
                    emit("�")?;
                    consumed += len;
                } else {
                    if eof {
                        emit("�")?;
                        consumed = buffer.len();
                    }
                    break;
                }
            }
        }
    }
    buffer.drain(..consumed);
    Ok(())
}

// r[impl hands.execution] r[impl hands.timeout]
pub async fn run(
    allowed: &[String],
    command: &str,
    timeout: u64,
    mut emit: impl FnMut(&str) -> Result<(), String>,
) -> Result<Option<i32>, String> {
    if !allowed.iter().any(|entry| entry == command) {
        return Err("command not approved on this hand".into());
    }
    if !(1..=MAX_TIMEOUT_SECONDS).contains(&timeout) {
        return Err(format!("timeout must be 1..{MAX_TIMEOUT_SECONDS} seconds"));
    }
    let (reader, writer) = std::os::unix::net::UnixStream::pair().map_err(err)?;
    reader.set_nonblocking(true).map_err(err)?;
    let mut reader = UnixStream::from_std(reader).map_err(err)?;
    let writer = OwnedFd::from(writer);
    let mut child = Command::new("/bin/bash")
        .args(["-c", command])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(writer.try_clone().map_err(err)?)
        .stderr(writer)
        .kill_on_drop(true)
        .spawn()
        .map_err(err)?;
    let mut group = Group(child.id().unwrap() as i32);
    let mut pending = Vec::new();
    let mut bytes = [0u8; 8192];
    let deadline = time::sleep(Duration::from_secs(timeout));
    tokio::pin!(deadline);
    let mut timed_out = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut deadline, if !timed_out => {
                unsafe { libc::kill(-group.0, libc::SIGKILL) };
                timed_out = true;
                // Detached descendants may retain the output socket. Drain only bytes already available.
                let mut queued: libc::c_int = 0;
                // SAFETY: FIONREAD writes one integer, and reader owns a live socket.
                unsafe { libc::ioctl(reader.as_raw_fd(), libc::FIONREAD, &mut queued) };
                let mut remaining = queued.max(0) as usize;
                while remaining > 0 {
                    let size = remaining.min(bytes.len());
                    let Ok(n) = reader.try_read(&mut bytes[..size]) else { break };
                    remaining -= n;
                    if n == 0 { break }
                    pending.extend_from_slice(&bytes[..n]);
                    text(&mut pending, false, &mut emit)?;
                }
                break;
            }
            count = reader.read(&mut bytes) => {
                let n = count.map_err(err)?;
                if n == 0 { break }
                pending.extend_from_slice(&bytes[..n]);
                text(&mut pending, false, &mut emit)?;
            }
        }
    }
    text(&mut pending, true, &mut emit)?;
    let status = tokio::select! {
        biased;
        _ = &mut deadline, if !timed_out => {
            unsafe { libc::kill(-group.0, libc::SIGKILL) };
            timed_out = true;
            child.wait().await.map_err(err)?
        }
        status = child.wait() => status.map_err(err)?,
    };
    group.0 = 0;
    Ok((!timed_out).then(|| {
        status
            .code()
            .unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
    }))
}

fn err(e: io::Error) -> String {
    e.to_string()
}

fn public(ip: IpAddr) -> bool {
    ip.is_global()
        && !ip.is_multicast()
        && match ip {
            IpAddr::V4(_) => true,
            IpAddr::V6(ip) => ip.segments()[0] >> 13 == 1 && ip.segments()[0] != 0x2002,
        }
}

// r[impl hands.hostname]
pub async fn ping(hostname: &str) -> Result<(), String> {
    let host = hostname.strip_suffix('.').unwrap_or(hostname);
    if host.len() > 253
        || !host.contains('.')
        || host.parse::<IpAddr>().is_ok()
        || !host.split('.').all(|s| {
            !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return Err("invalid public hostname".into());
    }
    time::timeout(Duration::from_secs(5), async {
        let addrs: Vec<_> = tokio::net::lookup_host((format!("{host}."), 0))
            .await
            .map_err(err)?
            .map(|a| a.ip())
            .collect();
        if addrs.is_empty() || !addrs.iter().copied().all(public) {
            return Err("hostname lacks exclusively public addresses".into());
        }
        let ip = addrs.iter().find(|a| a.is_ipv4()).unwrap_or(&addrs[0]);
        let mut command = if cfg!(target_os = "macos") && ip.is_ipv6() {
            Command::new("ping6")
        } else {
            Command::new("ping")
        };
        let status = command
            .args(["-n", "-c", "1", &ip.to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status()
            .await
            .map_err(err)?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("ping {ip} returned {status}"))
        }
    })
    .await
    .map_err(|_| "peer hostname check timed out".to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify hands.hostname]
    #[tokio::test]
    async fn limits_hostname_targets() {
        for host in ["localhost", "8.8.8.8", "-flag.org", "bad/name.org"] {
            assert!(ping(host).await.is_err());
        }
        for addr in [
            "127.0.0.1",
            "10.1.2.3",
            "169.254.169.254",
            "100.64.0.1",
            "224.0.0.1",
            "::1",
            "::ffff:7f00:1",
            "fc00::1",
            "2002:7f00:1::1",
        ] {
            assert!(!public(addr.parse().unwrap()), "{addr}");
        }
        assert!(public("8.8.8.8".parse().unwrap()));
    }

    // r[verify hands.execution] r[verify hands.timeout]
    #[tokio::test]
    async fn exact_source_merged_stream_and_timeout() {
        let source = "printf A; printf B >&2; exit 7";
        assert!(
            run(&[source.into()], source, 28_801, |_| Ok(()))
                .await
                .unwrap_err()
                .contains("28800")
        );
        let mut seen = String::new();
        assert_eq!(
            run(&[source.into()], source, 2, |s| {
                seen.push_str(s);
                Ok(())
            })
            .await
            .unwrap(),
            Some(7)
        );
        assert_eq!(seen, "AB");
        assert!(
            run(&[source.into()], "printf A", 2, |_| Ok(()))
                .await
                .is_err()
        );
        let source = "printf prefix; sleep 10";
        seen.clear();
        assert_eq!(
            run(&[source.into()], source, 1, |s| {
                seen.push_str(s);
                Ok(())
            })
            .await
            .unwrap(),
            None
        );
        assert_eq!(seen, "prefix");
    }
}
