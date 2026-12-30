//! Control streams begin with one mode byte. Each subsequent line is one canonical S-expression.
use clave_lang::{Value, print, read};
use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{Connection, RecvStream, SendStream},
    protocol::{AcceptError, ProtocolHandler},
};
use std::{fmt::Display, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::mpsc,
};

// r[impl server.transport]
pub const ALPN: &[u8] = b"clave-kernel/3";
// r[impl blob.transfer]
pub const BLOB_ALPN: &[u8] = b"clave-kernel/1";
// r[impl server.transport]
const INVOCATION: u8 = 0x80;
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
            0 => Ok(Self::Eval),
            1 => Ok(Self::Watch),
            5 => Ok(Self::BlobGet),
            6 => Ok(Self::BlobPut),
            8 => Ok(Self::Query),
            _ => Err("unknown operation".into()),
        }
    }
}
// r[impl server.transport]
pub fn message(e: impl Display) -> String {
    e.to_string()
}

// r[impl server.transport]
/// Keeps partial lines when a read is cancelled to handle an advisory ping.
#[derive(Debug)]
pub struct Control {
    reader: BufReader<RecvStream>,
    pending: Vec<u8>,
}
// r[impl server.transport]
impl Control {
    // r[impl server.transport]
    fn new(rx: RecvStream) -> Self {
        Self {
            reader: BufReader::new(rx),
            pending: Vec::new(),
        }
    }
    // r[impl server.transport]
    async fn line(&mut self) -> Result<Option<Vec<u8>>, String> {
        loop {
            let chunk = self.reader.fill_buf().await.map_err(message)?;
            if chunk.is_empty() {
                if self.pending.is_empty() {
                    return Ok(None);
                }
                return Err("control stream closed mid-form".into());
            }
            let end = chunk.iter().position(|b| *b == b'\n');
            let len = end.unwrap_or(chunk.len());
            if len > FRAME_LIMIT - self.pending.len() {
                return Err(TOO_LARGE.into());
            }
            self.pending.extend_from_slice(&chunk[..len]);
            self.reader.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                return Ok(Some(std::mem::take(&mut self.pending)));
            }
        }
    }
}
// r[impl external.samples]
pub async fn ping_control(control: &mut Control) -> Result<bool, String> {
    match control.line().await? {
        None => Ok(false),
        Some(line) if decode(&line)? == Value::sym("ping") => Ok(true),
        _ => Err("expected ping".into()),
    }
}
// r[impl server.transport]
fn decode(bytes: &[u8]) -> Result<Value, String> {
    read(std::str::from_utf8(bytes).map_err(message)?).map_err(message)
}
// r[impl server.transport]
async fn line(tx: &mut SendStream, form: &Value) -> Result<(), String> {
    write_line(tx, print(form).as_bytes()).await
}
// r[impl server.transport]
pub(crate) async fn write_line(tx: &mut SendStream, text: &[u8]) -> Result<(), String> {
    if text.len() > FRAME_LIMIT {
        return Err(TOO_LARGE.into());
    }
    tx.write_all(text).await.map_err(message)?;
    tx.write_all(b"\n").await.map_err(message)
}

// r[impl wire.reply]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Replies {
    Client,
    External,
    Blob,
}
// r[impl wire.reply]
impl Replies {
    // r[impl wire.reply]
    async fn finish(
        self,
        tx: &mut SendStream,
        result: Result<Vec<u8>, String>,
    ) -> Result<(), String> {
        match self {
            Self::Blob => blob_finish(tx, result).await,
            Self::External => finish(tx, result).await,
            Self::Client => {
                if result.as_ref().is_ok_and(Vec::is_empty) {
                    return tx.finish().map_err(message);
                }
                finish_tagged(tx, "ok", result).await
            }
        }
    }
}

