//! A hand accepts external calls through its authenticated connection to the configured kernel.
// r[impl hands.blob]
mod blob_command;
// r[impl hands.bash]
mod command;

use clave_kernel_lib::{
    bind_endpoint_with_relay,
    wire::{self, Op, Request, message},
};
use clave_lang::{Value, print, read};
use iroh::{
    Endpoint, PublicKey,
    endpoint::{Connection, SendStream},
};
use std::path::Path;
use tokio::sync::mpsc;

// r[impl hands.registration]
pub struct Hand {
    service: Endpoint,
    caller: Endpoint,
    blobs: Connection,
    connection: Connection,
    binding: String,
}

// r[impl hands.registration]
// r[impl hands.execution]
impl Hand {
    // r[impl hands.registration]
    pub async fn attach(peer: &str, identity: Option<&Path>) -> Result<Self, String> {
        Self::attach_with_relay(peer, identity, None).await
    }

    // r[impl hands.registration]
    // r[impl server.relay]
    pub async fn attach_with_relay(
        peer: &str,
        identity: Option<&Path>,
        relay_url: Option<&str>,
    ) -> Result<Self, String> {
        let address = wire::address(peer)?;
        let service = bind_endpoint_with_relay(identity, relay_url).await?;
        let caller_key = identity.map(|path| path.with_added_extension("caller"));
        let caller = bind_endpoint_with_relay(caller_key.as_deref(), relay_url).await?;
        if service.id() == caller.id() {
            return Err("hand service and caller identities must be distinct".into());
        }
        let connection = wire::register_provider(&service, address.clone()).await?;
        let control = wire::connect(&caller, address.clone()).await?;
        let blobs = caller
            .connect(address, wire::BLOB_ALPN)
            .await
            .map_err(message)?;
        let suffix: String = std::iter::repeat_with(fastrand::alphanumeric)
            .take(8)
            .collect();
        let binding = format!("hand/{suffix}");
        let registration = format!(
            "(do (let {binding} (clave/external-mutation \"{}\")) 'ok)",
            service.id()
        );
        let ack = wire::once(&control, Op::Eval, registration.as_bytes()).await?;
        if ack != b"ok" {
            return Err("unexpected hand registration reply".into());
        }
        Ok(Self {
            service,
            caller,
            blobs,
            connection,
            binding,
        })
    }
    // r[impl hands.registration]
    pub fn binding(&self) -> &str {
        &self.binding
    }

    // r[impl hands.execution]
    pub async fn serve(self) -> Result<(), String> {
        let (tx, mut incoming) = mpsc::channel(16);
        let accept = tokio::spawn(wire::accept_streams(self.connection, tx));
        let mut replies = tokio::task::JoinSet::new();
        let public_key = self.service.id();
        loop {
            tokio::select! {
                req=incoming.recv(), if replies.len()<32 => match req{
                    Some(req)=>{replies.spawn(reply(req,public_key,self.blobs.clone()));}
                    None=>break
                },
                Some(done)=replies.join_next(),if !replies.is_empty()=>{done.map_err(message)?;}
            }
        }
        replies.shutdown().await;
        accept.await.map_err(message)?;
        self.service.close().await;
        self.caller.close().await;
        Ok(())
    }
}

// r[impl hands.metadata]
// r[impl hands.bash]
// r[impl hands.blob]
async fn reply(req: Request, public_key: PublicKey, blobs: Connection) {
    let mut response = Reply::new(req.reply);
    let result = dispatch(
        req.op,
        &req.body,
        public_key,
        &blobs,
        req.control,
        &mut response,
    )
    .await;
    let _ = response.finish(result).await;
}

// r[impl hands.metadata]
// r[impl hands.bash]
// r[impl hands.blob]
async fn dispatch(
    op: Op,
    body: &[u8],
    public_key: PublicKey,
    connection: &Connection,
    control: Option<wire::Control>,
    reply: &mut Reply,
) -> Result<Value, String> {
    if op != Op::Eval {
        return Err("hand expects a mutation call".into());
    }
    let Value::List(args) = read(std::str::from_utf8(body).map_err(message)?)? else {
        return Err("expected a hand argument list".into());
    };
    let Some(Value::Symbol(selector)) = args.front() else {
        return Err("expected a hand selector".into());
    };
    match (selector.as_str(), args.len()) {
        ("version", 1) => Ok(Value::num(1.0)),
        ("public-key", 1) => Ok(Value::String(public_key.to_string())),
        ("bash", 2) => command::run(&args[1], control, reply).await,
        ("bash-blob", 2) => blob_command::run(&args[1], connection, reply).await,
        ("version" | "public-key" | "bash" | "bash-blob", _) => {
            Err(format!("invalid arguments for {selector}"))
        }
        _ => Err(format!("unknown hand selector {selector}")),
    }
}

// r[impl hands.bash]
// r[impl hands.blob]
/// A response can publish provisional values before consuming the stream with its terminal result.
pub struct Reply(SendStream);
// r[impl hands.bash]
// r[impl hands.blob]
impl Reply {
    // r[impl hands.bash]
    // r[impl hands.blob]
    pub fn new(stream: SendStream) -> Self {
        Self(stream)
    }
    // r[impl hands.bash]
    pub async fn sample(&mut self, value: &Value) -> Result<(), String> {
        wire::sample(&mut self.0, &plain(value)?).await
    }
    // r[impl hands.bash]
    // r[impl hands.blob]
    pub async fn finish(mut self, result: Result<Value, String>) -> Result<(), String> {
        wire::finish(&mut self.0, result.and_then(|v| plain(&v))).await
    }
}
// r[impl hands.bash]
// r[impl hands.blob]
fn plain(v: &Value) -> Result<Vec<u8>, String> {
    if !v.is_plain() {
        return Err("hand reply must contain plain data".into());
    }
    Ok(print(v).into_bytes())
}
