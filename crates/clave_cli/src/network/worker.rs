use super::{IO_TIMEOUT, Reply, Request};
use crate::{
    inference,
    store::{SharedStore, Store, tagged},
};
use clave_core::{Value, eval, print};
use futures::{FutureExt, StreamExt, future::LocalBoxFuture, stream::FuturesUnordered};
use tokio::sync::{mpsc, watch};

async fn step(store: SharedStore, live: inference::LiveTool) -> Result<(), String> {
    let root = store.borrow().root().clone();
    let mut previous = root.clone();
    let mut save = |after: clave_core::Scope| {
        let mut store = store.borrow_mut();
        let merged = store.root().merge_updates(&previous, &after);
        store.save(merged)?;
        previous = after;
        Ok(())
    };
    if let Some(next) = inference::next_live(&root, &mut save, Some(&live)).await? {
        save(next)?;
    }
    Ok(())
}

fn reply(value: Result<Value, String>) -> Reply {
    value.map(|v| print(&v)).map_err(tagged)
}

// r[impl volatile.publication] r[impl volatile.demand] r[impl minds.scheduler]
pub(super) async fn run(
    store: Store,
    requests: &mut mpsc::Receiver<Request>,
) -> Result<(), String> {
    let health = store.health.clone();
    let (store, mut incoming) = store.driven();
    let mut updates = store.borrow().published();
    let (accepting, mut gate) = watch::channel(false);
    let (jobs, mut submitted) = mpsc::unbounded_channel();
    let live = inference::LiveTool {
        latest: updates.clone(),
        accepting,
        active: Default::default(),
        jobs,
    };
    let mut pending = FuturesUnordered::new();
    let mut finished = std::collections::VecDeque::<inference::ToolCommit>::new();
    let mut inference = Some(step(store.clone(), live.clone()).boxed_local());
    let mut drivers = FuturesUnordered::new();
    let mut replies = FuturesUnordered::<LocalBoxFuture<'static, (Request, Reply)>>::new();
    loop {
        health.check()?;
        if inference.is_none() && !finished.is_empty() {
            while let Some(commit) = finished.pop_front() {
                let root = store.borrow().root().clone();
                let next = commit(&root)?;
                if !next.same_root(&root) {
                    store.borrow_mut().save(next)?;
                }
            }
            updates.borrow_and_update();
            inference = Some(step(store.clone(), live.clone()).boxed_local());
        }
        let open = inference.is_none() || *gate.borrow_and_update();
        tokio::select! {
            biased;
            Some(job) = submitted.recv() => pending.push(job),
            Some(commit) = pending.next(), if !pending.is_empty() => finished.push_back(commit),
            result = async { inference.as_mut().unwrap().await }, if inference.is_some() => {
                result?;
                inference = None;
            }
            _ = updates.changed(), if inference.is_none() => {
                inference = Some(step(store.clone(), live.clone()).boxed_local());
            }
            _ = gate.changed(), if !open => {}
            Some(job) = incoming.recv() => drivers.push(job),
            Some(()) = drivers.next(), if !drivers.is_empty() => store.borrow_mut().checkpoint()?,
            Some((request, result)) = replies.next(), if !replies.is_empty() => {
                store.borrow_mut().checkpoint()?;
                let _ = request.reply.send(result);
            }
            request = requests.recv(), if open => {
                let Some(request) = request else { return Ok(()) };
                let value = Store::submit(&store, &request.source).await;
                if let Err(fatal) = health.check() {
                    let _ = request.reply.send(reply(value));
                    let _ = tokio::time::timeout(IO_TIMEOUT, request.delivered).await;
                    return Err(fatal);
                }
                let health = health.clone();
                let mut result = async move {
                    let value = match value {
                        Ok(value) => health.drive(eval::settle(value)).await.and_then(|v| v),
                        Err(reason) => Err(reason),
                    };
                    reply(value)
                }.boxed_local();
                match futures::poll!(&mut result) {
                    std::task::Poll::Ready(result) => {
                        if !drivers.is_empty() || !incoming.is_empty() { store.borrow_mut().checkpoint()?; }
                        let _ = request.reply.send(result);
                    }
                    std::task::Poll::Pending => {
                        replies.push(async move { (request, result.await) }.boxed_local());
                    }
                }
            }
        }
    }
}
