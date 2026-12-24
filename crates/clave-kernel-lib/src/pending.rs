use clave_lang::{Error, Pending, Value};
use futures::{FutureExt, future::LocalBoxFuture};
use std::{
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
};
use tokio::sync::watch;

#[derive(Clone)]
pub enum Sample {
    Waiting,
    Preview(Value),
    Done(Result<Value, Error>),
}
pub struct Call {
    id: u64,
    rx: watch::Receiver<Sample>,
}
impl Call {
    pub fn channel() -> (watch::Sender<Sample>, Value) {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let (tx, rx) = watch::channel(Sample::Waiting);
        (
            tx,
            Value::Volatile(Rc::new(Self {
                id: NEXT.fetch_add(1, Ordering::Relaxed),
                rx,
            })),
        )
    }
    pub fn interrupted(reason: String) -> Value {
        let (tx, value) = Self::channel();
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
    fn read(&self, preview: bool) -> LocalBoxFuture<'static, Result<Value, Error>> {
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
        .boxed_local()
    }
}
