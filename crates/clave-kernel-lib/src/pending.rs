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

    // r[verify archive.dump]
    // r[verify volatile.snapshot]
    #[test]
    fn archive_observes_calls_without_demanding_or_replaying_them() {
        let (waiting_tx, waiting, mut waiting_pings) = Call::channel();
        let (preview_tx, preview, mut preview_pings) = Call::channel();
        let (ok_tx, success, _) = Call::channel();
        let (error_tx, failure, _) = Call::channel();
        preview_tx.send_replace(Sample::Preview(Value::num(4.0)));
        ok_tx.send_replace(Sample::Done(Ok(Value::num(5.0))));
        let reason = Error::Host("service unavailable".into());
        error_tx.send_replace(Sample::Done(Err(reason.clone())));
        let mut root = clave_lang::initial();
        root.entries.insert(
            Value::sym("calls"),
            Value::list([waiting, preview.clone(), preview, success, failure]),
        );
        let archive = crate::snapshot::save(&root).unwrap();
        let restored = crate::snapshot::load(&archive).unwrap();
        let interrupted = Value::list([
            Value::sym("error"),
            Value::String("interrupted by archive".into()),
        ]);
        let failed = Value::list([Value::sym("error"), Value::String(reason.to_string())]);
        assert_eq!(
            restored.entries[&Value::sym("calls")],
            Value::list([
                interrupted.clone(),
                interrupted.clone(),
                interrupted,
                Value::num(5.0),
                failed
            ])
        );
        assert!(matches!(
            waiting_pings.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        assert!(matches!(
            preview_pings.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
        drop(waiting_tx);
    }

    // r[verify archive.dump]
    // r[verify volatile.snapshot]
    #[test]
    fn two_live_keys_with_the_same_archive_value_cannot_overwrite_one_another() {
        let (_first_tx, first, _) = Call::channel();
        let (_second_tx, second, _) = Call::channel();
        let mut keyed = clave_lang::Object::default();
        keyed.entries.insert(first, Value::num(1.0));
        keyed.entries.insert(second, Value::num(2.0));
        assert_eq!(keyed.entries.len(), 2);
        let mut root = clave_lang::initial();
        root.entries.insert(Value::sym("jobs"), Value::Map(keyed));
        assert!(crate::snapshot::save(&root).unwrap_err().contains("collid"));
    }

    // r[verify eval.list-traversal]
    // r[verify volatile.demand]
    #[tokio::test]
    async fn find_returns_the_original_pending_item_without_waiting_for_it() {
        let (_sender, item, _) = Call::channel();
        let mut scope = Scope {
            globals: clave_lang::initial(),
            ..Default::default()
        };
        scope
            .bind_global("items", Value::list([item.clone()]))
            .unwrap();
        let form = read("(find (fn (x) true) items missing)").unwrap();
        let (_, found) = evaluate(scope, &form)
            .now_or_never()
            .expect("find must not demand the selected item")
            .unwrap();
        assert_eq!(found, item);
    }

    // r[verify eval.list-traversal]
    // r[verify volatile.demand]
    #[tokio::test]
    async fn filter_demands_each_predicate_result_and_keeps_original_pending_items() {
        let (_items, item, _) = Call::channel();
        let (results, result, _) = Call::channel();
        let mut scope = Scope {
            globals: clave_lang::initial(),
            ..Default::default()
        };
        scope.bind_global("item", item.clone()).unwrap();
        scope.bind_global("result", result).unwrap();
        let form = read("(filter (fn (x) result) (list item))").unwrap();
        let mut evaluation = evaluate(scope, &form);
        assert!(evaluation.as_mut().now_or_never().is_none());
        results.send_replace(Sample::Done(Ok(Value::sym("true"))));
        let (_, selected) = evaluation
            .now_or_never()
            .expect("item itself stays lazy")
            .unwrap();
        assert_eq!(selected, Value::list([item]));
    }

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
