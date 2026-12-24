//! One request per authenticated QUIC stream. FIN delimits requests; length-prefixed frames carry replies.
use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{Connection, RecvStream, SendStream},
    protocol::{AcceptError, ProtocolHandler},
};
use std::{fmt::Display, time::Duration};
use tokio::sync::mpsc;

pub const ALPN: &[u8] = b"clave-kernel/1";
const LIMIT: usize = 64 * 1024 * 1024;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Eval = 0,
    Watch = 1,
    AttachQuery = 2,
    AttachMutation = 3,
    Call = 4,
    BlobGet = 5,
    BlobPut = 6,
    CallQuery = 7,
    Query = 8,
}
impl TryFrom<u8> for Op {
    type Error = String;
    fn try_from(b: u8) -> Result<Self, String> {
        [
            Self::Eval,
            Self::Watch,
            Self::AttachQuery,
            Self::AttachMutation,
            Self::Call,
            Self::BlobGet,
            Self::BlobPut,
            Self::CallQuery,
            Self::Query,
        ]
        .get(usize::from(b))
        .copied()
        .ok_or_else(|| "unknown operation".into())
    }
}

pub fn message(e: impl Display) -> String {
    e.to_string()
}

#[derive(Debug)]
pub struct Request {
    pub connection: Connection,
    pub op: Op,
    pub body: Vec<u8>,
    pub upload: Option<RecvStream>,
    pub reply: SendStream,
}

#[derive(Debug, Clone)]
pub struct Protocol(pub mpsc::Sender<Request>);
impl ProtocolHandler for Protocol {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        accept_streams(conn, self.0.clone()).await;
        Ok(())
    }
}

/// Attached providers serve reverse RPCs on the connection they opened to the kernel.
pub async fn accept_streams(conn: Connection, queue: mpsc::Sender<Request>) {
    let mut streams = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            stream=conn.accept_bi(), if streams.len()<64 => {
                let Ok((mut reply,mut recv))=stream else {break};
                let queue=queue.clone();let connection=conn.clone();
                streams.spawn(async move {
                    let input=tokio::time::timeout(Duration::from_secs(30),async {
                        let mut code=[0];recv.read_exact(&mut code).await.map_err(message)?;
                        let op=Op::try_from(code[0])?;
                        if op==Op::BlobPut{return Ok((op,Vec::new(),Some(recv)));}
                        let body=recv.read_to_end(LIMIT).await.map_err(message)?;
                        Ok::<_,String>((op,body,None))
                    }).await.map_err(message).and_then(|r|r);
                    match input {
                        Ok((op,body,upload))=>{let _=queue.send(Request{connection,op,body,upload,reply}).await;}
                        Err(e)=>{let _=finish(&mut reply,Err(e)).await;}
                    }
                });
            }
            Some(_)=streams.join_next(),if !streams.is_empty()=>{}
        }
    }
}

pub async fn connect(
    endpoint: &Endpoint,
    addr: impl Into<EndpointAddr>,
) -> Result<Connection, String> {
    endpoint.connect(addr.into(), ALPN).await.map_err(message)
}
pub async fn request(conn: &Connection, op: Op, body: &[u8]) -> Result<RecvStream, String> {
    if op != Op::BlobPut && body.len() > LIMIT {
        return Err("request exceeds 64 MiB".into());
    }
    let (mut tx, rx) = conn.open_bi().await.map_err(message)?;
    tx.write_all(&[op as u8]).await.map_err(message)?;
    tx.write_all(body).await.map_err(message)?;
    tx.finish().map_err(message)?;
    Ok(rx)
}

pub enum Frame {
    Sample(Vec<u8>),
    Done(Vec<u8>),
}
pub async fn frame(rx: &mut RecvStream) -> Result<Frame, String> {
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
pub async fn sample(tx: &mut SendStream, data: &[u8]) -> Result<(), String> {
    write(tx, 0, data).await
}
pub async fn finish(tx: &mut SendStream, result: Result<Vec<u8>, String>) -> Result<(), String> {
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
