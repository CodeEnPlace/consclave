use super::{identity, message};
use crate::hands::{Job, Registry};
use futures::{StreamExt, TryStreamExt, stream};
use iroh::{
    Endpoint, EndpointId,
    endpoint::{Connection, RecvStream, SendStream, presets},
    protocol::{AcceptError, ProtocolHandler},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, io, path::Path, time::Duration};
use tokio::sync::{mpsc, watch};

pub(super) const ALPN: &[u8] = b"clave-hand/1";
const HEARTBEAT: Duration = Duration::from_secs(5);
type Peers = BTreeMap<String, (u64, String)>;

#[derive(Debug, Serialize, Deserialize)]
enum Frame {
    Hello {
        user: String,
        host: String,
        path: String,
    },
    Peers(Peers),
    Run {
        id: u64,
        timeout: u64,
        command: String,
    },
    Output {
        id: u64,
        delta: String,
    },
    Finish {
        id: u64,
        status: String,
        code: Option<i32>,
    },
}

async fn write(tx: &mut SendStream, f: Frame) -> Result<(), String> {
    let bytes = serde_json::to_vec(&f).map_err(message)?;
    let size = u32::try_from(bytes.len()).map_err(message)?;
    tx.write_all(&size.to_be_bytes()).await.map_err(message)?;
    tx.write_all(&bytes).await.map_err(message)
}
async fn read(rx: &mut RecvStream) -> Result<Frame, String> {
    let mut size = [0; 4];
    rx.read_exact(&mut size).await.map_err(message)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > 16 * 1024 * 1024 {
        return Err("oversized hand frame".into());
    }
    let mut bytes = vec![0; size];
    rx.read_exact(&mut bytes).await.map_err(message)?;
    serde_json::from_slice(&bytes).map_err(message)
}

#[derive(Clone)]
pub(super) struct Protocol {
    registry: Registry,
    peers: watch::Sender<Peers>,
}
impl std::fmt::Debug for Protocol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HandProtocol")
    }
}
impl Protocol {
    pub(super) fn new(registry: Registry) -> Self {
        Self {
            registry,
            peers: watch::channel(Peers::new()).0,
        }
    }
    async fn serve(&self, conn: Connection) -> Result<(), String> {
        let id = conn.remote_id().to_string();
        let (mut tx, mut rx, hello) = tokio::time::timeout(super::IO_TIMEOUT, async {
            let (tx, mut rx) = conn.accept_bi().await.map_err(message)?;
            let hello = read(&mut rx).await?;
            Ok::<_, String>((tx, rx, hello))
        })
        .await
        .map_err(message)??;
        let Frame::Hello { user, host, path } = hello else {
            return Err("expected hand registration".into());
        };
        let (jobs, mut commands) = mpsc::unbounded_channel::<Job>();
        let token = self
            .registry
            .register(id.clone(), format!("{user}@{host}:{path}"), jobs);
        self.peers.send_modify(|p| {
            if p.get(&id).is_none_or(|(current, _)| *current < token) {
                p.insert(id.clone(), (token, host));
            }
        });
        let _lease = Lease(self, &id, token);
        let mut snapshots = self.peers.subscribe();
        let writer = async {
            loop {
                let peers = snapshots.borrow_and_update().clone();
                if peers.get(&id).map(|e| e.0) != Some(token) {
                    return Err("hand replaced".into());
                }
                write(&mut tx, Frame::Peers(peers)).await?;
                loop {
                    tokio::select! {
                        _ = snapshots.changed() => break,
                        job = commands.recv() => {
                            let job = job.ok_or("hand replaced")?;
                            write(&mut tx, Frame::Run { id: job.id, timeout: job.timeout, command: job.command }).await?;
                        }
                    }
                }
            }
        };
        let reader = async {
            loop {
                match tokio::time::timeout(HEARTBEAT * 3, read(&mut rx))
                    .await
                    .map_err(|_| "hand heartbeat expired")??
                {
                    Frame::Hello { user, host, path } => {
                        self.registry
                            .update(&id, token, format!("{user}@{host}:{path}"));
                        self.peers.send_if_modified(|p| {
                            if let Some((n, h)) = p.get_mut(&id)
                                && *n == token
                                && *h != host
                            {
                                *h = host;
                                true
                            } else {
                                false
                            }
                        });
                    }
                    Frame::Output { id: job, delta } => {
                        self.registry.progress(&id, token, job, &delta)
                    }
                    Frame::Finish {
                        id: job,
                        status,
                        code,
                    } if matches!(
                        (status.as_str(), code),
                        ("exited", Some(_)) | ("error" | "timeout", None)
                    ) =>
                    {
                        self.registry.finish(&id, token, job, &status, code)
                    }
                    _ => return Err("unexpected hand frame".into()),
                }
            }
        };
        tokio::select! {result=writer=>result,result=reader=>result}
    }
}
struct Lease<'a>(&'a Protocol, &'a str, u64);
impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.0.registry.disconnect(self.1, self.2);
        self.0.peers.send_if_modified(|p| {
            if p.get(self.1).map(|e| e.0) == Some(self.2) {
                p.remove(self.1);
                true
            } else {
                false
            }
        });
    }
}
impl ProtocolHandler for Protocol {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        self.serve(conn)
            .await
            .map_err(|s| AcceptError::from_err(io::Error::other(s)))
    }
}

