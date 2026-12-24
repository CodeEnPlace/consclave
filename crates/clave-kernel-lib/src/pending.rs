use clave_lang::{Error, Pending, Value};
use futures::{FutureExt, future::BoxFuture};
use std::{
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::sync::{mpsc, watch};

#[derive(Clone)]
pub enum Sample {
    Waiting,
    Preview(Value),
    Done(Result<Value, Error>),
}
pub struct Call {
    id: u64,
    rx: watch::Receiver<Sample>,
    ping: mpsc::Sender<()>,
}
impl Call {
    pub fn channel() -> (watch::Sender<Sample>, Value, mpsc::Receiver<()>) {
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
    pub fn interrupted(reason: String) -> Value {
        let (tx, value, _) = Self::channel();
        tx.send_replace(Sample::Done(Err(Error::Host(reason))));
        value
    }
}
impl Pending for Call {
    fn id(&self) -> u64 {
        self.id
    }
    fn sample(&self) -> Result<Option<Value>, Error> {
        match &*self.rx.borrow() {
            Sample::Waiting => Ok(None),
            Sample::Preview(v) => Ok(Some(v.clone())),
            Sample::Done(r) => r.clone().map(Some),
        }
    }
    fn finished(&self) -> bool {
        matches!(*self.rx.borrow(), Sample::Done(_))
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use clave_lang::{Scope, evaluate, read};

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
