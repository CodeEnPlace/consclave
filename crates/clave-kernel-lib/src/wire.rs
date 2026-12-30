//! Kernel and external messages are self-delimiting Lisp envelopes. Blob streams retain their binary framing.
use clave_lang::{PublicKey, Value, print, read, read_envelope};
use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{Connection, RecvStream, SendStream},
    protocol::{AcceptError, ProtocolHandler},
};
use std::{
    collections::HashMap,
    fmt::Display,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::mpsc,
};

// r[impl server.transport]
pub const ALPN: &[u8] = b"clave-kernel/4";
// r[impl blob.transfer]
pub const BLOB_ALPN: &[u8] = b"clave-kernel/1";
// r[impl server.transport]
pub const EXTERNAL_ALPN: &[u8] = b"clave-external/1";
// r[impl external.handle]
const REGISTER_TIMEOUT: Duration = Duration::from_secs(5);
// r[impl server.transport]
pub const FRAME_LIMIT: usize = 64 * 1024 * 1024;
// r[impl server.transport]
const TOO_LARGE: &str = "control form exceeds 64 MiB";

// r[impl server.transport]
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Eval = 0,
    Watch = 1,
    BlobGet = 5,
    BlobPut = 6,
    Query = 8,
}
// r[impl server.transport]
impl Op {
    // r[impl server.transport]
    fn name(self) -> Result<&'static str, String> {
        match self {
            Op::Eval => Ok("mutation"),
            Op::Query => Ok("query"),
            Op::Watch => Ok("subscription"),
            _ => Err("blob operations require the blob protocol".into()),
        }
    }
    // r[impl blob.transfer]
    fn blob(self) -> bool {
        matches!(self, Self::BlobGet | Self::BlobPut)
    }
}
// r[impl server.transport]
impl TryFrom<u8> for Op {
    // r[impl server.transport]
    type Error = String;
    // r[impl server.transport]
    fn try_from(b: u8) -> Result<Self, String> {
        match b {
            5 => Ok(Self::BlobGet),
            6 => Ok(Self::BlobPut),
            _ => Err("unknown binary blob operation".into()),
        }
    }
}
// r[impl server.transport]
pub fn message(e: impl Display) -> String {
    e.to_string()
}

// r[impl server.transport]
/// Retains lexical state across chunks and cancellation (e.g. a simultaneous advisory ping).
#[derive(Debug)]
pub struct Control {
    reader: BufReader<RecvStream>,
    pending: Vec<u8>,
    boundary: Boundary,
}

// r[impl server.transport]
#[derive(Debug, Default)]
struct Boundary {
    parens: usize,
    quote: Option<u8>,
    escape: bool,
    comment: bool,
}

