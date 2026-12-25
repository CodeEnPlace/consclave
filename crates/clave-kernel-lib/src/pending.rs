use clave_lang::{Error, Pending, Value};
use futures::{FutureExt, future::BoxFuture};
use std::{
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::sync::{mpsc, watch};

// r[impl external.samples]
#[derive(Clone)]
pub enum Sample {
    Waiting,
    Preview(Value),
    Done(Result<Value, Error>),
}
// r[impl external.samples]
pub struct Call {
    id: u64,
    rx: watch::Receiver<Sample>,
    ping: mpsc::Sender<()>,
}
// r[impl external.samples]
impl Call {
    // r[impl external.samples]
    pub fn channel() -> (watch::Sender<Sample>, Value, mpsc::Receiver<()>) {
        // r[impl external.samples]
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (tx, rx) = watch::channel(Sample::Waiting);
        let (ping, requests) = mpsc::channel(1);
        (
            tx,
            Value::Volatile(Arc::new(Self {
                id: NEXT.fetch_add(1, Ordering::Relaxed),
                rx,
                ping,
            })),
            requests,
        )
    }
    // r[impl volatile.snapshot]
    pub fn interrupted(reason: String) -> Value {
        let (tx, value, _) = Self::channel();
        tx.send_replace(Sample::Done(Err(Error::Host(reason))));
        value
    }
}
// r[impl external.samples]
impl Pending for Call {
    // r[impl external.samples]
    fn id(&self) -> u64 {
        self.id
    }
    // r[impl external.samples]
    fn sample(&self) -> Result<Option<Value>, Error> {
        match &*self.rx.borrow() {
            Sample::Waiting => Ok(None),
            Sample::Preview(v) => Ok(Some(v.clone())),
            Sample::Done(r) => r.clone().map(Some),
        }
    }
    // r[impl external.samples]
    fn finished(&self) -> bool {
        matches!(*self.rx.borrow(), Sample::Done(_))
    }
    // r[impl external.samples]
    // r[impl peek.observation]
    fn read(&self, preview: bool) -> BoxFuture<'static, Result<Value, Error>> {
        if preview && !self.finished() {
            let _ = self.ping.try_send(());
        }
        let mut rx = self.rx.clone();
        async move {
            loop {
                match &*rx.borrow_and_update() {
                    Sample::Done(r) => return r.clone(),
                    Sample::Preview(v) if preview => return Ok(v.clone()),
                    _ => {}
                }
                rx.changed()
                    .await
                    .map_err(|_| Error::Host("external disconnected".into()))?;
            }
        }
        .boxed()
    }
}

// r[verify external.samples]
#[cfg(test)]
mod tests {
    use super::*;
    use clave_lang::{Scope, evaluate, read};

    // r[verify value.plain]
    // r[verify external.samples]
    #[tokio::test]
    async fn plain_predicate_tracks_terminals_through_aliases_and_collections() {
        let (updates, value, _) = Call::channel();
        let (faults, failed, _) = Call::channel();
        let mut scope = Scope::default();
        scope.bind_global("x", value).unwrap();
        scope.bind_global("failed", failed).unwrap();
        let (scope, _) = evaluate(scope, &read("(let alias x)").unwrap())
            .await
            .unwrap();
        let alias = scope.lookup("alias").unwrap().clone();
        let mut scope = scope;
        let object = im::OrdMap::unit(alias.clone(), Value::list([alias])).into();
        scope.bind_global("nested", Value::Map(object)).unwrap();
        let forms =
            ["x", "alias", "nested"].map(|name| read(&format!("(clave/is-plain {name})")).unwrap());
        updates.send_replace(Sample::Preview(Value::num(1.)));
        for form in &forms {
            assert_eq!(
                evaluate(scope.clone(), form).await.unwrap().1,
                Value::sym("false")
            );
        }
        updates.send_replace(Sample::Done(Ok(Value::num(2.))));
        for form in &forms {
            assert_eq!(
                evaluate(scope.clone(), form).await.unwrap().1,
                Value::sym("true")
            );
        }
        faults.send_replace(Sample::Done(Err(Error::Host("failed".into()))));
        assert_eq!(
            evaluate(scope, &read("(clave/is-plain failed)").unwrap())
                .await
                .unwrap()
                .1,
            Value::sym("false")
        );
    }
}
