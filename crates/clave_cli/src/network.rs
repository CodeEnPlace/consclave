//! One expression per bidirectional QUIC stream. FIN delimits both the request and its status-prefixed reply.
mod identity;

use crate::store::Store;
use iroh::{
    Endpoint, EndpointId,
    endpoint::{Connection, presets},
    protocol::{AcceptError, ProtocolHandler, Router},
};
use std::{
    fmt::Display,
    io::{self, Write},
    process::ExitCode,
    time::Duration,
};
use tokio::{
    sync::{mpsc, oneshot},
    time::timeout,
};

const ALPN: &[u8] = b"clave/1";
const MAX_REQUEST: usize = 16 * 1024 * 1024;
const IO_TIMEOUT: Duration = Duration::from_secs(30);
type Reply = Result<String, String>;

fn message(e: impl Display) -> String {
    e.to_string()
}

#[derive(Debug)]
struct Request {
    source: String,
    reply: oneshot::Sender<Reply>,
    delivered: oneshot::Receiver<()>,
}

#[derive(Debug)]
struct Protocol(mpsc::Sender<Request>);

// r[impl server.transport]
impl ProtocolHandler for Protocol {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let (mut send, mut recv) = timeout(IO_TIMEOUT, connection.accept_bi())
            .await
            .map_err(AcceptError::from_err)??;
        let bytes = timeout(IO_TIMEOUT, recv.read_to_end(MAX_REQUEST))
            .await
            .map_err(AcceptError::from_err)?
            .map_err(AcceptError::from_err)?;
        let (delivered, ack) = oneshot::channel();
        let result = match String::from_utf8(bytes) {
            Ok(source) => {
                let (reply, receiver) = oneshot::channel();
                self.0
                    .send(Request {
                        source,
                        reply,
                        delivered: ack,
                    })
                    .await
                    .map_err(|_| io::Error::other("server stopped"))?;
                receiver.await.map_err(AcceptError::from_err)?
            }
            Err(_) => Err(r#"(error "expected UTF-8 request")"#.to_owned()),
        };
        let (status, text) = match result {
            Ok(value) => (0, value),
            Err(fault) => (1, fault),
        };
        timeout(IO_TIMEOUT, async {
            send.write_all(&[status])
                .await
                .map_err(AcceptError::from_err)?;
            send.write_all(text.as_bytes())
                .await
                .map_err(AcceptError::from_err)?;
            send.finish()?;
            send.stopped().await.map_err(AcceptError::from_err)?;
            Ok::<_, AcceptError>(())
        })
        .await
        .map_err(AcceptError::from_err)??;
        let _ = delivered.send(());
        Ok(())
    }
}

// r[impl server.session] r[impl server.identity] r[impl server.transport]
pub(crate) async fn serve(mut store: Store) -> Result<(), String> {
    store.infer_until_idle().await?;
    let state_path = store.path();
    let secret = identity::key(state_path)
        .map_err(|e| format!("identity key for {}: {e}", state_path.display()))?;
    let endpoint = Endpoint::builder(presets::N0)
        .secret_key(secret)
        .bind()
        .await
        .map_err(message)?;
    let (sender, mut requests) = mpsc::channel(32);
    let router = Router::builder(endpoint)
        .accept(ALPN, Protocol(sender))
        .spawn();
    let endpoint = router.endpoint();
    let _local_hint = identity::publish_local(endpoint)
        .map_err(|err| eprintln!("local address hint: {err}"))
        .ok();
    writeln!(io::stdout().lock(), "{}", endpoint.id()).map_err(message)?;
    io::stdout().flush().map_err(message)?;
    let stop = tokio::signal::ctrl_c();
    tokio::pin!(stop);
    loop {
        let request = tokio::select! {
            request = requests.recv() => match request {
                Some(request) => request,
                None => break,
            },
            result = &mut stop => { result.map_err(message)?; break; }
        };
        let before = store.root().clone();
        let result = store.eval(&request.source).await;
        let _ = request.reply.send(result);
        let drain = if store.is_poisoned() {
            Err("state durability uncertain; server stopped".into())
        } else if !before.same_root(store.root()) {
            store.infer_until_idle().await
        } else {
            Ok(())
        };
        if let Err(reason) = drain {
            let _ = timeout(IO_TIMEOUT, request.delivered).await;
            router.shutdown().await.map_err(message)?;
            return Err(reason);
        }
    }
    router.shutdown().await.map_err(message)
}

// r[impl server.transport]
pub(crate) async fn run(peer: &str, source: &str) -> Result<ExitCode, String> {
    let id: EndpointId = peer.parse().map_err(message)?;
    if source.len() > MAX_REQUEST {
        return Err("expression exceeds 16 MiB request limit".into());
    }
    let endpoint = Endpoint::bind(presets::N0).await.map_err(message)?;
    let output = match exchange(&endpoint, id, source).await {
        Ok(text) => write_line(io::stdout().lock(), &text).map(|()| ExitCode::SUCCESS),
        Err(text) => write_line(io::stderr().lock(), &text).map(|()| ExitCode::FAILURE),
    };
    endpoint.close().await;
    output.map_err(message)
}

fn write_line(mut stream: impl Write, text: &str) -> io::Result<()> {
    writeln!(stream, "{text}")?;
    stream.flush()
}

async fn exchange(endpoint: &Endpoint, id: EndpointId, source: &str) -> Reply {
    let conn = endpoint
        .connect(identity::address(id), ALPN)
        .await
        .map_err(message)?;
    let (mut send, mut recv) = conn.open_bi().await.map_err(message)?;
    send.write_all(source.as_bytes()).await.map_err(message)?;
    send.finish().map_err(message)?;
    let mut status = [0];
    recv.read_exact(&mut status).await.map_err(message)?;
    let body = recv.read_to_end(usize::MAX).await.map_err(message)?;
    let text = String::from_utf8(body).map_err(message)?;
    conn.close(0u32.into(), b"received");
    match status[0] {
        0 => Ok(text),
        1 => Err(text),
        _ => Err("invalid Clave reply status".into()),
    }
}