// r[impl server.transport]
impl Boundary {
    // r[impl server.transport]
    fn scan(&mut self, bytes: &[u8]) -> Result<Option<usize>, String> {
        for (i, &byte) in bytes.iter().enumerate() {
            if self.comment {
                self.comment = !matches!(byte, b'\n' | b'\r');
            } else if let Some(delimiter) = self.quote {
                if self.escape {
                    self.escape = false;
                } else if byte == b'\\' {
                    self.escape = true;
                } else if byte == delimiter {
                    self.quote = None;
                }
            } else {
                match byte {
                    b';' => self.comment = true,
                    b'(' => self.parens += 1,
                    b if self.parens == 0 => {
                        // The Lisp reader checks full UTF-8 and Unicode whitespace once the envelope is complete.
                        if b.is_ascii() && !b.is_ascii_whitespace() {
                            return Err("expected parenthesized control envelope".into());
                        }
                    }
                    b'"' | b'|' => self.quote = Some(byte),
                    b')' => {
                        self.parens -= 1;
                        if self.parens == 0 {
                            return Ok(Some(i + 1));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(None)
    }
}

// r[impl server.transport]
impl Control {
    // r[impl server.transport]
    fn new(rx: RecvStream) -> Self {
        Self {
            reader: BufReader::new(rx),
            pending: Vec::new(),
            boundary: Boundary::default(),
        }
    }

    // r[impl server.transport]
    async fn form(&mut self) -> Result<Option<Value>, String> {
        loop {
            let chunk = self.reader.fill_buf().await.map_err(message)?;
            if chunk.is_empty() {
                if self.boundary.parens != 0 {
                    return Err("control stream closed mid-form".into());
                }
                break;
            }
            let boundary = self.boundary.scan(chunk)?;
            let len = boundary.unwrap_or(chunk.len());
            if len > FRAME_LIMIT - self.pending.len() {
                return Err(TOO_LARGE.into());
            }
            self.pending.extend_from_slice(&chunk[..len]);
            self.reader.consume(len);
            if boundary.is_some() {
                break;
            }
        }
        let value = read_envelope(std::str::from_utf8(&self.pending).map_err(message)?, "ok")
            .map_err(message)?;
        self.pending.clear();
        Ok(value)
    }
}
// r[impl external.samples]
pub async fn ping_control(control: &mut Control) -> Result<bool, String> {
    match control.form().await? {
        None => Ok(false),
        Some(value) if value == Value::list([Value::sym("ping")]) => Ok(true),
        _ => Err("expected (ping)".into()),
    }
}
// r[impl external.samples]
pub async fn ping(tx: &mut SendStream) -> Result<(), String> {
    tx.write_all(b"(ping)").await.map_err(message)
}
// r[impl server.transport]
fn decode(bytes: &[u8]) -> Result<Value, String> {
    read(std::str::from_utf8(bytes).map_err(message)?).map_err(message)
}
// r[impl server.transport]
async fn write_form(tx: &mut SendStream, form: &Value) -> Result<(), String> {
    let text = print(form);
    if text.len() > FRAME_LIMIT {
        return Err(TOO_LARGE.into());
    }
    tx.write_all(text.as_bytes()).await.map_err(message)
}

// r[impl server.transport]
#[derive(Debug)]
pub struct Request {
    pub connection: Connection,
    pub op: Op,
    pub caller: PublicKey,
    pub body: Vec<u8>,
    pub control: Option<Control>,
    pub upload: Option<RecvStream>,
    pub reply: SendStream,
}
// r[impl server.transport]
impl Request {
    // r[impl wire.reply]
    pub async fn finish(&mut self, result: Result<Vec<u8>, String>) -> Result<(), String> {
        if self.op.blob() {
            blob_finish(&mut self.reply, result).await
        } else {
            finish(&mut self.reply, result).await
        }
    }
}
// r[impl server.transport]
#[derive(Debug, Clone)]
pub struct Protocol(pub mpsc::Sender<Request>);
// r[impl server.transport]
impl ProtocolHandler for Protocol {
    // r[impl server.transport]
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        serve_streams(conn, self.0.clone(), Service::Kernel).await;
        Ok(())
    }
}
// r[impl blob.transfer]
#[derive(Debug, Clone)]
pub struct BlobProtocol(pub mpsc::Sender<Request>);
// r[impl blob.transfer]
impl ProtocolHandler for BlobProtocol {
    // r[impl blob.transfer]
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        serve_streams(conn, self.0.clone(), Service::Blobs).await;
        Ok(())
    }
}
// r[impl external.handle]
#[derive(Clone, Default, Debug)]
pub struct ProviderRegistry(Arc<Mutex<HashMap<PublicKey, Connection>>>);
// r[impl external.handle]
impl ProviderRegistry {
    // r[impl external.handle]
    pub fn get(&self, peer: PublicKey) -> Option<Connection> {
        self.0
            .lock()
            .unwrap()
            .get(&peer)
            .filter(|c| c.close_reason().is_none())
            .cloned()
    }
}
// r[impl external.handle]
impl ProtocolHandler for ProviderRegistry {
    // r[impl external.handle]
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let peer = conn.remote_id();
        let registered = tokio::time::timeout(REGISTER_TIMEOUT, async {
            tokio::select! {
                setup = conn.accept_uni() => {
                    let mut request = Control::new(setup.map_err(message)?);
                    let register = request.form().await;
                    let mut reply = conn.open_uni().await.map_err(message)?;
                    if register != Ok(Some(Value::list([Value::sym("register")]))) {
                        finish(&mut reply, Err("expected (register)".into())).await?;
                        let _ = reply.stopped().await;
                        return Ok::<_, String>(false);
                    }
                    // Publication on the separate caller connection must observe the acknowledged route.
                    self.0.lock().unwrap().insert(peer, conn.clone());
                    finish(&mut reply, Ok(b"()".to_vec())).await?;
                    Ok(true)
                }
                incoming = conn.accept_bi() => {
                    // An invocation addressed to a kernel is a service mismatch, never a provider registration.
                    let (mut reply, _request) = incoming.map_err(message)?;
                    finish(&mut reply, Err("kernel is not an external service".into())).await?;
                    let _ = reply.stopped().await;
                    Ok(false)
                }
            }
        })
        .await;
        if matches!(registered, Ok(Ok(true))) {
            conn.closed().await;
        }
        let mut routes = self.0.lock().unwrap();
        if routes
            .get(&peer)
            .is_some_and(|route| route.stable_id() == conn.stable_id())
        {
            routes.remove(&peer);
        }
        Ok(())
    }
}
// r[impl external.handle]
pub async fn register_provider(
    endpoint: &Endpoint,
    addr: impl Into<EndpointAddr>,
) -> Result<Connection, String> {
    tokio::time::timeout(REGISTER_TIMEOUT, async {
        let conn = endpoint
            .connect(addr.into(), EXTERNAL_ALPN)
            .await
            .map_err(message)?;
        let mut setup = conn.open_uni().await.map_err(message)?;
        setup.write_all(b"(register)").await.map_err(message)?;
        setup.finish().map_err(message)?;
        let ack = conn.accept_uni().await.map_err(message)?;
        let mut reply = Reply::Control {
            samples: false,
            reader: Control::new(ack),
        };
        if !matches!(frame(&mut reply).await?, Frame::Done(bytes) if bytes == b"()") {
            return Err("invalid service registration acknowledgement".into());
        }
        Ok(conn)
    })
    .await
    .map_err(message)?
}
// r[impl external.invocation]
/// Serve reverse invocation streams on the authenticated kernel connection returned by `register_provider`.
pub async fn accept_streams(conn: Connection, queue: mpsc::Sender<Request>) {
    if conn.alpn() != EXTERNAL_ALPN {
        conn.close(1u8.into(), b"external protocol required");
        return;
    }
    serve_streams(conn, queue, Service::Provider).await;
}
// r[impl server.transport]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Service {
    Kernel,
    Provider,
    Blobs,
}
// r[impl server.transport]
async fn serve_streams(conn: Connection, queue: mpsc::Sender<Request>, service: Service) {
    let mut streams = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            stream=conn.accept_bi(), if streams.len()<64=>{
                let Ok((reply,recv))=stream else{break};
                streams.spawn(receive_request(conn.clone(),queue.clone(),reply,recv,service));
            }
            Some(_)=streams.join_next(), if !streams.is_empty()=>{}
        }
    }
}
// r[impl server.transport]
async fn receive_request(
    connection: Connection,
    queue: mpsc::Sender<Request>,
    mut reply: SendStream,
    mut recv: RecvStream,
    service: Service,
) {
    let input = tokio::time::timeout(Duration::from_secs(30), async {
        let mut caller = connection.remote_id();
        if service == Service::Blobs {
            let mut code = [0u8];
            recv.read_exact(&mut code).await.map_err(message)?;
            let op = Op::try_from(code[0])?;
            return if op == Op::BlobPut {
                Ok((op, caller, Vec::new(), None, Some(recv)))
            } else {
                Ok((
                    op,
                    caller,
                    recv.read_to_end(8).await.map_err(message)?,
                    None,
                    None,
                ))
            };
        }
        if service == Service::Provider {
            let mut prefix = [0; 32];
            recv.read_exact(&mut prefix).await.map_err(message)?;
            caller = PublicKey::from_bytes(&prefix).map_err(message)?;
        }
        let mut control = Control::new(recv);
        let envelope = control.form().await?.ok_or("missing request envelope")?;
        let (tag, body) = tagged(&envelope).ok_or("expected (operation body)")?;
        let op = match tag {
            "query" => Op::Query,
            "mutation" => Op::Eval,
            "subscription" if service == Service::Kernel => Op::Watch,
            _ => return Err("unknown control operation".into()),
        };
        if service == Service::Provider && !matches!(body, Value::List(_)) {
            return Err("expected external arguments list".into());
        }
        Ok((op, caller, print(body).into_bytes(), Some(control), None))
    })
    .await
    .map_err(message)
    .and_then(|r| r);
    match input {
        Ok((op, caller, body, control, upload)) => {
            let _ = queue
                .send(Request {
                    connection,
                    op,
                    caller,
                    body,
                    control,
                    upload,
                    reply,
                })
                .await;
        }
        Err(e) if service == Service::Blobs => {
            let _ = blob_finish(&mut reply, Err(e)).await;
        }
        Err(e) => {
            let _ = finish(&mut reply, Err(e)).await;
        }
    }
}
// r[impl server.transport]
pub async fn connect(
    endpoint: &Endpoint,
    addr: impl Into<EndpointAddr>,
) -> Result<Connection, String> {
    endpoint.connect(addr.into(), ALPN).await.map_err(message)
}
// r[impl wire.reply]
pub enum Reply {
    Control { samples: bool, reader: Control },
    Blob(RecvStream),
    Ended,
}

