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

pub const ALPN: &[u8] = b"clave-kernel/2";
pub const BLOB_ALPN: &[u8] = b"clave-kernel/1";
const LIMIT: usize = 64 * 1024 * 1024;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Eval = 0,
    Watch = 1,
    BlobGet = 5,
    BlobPut = 6,
    Query = 8,
}
impl Op {
    fn blob(self) -> bool {
        matches!(self, Self::BlobGet | Self::BlobPut)
    }
}
impl TryFrom<u8> for Op {
    type Error = String;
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
pub fn message(e: impl Display) -> String {
    e.to_string()
}

/// Keeps partial lines when a read is cancelled to handle an advisory ping.
#[derive(Debug)]
pub struct Control {
    reader: BufReader<RecvStream>,
    pending: Vec<u8>,
}
impl Control {
    fn new(rx: RecvStream) -> Self {
        Self {
            reader: BufReader::new(rx),
            pending: Vec::new(),
        }
    }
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
            if len > LIMIT - self.pending.len() {
                return Err("control form exceeds 64 MiB".into());
            }
            self.pending.extend_from_slice(&chunk[..len]);
            self.reader.consume(len + usize::from(end.is_some()));
            if end.is_some() {
                return Ok(Some(std::mem::take(&mut self.pending)));
            }
        }
    }
}
pub async fn ping_control(control: &mut Control) -> Result<bool, String> {
    match control.line().await? {
        None => Ok(false),
        Some(line) if decode(&line)? == Value::sym("ping") => Ok(true),
        _ => Err("expected ping".into()),
    }
}
fn decode(bytes: &[u8]) -> Result<Value, String> {
    read(std::str::from_utf8(bytes).map_err(message)?).map_err(message)
}
async fn line(tx: &mut SendStream, form: &Value) -> Result<(), String> {
    let text = print(form);
    if text.len() > LIMIT {
        return Err("control form exceeds 64 MiB".into());
    }
    tx.write_all(text.as_bytes()).await.map_err(message)?;
    tx.write_all(b"\n").await.map_err(message)
}

