use crate::{
    BlobStore,
    runtime::{Calls, Dispatch, Runtime},
    storage::Storage,
    wire::{self, Op, Request, message},
};
use clave_lang::{
    Authority, Error, Interpreter, Object, PublicKey, Scope, Value, evaluate, force, print, read,
};
use iroh::{Endpoint, EndpointAddr, protocol::Router};
use std::{cell::RefCell, path::Path, rc::Rc, time::Duration};
use tokio::{
    sync::{mpsc, oneshot, watch},
    task::JoinHandle,
};

// r[impl server.session]
pub struct Kernel {
    router: Router,
    stop: oneshot::Sender<()>,
    worker: JoinHandle<Result<(), String>>,
}
// r[impl server.session]
impl Kernel {
    // r[impl kernel.evaluation-stack]
    /// Stack budget for the thread driving the kernel's LocalSet.
    pub const STACK_BYTES: usize = Interpreter::STACK_BYTES;

    // r[impl server.session]
    /// Start inside a Tokio LocalSet. Root publication stays on its owning thread; reads use snapshot workers.
    pub async fn start(endpoint: Endpoint, dir: &Path) -> Result<Self, String> {
        let (storage, root) = Storage::open(dir)?;
        let (rt_tx, _) = watch::channel(0);
        let blobs = BlobStore::open(&dir.join("blobs")).map_err(message)?;
        let runtime = Rc::new(Runtime {
            endpoint: endpoint.clone(),
            peers: Default::default(),
            changed: rt_tx,
            local: Default::default(),
            calls: Default::default(),
            wasm: std::sync::Arc::new(crate::wasm::Wasm::new(blobs.clone())?),
            blobs,
            sources: dir.join("sources"),
        });
        let (queue, incoming) = mpsc::channel(64);
        let router = Router::builder(endpoint)
            .accept(wire::ALPN, wire::Protocol(queue.clone()))
            .accept(wire::BLOB_ALPN, wire::BlobProtocol(queue))
            .spawn();
        let (stop, rx) = oneshot::channel();
        let workers = std::thread::available_parallelism().unwrap_or(std::num::NonZeroUsize::MIN);
        let interpreter = Interpreter::new(root, workers).map_err(message)?;
        let worker = tokio::task::spawn_local(serve(runtime, interpreter, storage, incoming, rx));
        Ok(Self {
            router,
            stop,
            worker,
        })
    }
    // r[impl server.identity]
    pub fn addr(&self) -> EndpointAddr {
        self.router.endpoint().addr()
    }
    // r[impl server.session]
    pub async fn stopped(&mut self) -> Result<(), String> {
        (&mut self.worker).await.map_err(message)?
    }
    // r[impl server.durability]
    pub async fn shutdown(self) -> Result<(), String> {
        let _ = self.stop.send(());
        let result = self.worker.await.map_err(message)?;
        self.router.shutdown().await.map_err(message)?;
        result
    }
}

// r[impl server.session]
pub(crate) struct State {
    rt: Rc<Runtime>,
    interpreter: RefCell<Interpreter>,
    dispatch: mpsc::Sender<Dispatch>,
}
// r[impl server.session]
impl State {
    // r[impl server.session]
    fn scope(&self, peer: PublicKey, inspect: bool) -> Scope {
        Scope {
            globals: self.interpreter.borrow().root().clone(),
            authority: Authority {
                caller: Some(peer),
                ..Default::default()
            },
            inspect,
            host: Some(std::sync::Arc::new(Calls {
                dispatch: self.dispatch.clone(),
                caller: peer,
                wasm: self.rt.wasm.clone(),
                query_cache: inspect.then(Default::default),
            })),
            ..Scope::default()
        }
    }
    // r[impl volatile.publication]
    fn publish(&self, root: Object) {
        if self.interpreter.borrow().root() != &root {
            self.interpreter.borrow_mut().publish(root);
            self.rt.signal();
        }
    }
    // r[impl volatile.publication]
    fn commit(&self, before: &Object, after: Object) -> Result<(), Error> {
        if before != &after {
            if self.interpreter.borrow().root() != before {
                return Err(Error::ConcurrentModification);
            }
            self.publish(after);
        }
        Ok(())
    }