fn metadata(host: Option<&str>) -> Result<(String, String, String), String> {
    let host = match host {
        Some(h) => h.to_owned(),
        None => command_output("hostname", &["-f"]).or_else(|_| command_output("hostname", &[]))?,
    };
    Ok((
        command_output("id", &["-un"])?,
        host,
        std::env::current_dir()
            .map_err(message)?
            .display()
            .to_string(),
    ))
}
fn command_output(program: &str, args: &[&str]) -> Result<String, String> {
    let out = std::process::Command::new(program)
        .args(args)
        .output()
        .map_err(message)?;
    if !out.status.success() {
        return Err(format!("{program} failed"));
    }
    Ok(String::from_utf8(out.stdout)
        .map_err(message)?
        .trim()
        .to_owned())
}
async fn execute(
    allowed: &[String],
    mut queue: mpsc::UnboundedReceiver<(u64, u64, String)>,
    out: &mpsc::UnboundedSender<Frame>,
) -> Result<(), String> {
    // Dropping this session drops every runner and its process-group guard.
    stream::poll_fn(|cx| queue.poll_recv(cx))
        .map(Ok)
        .try_for_each_concurrent(None, |(id, timeout, command)| async move {
            let result = crate::hand_runner::run(allowed, &command, timeout, |delta| {
                out.send(Frame::Output {
                    id,
                    delta: delta.to_owned(),
                })
                .map_err(message)
            })
            .await;
            let (status, code) = match result {
                Ok(Some(code)) => ("exited", Some(code)),
                Ok(None) => ("timeout", None),
                Err(reason) => {
                    out.send(Frame::Output { id, delta: reason })
                        .map_err(message)?;
                    ("error", None)
                }
            };
            out.send(Frame::Finish {
                id,
                status: status.into(),
                code,
            })
            .map_err(message)?;
            Ok(())
        })
        .await
}