#[derive(Debug)]
pub struct Request {
    pub connection: Connection,
    pub op: Op,
    pub body: Vec<u8>,
    pub control: Option<Control>,
    pub upload: Option<RecvStream>,
    pub reply: SendStream,
}
impl Request {
    pub async fn finish(&mut self, result: Result<Vec<u8>, String>) -> Result<(), String> {
        if self.op.blob() {
            blob_finish(&mut self.reply, result).await
        } else {
            finish(&mut self.reply, result).await
        }
    }
}
#[derive(Debug, Clone)]
pub struct Protocol(pub mpsc::Sender<Request>);
impl ProtocolHandler for Protocol {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        accept_streams(conn, self.0.clone()).await;
        Ok(())
    }
}
#[derive(Debug, Clone)]
pub struct BlobProtocol(pub mpsc::Sender<Request>);
impl ProtocolHandler for BlobProtocol {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        serve_streams(conn, self.0.clone(), true).await;
        Ok(())
    }
}
pub async fn accept_streams(conn: Connection, queue: mpsc::Sender<Request>) {
    serve_streams(conn, queue, false).await;
}
async fn serve_streams(conn: Connection, queue: mpsc::Sender<Request>, blob_only: bool) {
    let mut streams = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            stream=conn.accept_bi(), if streams.len()<64=>{
                let Ok((reply,recv))=stream else{break};
                streams.spawn(receive_request(conn.clone(),queue.clone(),reply,recv,blob_only));
            }
            Some(_)=streams.join_next(), if !streams.is_empty()=>{}
        }
    }
}
async fn receive_request(
    connection: Connection,
    queue: mpsc::Sender<Request>,
    mut reply: SendStream,
    mut recv: RecvStream,
    blob_only: bool,
) {
    let mut binary = blob_only;
    let input = tokio::time::timeout(Duration::from_secs(30), async {
        let mut code = [0];
        recv.read_exact(&mut code).await.map_err(message)?;
        let op = Op::try_from(code[0])?;
        if blob_only && !op.blob() {
            return Err("control operations require clave-kernel/2".into());
        }
        binary = op.blob();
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
                    body,
                    control,
                    upload,
                    reply,
                })
                .await;
        }
        Err(e) if binary => {
            let _ = blob_finish(&mut reply, Err(e)).await;
        }
        Err(e) => {
            let _ = finish(&mut reply, Err(e)).await;
        }
    }
}
pub async fn connect(
    endpoint: &Endpoint,
    addr: impl Into<EndpointAddr>,
) -> Result<Connection, String> {
    endpoint.connect(addr.into(), ALPN).await.map_err(message)
}
pub enum Reply {
    Control(Control),
    Blob(RecvStream),
}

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
        Ok(Reply::Control(Control::new(rx)))
    }
}
pub(crate) async fn invocation(
    conn: &Connection,
    query: bool,
    body: &[u8],
) -> Result<(SendStream, Reply), String> {
    let (mut tx, rx) = conn.open_bi().await.map_err(message)?;
    let op = if query { Op::Query } else { Op::Eval };
    tx.write_all(&[op as u8]).await.map_err(message)?;
    line(&mut tx, &decode(body)?).await?;
    Ok((tx, Reply::Control(Control::new(rx))))
}
pub enum Frame {
    Sample(Vec<u8>),
    Done(Vec<u8>),
}
pub async fn frame(reply: &mut Reply) -> Result<Frame, String> {
    let control = match reply {
        Reply::Control(control) => control,
        Reply::Blob(rx) => return blob_frame(rx).await,
    };
    let bytes = control
        .line()
        .await?
        .ok_or("stream closed before a terminal reply")?;
    let Value::List(fields) = decode(&bytes)? else {
        return Err("expected a reply list".into());
    };
    if fields.len() != 2 {
        return Err("expected a reply tag and value".into());
    }
    match (&fields[0], &fields[1]) {
        (Value::Symbol(tag), v) if tag == "volatile" => Ok(Frame::Sample(print(v).into_bytes())),
        (Value::Symbol(tag), v) if tag == "final" => Ok(Frame::Done(print(v).into_bytes())),
        (Value::Symbol(tag), Value::String(reason)) if tag == "error" => Err(reason.clone()),
        _ => Err("invalid reply form".into()),
    }
}
pub async fn sample(tx: &mut SendStream, data: &[u8]) -> Result<(), String> {
    line(tx, &Value::list([Value::sym("volatile"), decode(data)?])).await
}
pub async fn finish(tx: &mut SendStream, result: Result<Vec<u8>, String>) -> Result<(), String> {
    let response = match result.and_then(|bytes| decode(&bytes)) {
        Ok(v) => Value::list([Value::sym("final"), v]),
        Err(reason) => Value::list([Value::sym("error"), Value::String(reason)]),
    };
    line(tx, &response).await?;
    tx.finish().map_err(message)
}
pub(crate) async fn blob_frame(rx: &mut RecvStream) -> Result<Frame, String> {
    let mut head = [0; 5];
    rx.read_exact(&mut head).await.map_err(message)?;
    let size = u32::from_be_bytes(head[1..].try_into().unwrap()) as usize;
    if size > LIMIT {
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
async fn write(tx: &mut SendStream, tag: u8, data: &[u8]) -> Result<(), String> {
    if data.len() > LIMIT {
        return Err("reply exceeds frame limit".into());
    }
    tx.write_all(&[tag]).await.map_err(message)?;
    tx.write_all(&(data.len() as u32).to_be_bytes())
        .await
        .map_err(message)?;
    tx.write_all(data).await.map_err(message)
}
pub(crate) async fn blob_sample(tx: &mut SendStream, data: &[u8]) -> Result<(), String> {
    write(tx, 0, data).await
}
async fn blob_finish(tx: &mut SendStream, result: Result<Vec<u8>, String>) -> Result<(), String> {
    match result {
        Ok(bytes) => write(tx, 1, &bytes).await?,
        Err(e) => write(tx, 2, e.as_bytes()).await?,
    }
    tx.finish().map_err(message)
}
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