    // r[impl external.invocation]
    pub(crate) async fn call(
        &self,
        peer: PublicKey,
        query: bool,
        request: &Value,
    ) -> Result<Value, Error> {
        let Value::List(fields) = request else {
            return Err(Error::TypeMismatch("expected (path arguments)"));
        };
        let (Some(Value::List(path)), Some(Value::List(args))) = (fields.get(0), fields.get(1))
        else {
            return Err(Error::TypeMismatch("invalid external call"));
        };
        if fields.len() != 2 || path.is_empty() {
            return Err(Error::TypeMismatch("invalid external call"));
        }
        let scope = self.scope(peer, query);
        let mut parts = path.iter();
        let Some(Value::String(first)) = parts.next() else {
            return Err(Error::TypeMismatch("invalid callable path"));
        };
        let mut target = scope
            .lookup(first)
            .ok_or_else(|| Error::UnboundSymbol(first.clone()))?;
        for part in parts {
            let (Value::String(name), Value::Map(object)) = (part, target) else {
                return Err(Error::TypeMismatch("invalid callable path"));
            };
            target = object
                .entries
                .get(&Value::sym(name))
                .ok_or_else(|| Error::UnboundSymbol(name.clone()))?;
        }
        let quote = |v| Value::list([Value::sym("quote"), v]);
        let form = Value::list(
            std::iter::once(quote(target.clone())).chain(args.iter().cloned().map(quote)),
        );
        if query {
            let read = self.interpreter.borrow().read(scope, form, false);
            let result = read.await?;
            if !result.is_plain() {
                return Err(Error::TypeMismatch("external result must be plain"));
            }
            return Ok(result);
        }
        let before = scope.globals.clone();
        let (next, result) = evaluate(scope, &form).await?;
        self.commit(&before, next.globals)?;
        let result = force(result, false).await?;
        if !result.is_plain() {
            return Err(Error::TypeMismatch("external result must be plain"));
        }
        Ok(result)
    }

    // r[impl server.query]
    // r[impl volatile.publication]
    // r[impl wire.plain]
    async fn handle(&self, r: &mut Request) -> Result<Vec<u8>, String> {
        let peer = r.connection.remote_id();
        match r.op {
            Op::BlobPut => Ok(crate::blobs::receive_upload(
                self.rt.blobs.clone(),
                r.upload.take().ok_or("missing upload stream")?,
            )
            .await?
            .to_vec()),
            Op::BlobGet => {
                let file = self
                    .rt
                    .blob(
                        r.body
                            .as_slice()
                            .try_into()
                            .map_err(|_| "expected 8-byte blob id")?,
                        peer,
                    )
                    .await?;
                crate::blobs::send(file, &mut r.reply).await?;
                Ok(Vec::new())
            }
            op => {
                let form = read(std::str::from_utf8(&r.body).map_err(message)?)?;
                self.rt.remember(&form, peer)?;
                if op == Op::Eval {
                    let mut peers = self.rt.peers.borrow_mut();
                    peers.retain(|_, route| route.close_reason().is_none());
                    peers.entry(peer).or_insert_with(|| r.connection.clone());
                }
                if r.is_invocation() {
                    return plain(self.call(peer, op == Op::Query, &form).await?);
                }
                match op {
                    Op::Query => {
                        let read =
                            self.interpreter
                                .borrow()
                                .read(self.scope(peer, true), form, false);
                        tokio::select! {
                            value=read=>plain(value?),
                            _=r.reply.stopped()=>Ok(Vec::new()),
                        }
                    }
                    Op::Watch => {
                        let mut updates = self.rt.changed.subscribe();
                        let mut scope = self.scope(peer, true);
                        let mut previous = None;
                        loop {
                            updates.borrow_and_update();
                            if &scope.globals != self.interpreter.borrow().root() {
                                scope = self.scope(peer, true);
                            }
                            let evaluate_sample =
                                self.interpreter
                                    .borrow()
                                    .read(scope.clone(), form.clone(), true);
                            let value = tokio::select! {
                                v=evaluate_sample=>v?,
                                _=r.reply.stopped()=>return Ok(Vec::new()),
                                change=updates.changed()=>{change.map_err(message)?;continue;}
                            };
                            let data = plain(value)?;
                            if previous.as_ref() != Some(&data) {
                                wire::write_line(&mut r.reply, &data).await?;
                                previous = Some(data);
                            }
                            tokio::select! {_ = r.reply.stopped()=>return Ok(Vec::new()),r=updates.changed()=>r.map_err(message)?}
                        }
                    }
                    Op::Eval => {
                        let scope = self.scope(peer, false);
                        if preview_call(&scope, &form) {
                            let read =
                                self.interpreter
                                    .borrow()
                                    .read(self.scope(peer, true), form, true);
                            return plain(read.await?);
                        }
                        let before = scope.globals.clone();
                        let (next, v) = evaluate(scope, &form).await?;
                        wire_result(&v)?;
                        let registered = registers_peer(&before, &next.globals, peer);
                        // r[impl volatile.binding]
                        self.commit(&before, next.globals)?;
                        if registered {
                            self.rt
                                .peers
                                .borrow_mut()
                                .insert(peer, r.connection.clone());
                        }
                        plain(force(v, false).await?)
                    }
                    _ => unreachable!(),
                }
            }
        }
    }
}