async fn session(
    endpoint: &Endpoint,
    core: EndpointId,
    hostname: Option<&str>,
    allowed: &[String],
) -> Result<(), String> {
    let conn = endpoint
        .connect(identity::address(core), ALPN)
        .await
        .map_err(message)?;
    let (mut tx, mut rx) = conn.open_bi().await.map_err(message)?;
    let (out, mut replies) = mpsc::unbounded_channel::<Frame>();
    let (jobs, queue) = mpsc::unbounded_channel();
    let (peers, mut roster) = watch::channel(Peers::new());
    let observe = async {
        loop {
            let (user, host, path) = metadata(hostname)?;
            out.send(Frame::Hello { user, host, path })
                .map_err(message)?;
            tokio::time::sleep(HEARTBEAT).await;
        }
    };
    let receive = async {
        loop {
            match read(&mut rx).await? {
                Frame::Run {
                    id,
                    timeout,
                    command,
                } => jobs.send((id, timeout, command)).map_err(message)?,
                Frame::Peers(p) => {
                    peers.send_replace(p);
                }
                _ => return Err("unexpected core frame".into()),
            }
        }
    };
    let checks = async {
        let mut previous = Peers::new();
        loop {
            roster.changed().await.map_err(message)?;
            let current = roster.borrow_and_update().clone();
            for (id, entry) in &current {
                if id != &endpoint.id().to_string() && previous.get(id) != Some(entry) {
                    let result = crate::hand_runner::ping(&entry.1).await;
                    eprintln!(
                        "hostname check observer={} target={} hostname={:?} result={:?}",
                        endpoint.id(),
                        id,
                        entry.1,
                        result
                    );
                }
            }
            previous = current;
        }
    };
    let send = async {
        while let Some(frame) = replies.recv().await {
            write(&mut tx, frame).await?;
        }
        Ok(())
    };
    tokio::select! {r=observe=>r,r=receive=>r,r=execute(allowed, queue, &out)=>r,r=send=>r,r=checks=>r}
}

// r[impl hands.registration] r[impl hands.hostname]
pub(crate) async fn run(
    peer: &str,
    hostname: Option<String>,
    allowed: Vec<String>,
    key: &Path,
) -> Result<(), String> {
    let core = peer.parse::<EndpointId>().map_err(message)?;
    let endpoint = Endpoint::builder(presets::N0)
        .secret_key(identity::key(key).map_err(message)?)
        .bind()
        .await
        .map_err(message)?;
    println!("{}", endpoint.id());
    let reconnect = async {
        loop {
            if let Err(reason) = session(&endpoint, core, hostname.as_deref(), &allowed).await {
                eprintln!("hand connection: {reason}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    };
    tokio::select! {()=reconnect=>{},_=tokio::signal::ctrl_c()=>{}}
    endpoint.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    // r[verify hands.disconnect]
    #[tokio::test]
    async fn cancelling_a_session_terminates_all_running_process_groups() {
        let command = "sleep 60 & echo $$ $!; wait";
        let allowed = [command.to_owned()];
        let (jobs, queue) = mpsc::unbounded_channel();
        let (out, mut frames) = mpsc::unbounded_channel();
        for id in 1..=2 {
            jobs.send((id, 60, command.to_owned())).unwrap();
        }
        let mut pids = BTreeMap::new();
        {
            let runners = execute(&allowed, queue, &out);
            let started = async {
                let mut lines = BTreeMap::<u64, String>::new();
                while pids.len() < 2 {
                    let Some(Frame::Output { id, delta }) = frames.recv().await else {
                        panic!("expected output from running Bash")
                    };
                    let line = lines.entry(id).or_default();
                    line.push_str(&delta);
                    if let Some((shell, child)) =
                        line.strip_suffix('\n').and_then(|s| s.split_once(' '))
                    {
                        pids.insert(
                            id,
                            [shell.parse::<i32>().unwrap(), child.parse::<i32>().unwrap()],
                        );
                    }
                }
            };
            tokio::select! {
                result = runners => panic!("session ended early: {result:?}"),
                result = tokio::time::timeout(Duration::from_secs(5), started) => result.unwrap(),
            }
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            for &pid in pids.values().flatten() {
                assert!(pid > 0);
                loop {
                    // Signal zero probes the shell or its child without changing their state.
                    if unsafe { libc::kill(pid, 0) } == -1
                        && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            }
        })
        .await
        .unwrap();
    }

    // r[verify hands.registration]
    #[test]
    fn wire_preserves_metadata_and_stream_chunk_boundaries() {
        for frame in [
            Frame::Hello {
                user: "user".into(),
                host: "host.test".into(),
                path: "/a b".into(),
            },
            Frame::Output {
                id: 7,
                delta: "\n\0東京".into(),
            },
        ] {
            let bytes = serde_json::to_vec(&frame).unwrap();
            let decoded: Frame = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(serde_json::to_vec(&decoded).unwrap(), bytes);
        }
    }
}