// r[impl server.transport]
pub async fn request(conn: &Connection, op: Op, body: &[u8]) -> Result<Reply, String> {
    let expected = if op.blob() { BLOB_ALPN } else { ALPN };
    if conn.alpn() != expected {
        return Err("wrong protocol for operation".into());
    }
    let (mut tx, rx) = conn.open_bi().await.map_err(message)?;
    if op.blob() {
        tx.write_all(&[op as u8]).await.map_err(message)?;
        tx.write_all(body).await.map_err(message)?;
        tx.finish().map_err(message)?;
        Ok(Reply::Blob(rx))
    } else {
        write_form(
            &mut tx,
            &Value::list([Value::sym(op.name()?), decode(body)?]),
        )
        .await?;
        tx.finish().map_err(message)?;
        Ok(Reply::Control {
            samples: op == Op::Watch,
            reader: Control::new(rx),
        })
    }
}
// r[impl external.invocation]
pub async fn invocation(
    conn: &Connection,
    caller: PublicKey,
    query: bool,
    body: &[u8],
) -> Result<(SendStream, Reply), String> {
    if conn.alpn() != EXTERNAL_ALPN {
        return Err("external invocation requires the external protocol".into());
    }
    let (mut tx, rx) = conn.open_bi().await.map_err(message)?;
    let op = if query { Op::Query } else { Op::Eval };
    let args = decode(body)?;
    if !matches!(args, Value::List(_)) {
        return Err("expected external arguments list".into());
    }
    tx.write_all(caller.as_bytes()).await.map_err(message)?;
    write_form(&mut tx, &Value::list([Value::sym(op.name()?), args])).await?;
    Ok((
        tx,
        Reply::Control {
            samples: true,
            reader: Control::new(rx),
        },
    ))
}
// r[impl wire.reply]
pub enum Frame {
    Sample(Vec<u8>),
    Done(Vec<u8>),
}
// r[impl wire.reply]
fn tagged(value: &Value) -> Option<(&str, &Value)> {
    let Value::List(fields) = value else {
        return None;
    };
    if fields.len() != 2 {
        return None;
    }
    let Value::Symbol(tag) = &fields[0] else {
        return None;
    };
    Some((tag.as_str(), &fields[1]))
}
// r[impl wire.reply]
pub async fn frame(reply: &mut Reply) -> Result<Frame, String> {
    let value = match reply {
        Reply::Control { samples, reader } => match reader.form().await {
            Ok(Some(form)) => control_frame(&form, *samples),
            Ok(None) => Err("stream closed before a terminal reply".into()),
            Err(e) => Err(e),
        },
        Reply::Blob(rx) => blob_frame(rx).await,
        Reply::Ended => return Err("reply already ended".into()),
    };
    if !matches!(value, Ok(Frame::Sample(_))) {
        *reply = Reply::Ended;
    }
    value
}
// r[impl wire.reply]
fn control_frame(envelope: &Value, samples: bool) -> Result<Frame, String> {
    match tagged(envelope) {
        Some(("error", Value::String(reason))) => Err(reason.clone()),
        Some(("error", payload)) => Err(print(payload)),
        Some(("ok", event)) => match tagged(event) {
            Some(("final", value)) => Ok(Frame::Done(print(value).into_bytes())),
            Some(("sample", value)) if samples => Ok(Frame::Sample(print(value).into_bytes())),
            _ => Err("invalid success event".into()),
        },
        _ => Err("invalid reply envelope".into()),
    }
}
// r[impl wire.reply]
fn success(event: &str, value: Value) -> Value {
    Value::list([Value::sym("ok"), Value::list([Value::sym(event), value])])
}
// r[impl external.samples]
pub async fn sample(tx: &mut SendStream, data: &[u8]) -> Result<(), String> {
    write_form(tx, &success("sample", decode(data)?)).await
}
// r[impl wire.reply]
// r[impl external.samples]
pub async fn finish(tx: &mut SendStream, result: Result<Vec<u8>, String>) -> Result<(), String> {
    let response = match result.and_then(|bytes| decode(&bytes)) {
        Ok(value) => success("final", value),
        Err(reason) => Value::list([Value::sym("error"), Value::String(reason)]),
    };
    let text = print(&response);
    if text.len() > FRAME_LIMIT {
        write_form(
            tx,
            &Value::list([Value::sym("error"), Value::String(TOO_LARGE.into())]),
        )
        .await?;
    } else {
        tx.write_all(text.as_bytes()).await.map_err(message)?;
    }
    tx.finish().map_err(message)
}
// r[impl blob.transfer]
// r[impl blob.frames]
pub(crate) async fn blob_frame(rx: &mut RecvStream) -> Result<Frame, String> {
    let mut head = [0; 5];
    rx.read_exact(&mut head).await.map_err(message)?;
    let size = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
    if size > FRAME_LIMIT {
        return Err("reply exceeds frame limit".into());
    }
    let mut data = vec![0; size];
    rx.read_exact(&mut data).await.map_err(message)?;
    match head[0] {
        0 => Ok(Frame::Sample(data)),
        1 => Ok(Frame::Done(data)),
        2 => Err(String::from_utf8_lossy(&data).into_owned()),
        _ => Err("unknown reply frame".into()),
    }
}
// r[impl blob.transfer]
// r[impl blob.frames]
async fn write(tx: &mut SendStream, tag: u8, data: &[u8]) -> Result<(), String> {
    if data.len() > FRAME_LIMIT {
        return Err("reply exceeds frame limit".into());
    }
    tx.write_all(&[tag]).await.map_err(message)?;
    tx.write_all(&(data.len() as u32).to_be_bytes())
        .await
        .map_err(message)?;
    tx.write_all(data).await.map_err(message)
}
// r[impl blob.transfer]
pub(crate) async fn blob_sample(tx: &mut SendStream, data: &[u8]) -> Result<(), String> {
    write(tx, 0, data).await
}
// r[impl blob.transfer]
// r[impl blob.frames]
async fn blob_finish(tx: &mut SendStream, result: Result<Vec<u8>, String>) -> Result<(), String> {
    match result {
        Ok(bytes) => write(tx, 1, &bytes).await?,
        Err(e) => write(tx, 2, e.as_bytes()).await?,
    }
    tx.finish().map_err(message)
}
// r[impl wire.reply]
pub async fn once(conn: &Connection, op: Op, body: &[u8]) -> Result<Vec<u8>, String> {
    let mut rx = request(conn, op, body).await?;
    let mut chunks = Vec::new();
    loop {
        match frame(&mut rx).await? {
            Frame::Sample(bytes) if op == Op::BlobGet => chunks.extend(bytes),
            Frame::Sample(_) => {}
            Frame::Done(bytes) => {
                if chunks.is_empty() {
                    return Ok(bytes);
                }
                chunks.extend(bytes);
                return Ok(chunks);
            }
        }
    }
}

// r[impl server.identity]
pub fn address(text: &str) -> Result<EndpointAddr, String> {
    let (id, ip) = text
        .split_once('@')
        .map_or((text, None), |(id, ip)| (id, Some(ip)));
    let addr = EndpointAddr::new(id.parse().map_err(message)?);
    match ip {
        Some(ip) => Ok(addr.with_ip_addr(ip.parse().map_err(message)?)),
        None => Ok(addr),
    }
}

#[cfg(test)]
// r[verify server.transport]
mod tests {
    use super::*;

    // r[verify reader.depth]
    // r[verify wire.reply]
    #[test]
    fn protocol_envelopes_preserve_lisp_payload_depth() {
        assert_eq!(
            read_envelope(" ; trailing )\n\u{2003}", "ok").unwrap(),
            None
        );
        assert!(read_envelope("雪", "ok").is_err());
        for depth in [256, 257] {
            let datum = format!("{}x", "'".repeat(depth));
            for source in [
                format!("(query {datum})"),
                format!("(ok (final {datum}))"),
                format!("(ok (sample {datum}))"),
                format!("(error {datum})"),
            ] {
                assert_eq!(read_envelope(&source, "ok").is_ok(), depth == 256);
            }
        }
    }
}