// r[impl peek.observation]
fn preview_call(scope: &Scope, form: &Value) -> bool {
    let Value::List(forms) = form else {
        return false;
    };
    let Some(Value::Symbol(name)) = forms.front() else {
        return false;
    };
    matches!(scope.lookup(name), Some(Value::Native(primitive)) if primitive.name == "peek")
}

// A plain mutation from another connection using the same key must preserve its live provider route.
// r[impl external.handle]
fn registers_peer(before: &Object, after: &Object, peer: PublicKey) -> bool {
    use im::ordmap::DiffItem;
    before
        .entries
        .diff(&after.entries)
        .any(|change| match change {
            DiffItem::Add(_, v) | DiffItem::Update { new: (_, v), .. } => {
                matches!(v,Value::ExternalQuery(key,_)|Value::ExternalMutation(key,_) if *key==peer)
            }
            DiffItem::Remove(..) => false,
        })
}

// Pending calls can be published immediately; their provider can deliver only plain samples.
// r[impl wire.plain]
fn wire_result(v: &Value) -> Result<(), String> {
    match v {
        Value::Volatile(_) => Ok(()),
        Value::List(xs) => xs.iter().try_for_each(wire_result),
        Value::Map(obj) => obj.entries.iter().try_for_each(|(k, v)| {
            wire_result(k)?;
            wire_result(v)
        }),
        v if v.is_plain() => Ok(()),
        _ => Err("only plain values can cross the wire".into()),
    }
}

// r[impl wire.plain]
fn plain(v: Value) -> Result<Vec<u8>, String> {
    if !v.is_plain() {
        return Err("only plain values can cross the wire".into());
    }
    Ok(print(&v).into_bytes())
}

// r[impl server.durability]
async fn serve(
    rt: Rc<Runtime>,
    interpreter: Interpreter,
    storage: Storage,
    mut incoming: mpsc::Receiver<Request>,
    mut stop: oneshot::Receiver<()>,
) -> Result<(), String> {
    let (dispatch, mut dispatches) = mpsc::channel(256);
    let state = Rc::new(State {
        rt: rt.clone(),
        interpreter: RefCell::new(interpreter),
        dispatch,
    });
    rt.local
        .set(Rc::downgrade(&state))
        .map_err(|_| "duplicate kernel runtime")?;
    let mut jobs = tokio::task::JoinSet::new();
    let storage = Rc::new(storage);
    let mut flush: Option<JoinHandle<Result<(), String>>> = None;
    let mut ticks = tokio::time::interval(Duration::from_secs(2));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut saved = None;
    loop {
        tokio::select! {
            _ = &mut stop => break,
            Some(call)=dispatches.recv()=>rt.dispatch(call)?,
            _ = ticks.tick(), if flush.is_none() => {
                let stamp=(*rt.changed.borrow(),Storage::hour().map_err(message)?);
                if saved!=Some(stamp) {
                    let root=state.interpreter.borrow().root().clone();
                    let storage=storage.clone();
                    flush=Some(tokio::task::spawn_local(async move { storage.write(&root).await }));
                    saved=Some(stamp);
                }
            }
            result=async {flush.as_mut().unwrap().await}, if flush.is_some() => {
                flush=None;
                result.map_err(message)??;
            }
            Some(mut request)=incoming.recv(), if jobs.len()<256 => {
                let state=state.clone();
                jobs.spawn_local(async move {
                    let result=state.handle(&mut request).await;
                    let _=request.finish(result).await;
                });
            }
            Some(result)=jobs.join_next(), if !jobs.is_empty()=>{result.map_err(message)?;}
        }
    }
    jobs.shutdown().await;
    rt.calls.borrow_mut().abort_all();
    if let Some(active) = flush {
        active.await.map_err(message)??;
    }
    let root = state.interpreter.borrow().root().clone();
    storage.write(&root).await
}