// r[impl server.transport]
#[derive(Debug)]
pub struct Request {
    pub connection: Connection,
    pub op: Op,
    replies: Replies,
    pub body: Vec<u8>,
    pub control: Option<Control>,
    pub upload: Option<RecvStream>,
    pub reply: SendStream,
}
// r[impl server.transport]
impl Request {
    // r[impl wire.reply]
    pub async fn finish(&mut self, result: Result<Vec<u8>, String>) -> Result<(), String> {
        self.replies.finish(&mut self.reply, result).await
    }
    // r[impl external.invocation]
    pub(crate) fn is_invocation(&self) -> bool {
        self.replies == Replies::External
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
// r[impl external.invocation]
pub async fn accept_streams(conn: Connection, queue: mpsc::Sender<Request>) {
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
    let mut replies = if service == Service::Blobs {
        Replies::Blob
    } else {
        Replies::Client
    };
    let input = tokio::time::timeout(Duration::from_secs(30), async {
        let mut code = [0];
        recv.read_exact(&mut code).await.map_err(message)?;
        let code = code[0];
        let external = code & INVOCATION != 0;
        if external && service != Service::Blobs {
            replies = Replies::External;
        }
        let op = Op::try_from(code & !INVOCATION)?;
        if service == Service::Blobs && (external || !op.blob()) {
            return Err("control operations require clave-kernel/3".into());
        }
        if external && !matches!(op, Op::Query | Op::Eval) {
            return Err("invalid external invocation mode".into());
        }
        if op.blob() {
            replies = Replies::Blob;
        }
        if service == Service::Provider && replies == Replies::Client {
            return Err("expected an external invocation".into());
        }
        match op {
            Op::BlobPut => Ok((op, Vec::new(), None, Some(recv))),
            Op::BlobGet => Ok((op, recv.read_to_end(8).await.map_err(message)?, None, None)),
            _ => {
                let mut control = Control::new(recv);
                let body = control.line().await?.ok_or("missing request form")?;
                Ok((op, body, Some(control), None))
            }
        }
    })
    .await
    .map_err(message)
    .and_then(|r| r);
    match input {
        Ok((op, body, control, upload)) => {
            let _ = queue
                .send(Request {
                    connection,
                    op,
                    replies,
                    body,
                    control,
                    upload,
                    reply,
                })
                .await;
        }
        Err(e) => {
            let _ = replies.finish(&mut reply, Err(e)).await;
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
    Client {
        op: Op,
        control: Control,
        buffered: Option<Vec<u8>>,
    },
    External(Control),
    Blob(RecvStream),
}

// r[impl server.transport]
pub async fn request(conn: &Connection, op: Op, body: &[u8]) -> Result<Reply, String> {
    let (mut tx, rx) = conn.open_bi().await.map_err(message)?;
    tx.write_all(&[op as u8]).await.map_err(message)?;
    if op.blob() {
        tx.write_all(body).await.map_err(message)?;
        tx.finish().map_err(message)?;
        Ok(Reply::Blob(rx))
    } else {
        line(&mut tx, &decode(body)?).await?;
        tx.finish().map_err(message)?;
        Ok(Reply::Client {
            op,
            control: Control::new(rx),
            buffered: None,
        })
    }
}
// r[impl external.invocation]
pub(crate) async fn invocation(
    conn: &Connection,
    query: bool,
    body: &[u8],
) -> Result<(SendStream, Reply), String> {
    let (mut tx, rx) = conn.open_bi().await.map_err(message)?;
    let op = if query { Op::Query } else { Op::Eval };
    tx.write_all(&[INVOCATION | op as u8])
        .await
        .map_err(message)?;
    line(&mut tx, &decode(body)?).await?;
    Ok((tx, Reply::External(Control::new(rx))))
}
// r[impl wire.reply]
pub enum Frame {
    Sample(Vec<u8>),
    Done(Vec<u8>),
}
// r[impl wire.reply]
pub async fn frame(reply: &mut Reply) -> Result<Frame, String> {
    let control = match reply {
        Reply::Client {
            op,
            control,
            buffered,
        } => return client_frame(*op, control, buffered).await,
        Reply::External(control) => control,
        Reply::Blob(rx) => return blob_frame(rx).await,
    };
    let bytes = control
        .line()
        .await?
        .ok_or("stream closed before a terminal reply")?;
    tagged_frame(&bytes, "final", true)
}
// r[impl wire.reply]
async fn client_frame(
    op: Op,
    control: &mut Control,
    buffered: &mut Option<Vec<u8>>,
) -> Result<Frame, String> {
    if buffered.is_none() {
        *buffered = control.line().await?;
    }
    let Some(bytes) = buffered.as_ref() else {
        return if op == Op::Watch {
            Ok(Frame::Done(Vec::new()))
        } else {
            Err("stream closed before a value".into())
        };
    };
    if op != Op::Watch {
        if control.line().await?.is_some() {
            return Err("expected one result".into());
        }
        return tagged_frame(&buffered.take().unwrap(), "ok", false);
    }
    let value = decode(bytes)?;
    if let Value::List(fields) = &value
        && fields.len() == 2
        && matches!(&fields[0], Value::Symbol(tag) if tag == "error")
    {
        // A following line makes this form data. Only immediate FIN makes it a fault.
        if let Some(next) = control.line().await? {
            return Ok(Frame::Sample(buffered.replace(next).unwrap()));
        }
        buffered.take();
        return Err(diagnostic(&fields[1]));
    }
    Ok(Frame::Sample(buffered.take().unwrap()))
}
// r[impl wire.reply]
fn diagnostic(payload: &Value) -> String {
    match payload {
        Value::String(reason) => reason.clone(),
        other => print(other),
    }
}
// r[impl wire.reply]
fn tagged_frame(bytes: &[u8], terminal: &str, allow_sample: bool) -> Result<Frame, String> {
    let Value::List(fields) = decode(bytes)? else {
        return Err("expected a reply list".into());
    };
    if fields.len() != 2 {
        return Err("expected a reply tag and value".into());
    }
    match (&fields[0], &fields[1]) {
        (Value::Symbol(tag), v) if allow_sample && tag == "volatile" => {
            Ok(Frame::Sample(print(v).into_bytes()))
        }
        (Value::Symbol(tag), v) if tag == terminal => Ok(Frame::Done(print(v).into_bytes())),
        (Value::Symbol(tag), Value::String(reason)) if tag == "error" => Err(reason.clone()),
        (Value::Symbol(tag), payload) if !allow_sample && tag == "error" => {
            Err(diagnostic(payload))
        }
        _ => Err("invalid reply form".into()),
    }
}
// r[impl external.samples]
pub async fn sample(tx: &mut SendStream, data: &[u8]) -> Result<(), String> {
    line(tx, &Value::list([Value::sym("volatile"), decode(data)?])).await
}
// r[impl external.samples]
pub async fn finish(tx: &mut SendStream, result: Result<Vec<u8>, String>) -> Result<(), String> {
    finish_tagged(tx, "final", result).await
}
// r[impl wire.reply]
async fn finish_tagged(
    tx: &mut SendStream,
    terminal: &str,
    result: Result<Vec<u8>, String>,
) -> Result<(), String> {
    let response = match result.and_then(|bytes| decode(&bytes)) {
        Ok(v) => Value::list([Value::sym(terminal), v]),
        Err(reason) => Value::list([Value::sym("error"), Value::String(reason)]),
    };
    let text = print(&response);
    if text.len() > FRAME_LIMIT {
        line(
            tx,
            &Value::list([Value::sym("error"), Value::String(TOO_LARGE.into())]),
        )
        .await?;
    } else {
        write_line(tx, text.as_bytes()).await?;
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
