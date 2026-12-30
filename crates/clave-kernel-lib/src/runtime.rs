use crate::{
    BlobStore,
    pending::{Call, Sample},
    wire::{self, Frame, message},
};
use clave_lang::{Host, PublicKey, Value, print, read};
use iroh::{Endpoint, endpoint::Connection};
use std::sync::Mutex;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
    fs, io,
    path::PathBuf,
    rc::Rc,
};
use tokio::sync::{mpsc, watch};

// r[impl external.invocation]
pub(crate) struct Runtime {
    pub endpoint: Endpoint,
    pub calls: RefCell<tokio::task::JoinSet<()>>,
    pub local: std::cell::OnceCell<std::rc::Weak<crate::kernel::State>>,
    pub peers: RefCell<HashMap<PublicKey, Connection>>,
    pub changed: watch::Sender<u64>,
    pub blobs: BlobStore,
    pub wasm: std::sync::Arc<crate::wasm::Wasm>,
    pub sources: PathBuf,
}

// r[impl external.invocation]
impl Runtime {
    // r[impl server.query]
    pub fn signal(&self) {
        self.changed.send_modify(|rev| *rev = rev.wrapping_add(1));
    }
    // r[impl external.handle]
    async fn connection(&self, id: PublicKey, alpn: &[u8]) -> Result<Connection, String> {
        if let Some(c) = self.peers.borrow().get(&id)
            && c.close_reason().is_none()
        {
            return Ok(c.clone());
        }
        if id == self.endpoint.id() {
            return Err("self call requires a registered local handler".into());
        }
        self.endpoint.connect(id, alpn).await.map_err(message)
    }
    // r[impl blob.sources]
    pub fn remember(&self, v: &Value, peer: PublicKey) -> Result<(), String> {
        match v {
            Value::Blob(id) => {
                // Keep every known source. A later peer may remain available after the first disconnects.
                let dir = self
                    .sources
                    .join(format!("{:016x}", u64::from_be_bytes(*id)));
                fs::create_dir_all(&dir).map_err(message)?;
                fs::File::create(dir.join(peer.to_string())).map_err(message)?;
            }
            Value::Map(obj) => {
                for (k, v) in &obj.entries {
                    self.remember(k, peer)?;
                    self.remember(v, peer)?;
                }
            }
            Value::List(xs) => {
                for v in xs {
                    self.remember(v, peer)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    // r[impl blob.sources]
    pub async fn blob(&self, id: [u8; 8], requester: PublicKey) -> Result<fs::File, String> {
        let store = self.blobs.clone();
        match tokio::task::spawn_blocking(move || store.verified(id))
            .await
            .map_err(message)?
        {
            Ok(data) => return Ok(data),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(message(e)),
        }
        let dir = self
            .sources
            .join(format!("{:016x}", u64::from_be_bytes(id)));
        let mut last = "no reachable blob source".to_owned();
        for entry in fs::read_dir(dir).map_err(message)? {
            let peer = entry
                .map_err(message)?
                .file_name()
                .to_string_lossy()
                .parse::<PublicKey>()
                .map_err(message)?;
            if peer == self.endpoint.id() || peer == requester {
                continue;
            }
            let result = async {
                let c = self.connection(peer, wire::BLOB_ALPN).await?;
                let file = self.blobs.stage().map_err(message)?;
                crate::blobs::fetch(&c, id, &file).await?;
                let store = self.blobs.clone();
                tokio::task::spawn_blocking(move || {
                    store.install(file, Some(id))?;
                    store.verified(id)
                })
                .await
                .map_err(message)?
                .map_err(message)
            }
            .await;
            match result {
                Ok(data) => {
                    return Ok(data);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }
}

// r[impl external.invocation]
pub(crate) struct Dispatch {
    peer: PublicKey,
    query: bool,
    caller: PublicKey,
    request: String,
    tx: watch::Sender<Sample>,
    pings: mpsc::Receiver<()>,
}

// r[impl server.query]
type QueryCache = Mutex<BTreeMap<(Value, String), Value>>;

// r[impl external.invocation]
pub struct Calls {
    pub dispatch: mpsc::Sender<Dispatch>,
    pub caller: PublicKey,
    pub query_cache: Option<QueryCache>,
    pub wasm: std::sync::Arc<crate::wasm::Wasm>,
}

use clave_lang::Error;

// r[impl external.invocation]
impl Host for Calls {
    // r[impl kernel.initial]
    fn pure_native(&self, name: &str) -> bool {
        clave_lang::stock(name).is_some()
    }

    // r[impl wasm.call]
    fn wasm_call(
        &self,
        id: [u8; 8],
        export: String,
        args: im::Vector<Value>,
    ) -> futures::future::BoxFuture<'_, Result<Value, Error>> {
        Box::pin(self.wasm.call(id, export, args))
    }

    // r[impl external.invocation]
    fn call(&self, external: &Value, args: Vec<Value>) -> Result<Value, Error> {
        let (peer, path) = match external {
            Value::ExternalMutation(k, p) | Value::ExternalQuery(k, p) => (*k, p),
            _ => return Err(Error::TypeMismatch("expected external")),
        };
        let request = print(&Value::list([
            Value::list(path.iter().cloned().map(Value::String)),
            Value::list(args),
        ]));
        let key = (external.clone(), request.clone());
        let mut cache = self.query_cache.as_ref().map(|c| c.lock().unwrap());
        if let Some(value) = cache.as_ref().and_then(|c| c.get(&key)) {
            return Ok(value.clone());
        }
        let (tx, value, pings) = Call::channel();
        let query = matches!(external, Value::ExternalQuery(..));
        let caller = self.caller;
        self.dispatch
            .try_send(Dispatch {
                peer,
                query,
                caller,
                request,
                tx,
                pings,
            })
            .map_err(|e| Error::Host(message(e)))?;
        if let Some(cache) = cache.as_mut() {
            cache.insert(key, value.clone());
        }
        Ok(value)
    }
}
// r[impl external.invocation]
impl Runtime {
    // r[impl external.invocation]
    pub fn dispatch(self: &Rc<Self>, call: Dispatch) -> Result<(), String> {
        let Dispatch {
            peer,
            query,
            caller,
            request,
            tx,
            mut pings,
        } = call;
        let rt = self.clone();
        let mut calls = self.calls.borrow_mut();
        while let Some(ended) = calls.try_join_next() {
            ended.map_err(message)?;
        }
        calls.spawn_local(async move {
            let exchange = async {
                if peer == rt.endpoint.id() {
                    let state = rt
                        .local
                        .get()
                        .and_then(|weak| weak.upgrade())
                        .ok_or_else(|| Error::Host("kernel stopped".into()))?;
                    return state.call(caller, query, &read(&request)?).await;
                }
                // r[impl external.connect-timeout]
                let conn = tokio::time::timeout(
                    std::time::Duration::from_secs(5),
                    rt.connection(peer, wire::ALPN),
                )
                .await
                .map_err(|_| Error::Host("provider connection timeout".into()))?
                .map_err(Error::Host)?;
                let (mut control, mut recv) = wire::invocation(&conn, query, request.as_bytes())
                    .await
                    .map_err(Error::Host)?;
                let send_pings = async move {
                    while pings.recv().await.is_some() {
                        if control.write_all(b"ping\n").await.is_err() {
                            break;
                        }
                    }
                };
                let receive = async {
                    loop {
                        let frame = wire::frame(&mut recv).await.map_err(Error::Host)?;
                        let bytes = match &frame {
                            Frame::Sample(b) | Frame::Done(b) => b,
                        };
                        let v =
                            read(std::str::from_utf8(bytes).map_err(|e| Error::Host(message(e)))?)?;
                        if !v.is_plain() {
                            return Err(Error::TypeMismatch("external returned non-plain data"));
                        }
                        rt.remember(&v, peer).map_err(Error::Host)?;
                        match frame {
                            Frame::Sample(_) => {
                                tx.send_replace(Sample::Preview(v));
                                rt.signal();
                            }
                            Frame::Done(_) => return Ok(v),
                        }
                    }
                };
                tokio::pin!(receive);
                tokio::select! {result=&mut receive=>result,()=send_pings=>receive.await}
            };
            let result = tokio::select! {r=exchange=>r,_=tx.closed(),if query=>return};
            tx.send_replace(Sample::Done(result));
            rt.signal();
        });
        Ok(())
    }
}
