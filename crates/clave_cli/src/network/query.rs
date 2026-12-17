//! One read-only subscription per QUIC stream. Each reply line begins with a status byte.
use super::{
    AcceptError, Connection, Endpoint, EndpointId, IO_TIMEOUT, MAX_REQUEST, ProtocolHandler,
    identity, message, presets,
};
use crate::store::{StoreHealth, tagged};
use clave_core::{Scope, eval, print, read};
use futures::{StreamExt, stream::FuturesUnordered};
use iroh::endpoint::{RecvStream, SendStream};
use std::{
    io::{self, Write},
    process::ExitCode,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{mpsc, watch},
    task::JoinSet,
    time::timeout,
};

pub(super) const ALPN: &[u8] = b"clave-query/1";

#[derive(Debug)]
pub(super) struct Subscription {
    source: String,
    results: mpsc::Sender<Result<String, String>>,
}

#[derive(Debug)]
pub(super) struct Protocol(pub(super) mpsc::Sender<Subscription>);

// r[impl server.query]
impl ProtocolHandler for Protocol {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let mut streams = JoinSet::new();
        loop {
            tokio::select! {
                stream = connection.accept_bi() => {
                    let Ok((send, recv)) = stream else { return Ok(()) };
                    streams.spawn(serve_stream(send, recv, self.0.clone()));
                }
                Some(_) = streams.join_next(), if !streams.is_empty() => {}
            }
        }
    }
}

async fn serve_stream(
    mut send: SendStream,
    mut recv: RecvStream,
    queries: mpsc::Sender<Subscription>,
) -> Result<(), String> {
    let bytes = timeout(IO_TIMEOUT, recv.read_to_end(MAX_REQUEST))
        .await
        .map_err(message)?
        .map_err(message)?;
    let source = String::from_utf8(bytes).map_err(message)?;
    let (results, mut frames) = mpsc::channel(1);
    queries
        .send(Subscription { source, results })
        .await
        .map_err(message)?;
    loop {
        let frame = tokio::select! {
            _ = send.stopped() => return Ok(()),
            frame = frames.recv() => frame,
        };
        let Some(frame) = frame else { break };
        let (status, text) = match frame {
            Ok(text) => (0, text),
            Err(text) => (1, text),
        };
        send.write_all(&[status]).await.map_err(message)?;
        send.write_all(text.as_bytes()).await.map_err(message)?;
        send.write_all(b"\n").await.map_err(message)?;
    }
    send.finish().map_err(message)
}

pub(super) async fn serve(
    mut incoming: mpsc::Receiver<Subscription>,
    roots: watch::Receiver<Scope>,
    hands: watch::Receiver<()>,
    health: StoreHealth,
) {
    let mut active = FuturesUnordered::new();
    loop {
        tokio::select! {
            next = incoming.recv() => {
                let Some(s) = next else { return };
                active.push(subscribe(s, roots.clone(), hands.clone(), health.clone()));
            }
            Some(()) = active.next(), if !active.is_empty() => {}
        }
    }
}

async fn subscribe(
    subscription: Subscription,
    mut roots: watch::Receiver<Scope>,
    mut hands: watch::Receiver<()>,
    health: StoreHealth,
) {
    let results = subscription.results;
    let form = match read(&subscription.source) {
        Ok(form) => form,
        Err(e) => {
            let _ = results.send(Err(tagged(e))).await;
            return;
        }
    };
    loop {
        let root = roots.borrow_and_update().clone();
        hands.borrow_and_update();
        let result = tokio::select! {
            _ = results.closed() => return,
            changed = roots.changed() => { if changed.is_err() { return }; continue },
            changed = hands.changed() => { if changed.is_err() { return }; continue },
            result = health.drive(eval::query(root, form.clone())) => result.and_then(|v| v).map(|v| print(&v)).map_err(tagged)
        };
        let failed = result.is_err();
        if results.send(result).await.is_err() || failed {
            return;
        }
        tokio::select! {
            _ = results.closed() => return,
            changed = roots.changed() => if changed.is_err() { return },
            changed = hands.changed() => if changed.is_err() { return },
        }
    }
}

async fn receive(conn: &Connection, source: String) -> Result<(), String> {
    if source.len() > MAX_REQUEST {
        return Err("expression exceeds 16 MiB request limit".into());
    }
    let (mut send, recv) = conn.open_bi().await.map_err(message)?;
    send.write_all(source.as_bytes()).await.map_err(message)?;
    send.finish().map_err(message)?;
    let mut frames = BufReader::new(recv).lines();
    while let Some(frame) = frames.next_line().await.map_err(message)? {
        match frame.as_bytes().first() {
            Some(0) => {
                let mut out = io::stdout().lock();
                writeln!(out, "{}", &frame[1..])
                    .and_then(|_| out.flush())
                    .map_err(message)?;
            }
            Some(1) => return Err(frame[1..].to_owned()),
            _ => return Err("invalid Clave query frame".into()),
        }
    }
    Err("query stream ended".into())
}

pub(crate) async fn run(peer: &str, sources: Vec<String>) -> Result<ExitCode, String> {
    let id: EndpointId = peer.parse().map_err(message)?;
    let endpoint = Endpoint::bind(presets::N0).await.map_err(message)?;
    let conn = endpoint
        .connect(identity::address(id), ALPN)
        .await
        .map_err(message)?;
    let mut streams: FuturesUnordered<_> = sources.into_iter().map(|s| receive(&conn, s)).collect();
    let mut status = ExitCode::SUCCESS;
    let interrupt = tokio::signal::ctrl_c();
    tokio::pin!(interrupt);
    loop {
        tokio::select! {
            _ = &mut interrupt => break,
            result = streams.next() => match result {
                Some(Err(e)) => { eprintln!("{e}"); status = ExitCode::FAILURE; }
                Some(Ok(())) => {}
                None => break,
            }
        }
    }
    drop(streams);
    conn.close(0u32.into(), b"query complete");
    endpoint.close().await;
    Ok(status)
}
