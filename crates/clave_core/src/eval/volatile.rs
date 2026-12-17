//! The ordinary future owns execution. Its trace supports read-only projections while it waits.
use super::{
    Scope, evaluate, fresh_id,
    observation::{Cursor, Node},
};
use crate::{Fault, Outcome, Value};
use futures::{
    FutureExt,
    future::{LocalBoxFuture, Shared},
};
use std::{cell::RefCell, collections::HashMap, rc::Rc};

pub type Updates = Rc<dyn Fn(Scope, Scope) -> Result<(), Fault>>;
pub type Driver = Rc<dyn Fn(LocalBoxFuture<'static, ()>)>;
type Completion = Shared<LocalBoxFuture<'static, Result<Value, Fault>>>;

#[derive(Clone)]
enum Preview {
    Evaluation(Box<(Scope, Value, Rc<Node>)>),
    Published(Value),
}

/// A single producer owns settlement. Dropping it interrupts all outstanding readers.
pub struct Publisher {
    job: Rc<Invocation>,
    finish: Option<futures::channel::oneshot::Sender<Result<Value, Fault>>>,
}

impl Publisher {
    pub fn new(initial: Value) -> Self {
        let (finish, done) = futures::channel::oneshot::channel();
        let completion = async move {
            done.await
                .map_err(|_| "volatile producer interrupted".to_owned())?
        }
        .boxed_local()
        .shared();
        Self {
            job: Rc::new(Invocation {
                id: fresh_id(),
                completion,
                preview: Rc::new(RefCell::new(Some(Preview::Published(initial)))),
            }),
            finish: Some(finish),
        }
    }

    pub fn value(&self) -> Value {
        Value::Volatile(self.job.clone())
    }

    pub fn publish(&self, sample: Value) {
        self.job.preview.replace(Some(Preview::Published(sample)));
    }

    pub fn finish(mut self, value: Value) {
        self.complete(Ok(value));
    }

    fn complete(&mut self, result: Result<Value, Fault>) {
        if let Some(finish) = self.finish.take() {
            let _ = finish.send(result);
            let _ = self.job.completion.clone().now_or_never();
            self.job.preview.borrow_mut().take();
        }
    }
}

impl Drop for Publisher {
    fn drop(&mut self) {
        self.complete(Err("volatile producer interrupted".to_owned()));
    }
}

pub struct Invocation {
    pub(crate) id: u64,
    completion: Completion,
    preview: Rc<RefCell<Option<Preview>>>,
}

impl Invocation {
    pub(super) fn trace(&self, work: &mut Vec<Value>) {
        if let Some(Ok(value)) = self.terminal() {
            work.push(value);
        } else if let Some(Preview::Evaluation(trace)) = self.preview.borrow().as_ref() {
            let (scope, form, node) = trace.as_ref();
            work.push(form.clone());
            for frame in scope.locals.inner_first() {
                frame.bindings.trace(work);
            }
            node.trace(work);
        } else if let Some(value) = self.published_sample() {
            work.push(value);
        }
    }

    /// The last explicit host publication, available synchronously for durable checkpoints.
    pub fn published_sample(&self) -> Option<Value> {
        match self.preview.borrow().as_ref() {
            Some(Preview::Published(value)) => Some(value.clone()),
            _ => None,
        }
    }

    pub fn terminal(&self) -> Option<Result<Value, Fault>> {
        self.completion.peek().cloned()
    }

    pub fn failed(reason: Fault) -> Rc<Self> {
        let completion = futures::future::ready(Err(reason)).boxed_local().shared();
        let _ = completion.clone().now_or_never();
        Rc::new(Self {
            id: fresh_id(),
            completion,
            preview: Default::default(),
        })
    }

    pub(super) async fn sample(&self, read_only: bool) -> Result<Value, Fault> {
        if let Some(result) = self.terminal() {
            return result;
        }
        let preview = self
            .preview
            .borrow()
            .clone()
            .expect("running invocation has a trace");
        match preview {
            Preview::Published(value) => Ok(value),
            Preview::Evaluation(trace) => {
                let (mut scope, form, node) = *trace;
                scope.read_only |= read_only;
                scope.cursor = Some(Cursor::new(node, true));
                evaluate(scope, form).await.map(|(_, v)| v)
            }
        }
    }

    pub(super) async fn read(&self, scope: &mut Scope) -> Result<Value, Fault> {
        if let Some(result) = self.terminal() {
            return result;
        }
        if scope.cursor.as_ref().is_some_and(|c| c.is_preview()) {
            let sample = self.sample(scope.read_only).await?;
            refresh_preview(scope);
            return Ok(sample);
        }
        wait(scope, self.completion.clone().boxed_local()).await
    }
}

pub(super) fn refresh_preview(scope: &mut Scope) {
    if let Some(baseline) = scope.cursor.as_ref().and_then(|c| c.resume_from()) {
        scope.refresh_from(&baseline);
    }
}

pub(super) async fn wait(
    scope: &mut Scope,
    mut done: LocalBoxFuture<'static, Result<Value, Fault>>,
) -> Result<Value, Fault> {
    if let std::task::Poll::Ready(value) = futures::poll!(&mut done) {
        return value;
    }
    let baseline = scope.current().unwrap_or_else(|| scope.clone());
    if let Some(cursor) = &scope.cursor {
        cursor.record_wait(baseline.clone());
    }
    scope.mark_wait()?;
    let result = done.await?;
    scope.refresh_from(&baseline);
    if let Some(waiting) = &scope.waiting {
        waiting.previous.replace(Some(scope.snapshot_at_wait()));
    }
    Ok(result)
}

// r[impl volatile.publication] r[impl volatile.continuation] r[impl volatile.demand]
pub fn submit(scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    capture(scope, form)
}

// r[impl volatile.binding]
pub(super) fn initialize(scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    async move {
        if let Value::Symbol(name) = form.datum()
            && let Some(value @ Value::Volatile(_)) = scope.ready_binding(name)
        {
            return Ok((scope, value));
        }
        capture(scope, form).await
    }
    .boxed_local()
}

pub(super) struct Waitpoint {
    first: RefCell<Option<futures::channel::oneshot::Sender<Scope>>>,
    previous: RefCell<Option<Scope>>,
}

impl Waitpoint {
    pub(super) fn reached(&self, scope: &Scope) -> Result<(), Fault> {
        let snapshot = scope.snapshot_at_wait();
        if let Some(first) = self.first.borrow_mut().take() {
            let _ = first.send(snapshot.clone());
        } else if let Some(before) = self.previous.borrow().as_ref()
            && !before.same_root(&snapshot)
            && let Some(publish) = &snapshot.updates
        {
            publish(before.clone(), snapshot.clone())?;
        }
        self.previous.replace(Some(snapshot));
        Ok(())
    }
}

pub(super) fn capture(scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    capture_with_trace(scope, form, Rc::default(), None)
}

pub(super) fn capture_with_trace(
    scope: Scope,
    form: Value,
    node: Rc<Node>,
    cancellation: Option<futures::future::AbortRegistration>,
) -> LocalBoxFuture<'static, Outcome> {
    async move {
        let (first, signal) = futures::channel::oneshot::channel();
        let waiting = Rc::new(Waitpoint {
            first: RefCell::new(Some(first)),
            previous: RefCell::default(),
        });
        let mut input = scope.clone();
        input.cursor = Some(Cursor::new(node.clone(), false));
        input.waiting = Some(waiting.clone());
        let task = evaluate(input, form.clone());
        // A tool deadline owns this continuation. Nested binding initializers retain their own lifetimes.
        let task = match cancellation {
            Some(registration) => futures::future::Abortable::new(task, registration)
                .map(|result| result.unwrap_or_else(|_| Err("tool evaluation timed out".into())))
                .boxed_local(),
            None => task,
        };
        match futures::future::select(task, signal).await {
            futures::future::Either::Left((result, _)) => result.map(|(mut next, value)| {
                next.cursor = scope.cursor;
                next.waiting = scope.waiting;
                (next, value)
            }),
            futures::future::Either::Right((blocked, task)) => {
                let blocked =
                    scope.at_wait(&blocked.expect("only a volatile read signals suspension"));
                let trace = Box::new((scope.clone(), form, node));
                let preview = Rc::new(RefCell::new(Some(Preview::Evaluation(trace))));
                let release = preview.clone();
                let completion = async move {
                    let outcome = task.await;
                    release.borrow_mut().take();
                    let (next, v) = outcome?;
                    waiting.reached(&next)?;
                    match v {
                        Value::Volatile(job) => job.completion.clone().await,
                        value => Ok(value),
                    }
                }
                .boxed_local()
                .shared();
                let job = Rc::new(Invocation {
                    id: fresh_id(),
                    completion: completion.clone(),
                    preview,
                });
                if let Some(driver) = &scope.driver {
                    driver(
                        async move {
                            let _ = completion.await;
                        }
                        .boxed_local(),
                    );
                }
                Ok((blocked, Value::Volatile(job)))
            }
        }
    }
    .boxed_local()
}

/// Terminal callers receive both the output and any writes made while producing it.
pub(super) fn terminal(
    scope: Scope,
    form: Value,
    submit: fn(Scope, Value) -> LocalBoxFuture<'static, Outcome>,
) -> LocalBoxFuture<'static, Outcome> {
    async move {
        let previous = scope.updates.clone();
        let writes = Rc::new(RefCell::new(Vec::new()));
        let collect = Rc::downgrade(&writes);
        let scope = scope.with_updates(Rc::new(move |before, after| {
            if let Some(writes) = collect.upgrade() {
                writes.borrow_mut().push((before, after));
            }
            Ok(())
        }));
        let (mut next, value) = submit(scope, form).await?;
        let value = settle(value).await?;
        for (before, after) in writes.take() {
            next = next.merge_updates(&before, &after);
        }
        next.updates = previous;
        Ok((next, value))
    }
    .boxed_local()
}

// r[impl volatile.alias]
pub fn settle(value: Value) -> LocalBoxFuture<'static, Result<Value, Fault>> {
    async move {
        let resolved = Settlement::default().resolve(&value).await?;
        Ok(resolved.unwrap_or(value))
    }
    .boxed_local()
}

pub(super) async fn sample(value: Value, read_only: bool) -> Result<Value, Fault> {
    let mut walk = Settlement {
        preview: true,
        read_only,
        ..Default::default()
    };
    Ok(walk.resolve(&value).await?.unwrap_or(value))
}

type Map = im::OrdMap<Value, Value>;
type MapVersions = Vec<(Map, Option<Value>)>;
#[derive(Default)]
struct Settlement {
    read_only: bool,
    preview: bool,
    visiting: std::collections::HashSet<u64>,
    lists: HashMap<*const im::Vector<Value>, (crate::List, Option<Value>)>,
    maps: HashMap<*const (Value, Value), MapVersions>,
}

impl Settlement {
    fn resolve<'a>(
        &'a mut self,
        value: &'a Value,
    ) -> LocalBoxFuture<'a, Result<Option<Value>, Fault>> {
        async move {
            match value {
                Value::Volatile(job) => {
                    if !self.visiting.insert(job.id) {
                        return Err("cyclic volatile result".into());
                    }
                    let value = if self.preview {
                        job.sample(self.read_only).await?
                    } else {
                        job.completion.clone().await?
                    };
                    let value = self.resolve(&value).await?.unwrap_or(value);
                    self.visiting.remove(&job.id);
                    Ok(Some(value))
                }
                Value::List(list) => {
                    let id = Rc::as_ptr(&list.values);
                    if let Some((_, result)) = self.lists.get(&id) {
                        return Ok(result.clone());
                    }
                    let mut changed: Option<crate::List> = None;
                    for (index, v) in list.iter().enumerate() {
                        if let Some(v) = self.resolve(v).await? {
                            changed.get_or_insert_with(|| list.clone()).set(index, v);
                        }
                    }
                    let result = changed.map(Value::List);
                    self.lists.insert(id, (list.clone(), result.clone()));
                    Ok(result)
                }
                Value::Map(map) => {
                    let Some(id) = map.get_min().map(std::ptr::from_ref) else {
                        return Ok(None);
                    };
                    if let Some((_, result)) = self
                        .maps
                        .get(&id)
                        .and_then(|versions| versions.iter().find(|(m, _)| m.ptr_eq(map)))
                    {
                        return Ok(result.clone());
                    }
                    let mut changed: Option<Map> = None;
                    for (key, value) in map.iter() {
                        let k = self.resolve(key).await?;
                        let v = self.resolve(value).await?;
                        if k.is_some() || v.is_some() {
                            let next = changed.get_or_insert_with(|| map.clone());
                            if k.is_some() {
                                next.remove(key);
                            }
                            next.insert(
                                k.unwrap_or_else(|| key.clone()),
                                v.unwrap_or_else(|| value.clone()),
                            );
                        }
                    }
                    let result = changed.map(Value::Map);
                    self.maps
                        .entry(id)
                        .or_default()
                        .push((map.clone(), result.clone()));
                    Ok(result)
                }
                _ => Ok(None),
            }
        }
        .boxed_local()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Sample, SettlingSource};

    // r[verify minds.stream-volatile]
    #[test]
    fn published_leaves_share_samples_and_settle_independently() {
        futures::executor::block_on(async {
            let first = Publisher::new(Value::String("hel".into()));
            let second = Publisher::new(Value::num(1.));
            let alias = first.value();
            let pair = Value::list([alias.clone(), second.value()]);
            first.publish(Value::String("hello".into()));
            assert_eq!(
                sample(pair.clone(), false).await.unwrap(),
                Value::list([Value::String("hello".into()), Value::num(1.)])
            );
            first.finish(Value::String("hello!".into()));
            assert_eq!(settle(alias).await.unwrap(), Value::String("hello!".into()));
            assert!(settle(pair.clone()).now_or_never().is_none());
            drop(second);
            assert_eq!(
                settle(pair).await.unwrap_err(),
                "volatile producer interrupted"
            );
        });
    }

    #[test]
    fn preview_and_settlement_reject_a_container_with_its_own_handle() {
        futures::executor::block_on(async {
            let publisher = Publisher::new(Value::num(1.));
            let handle = publisher.value();
            publisher.publish(Value::list([handle.clone()]));
            assert_eq!(
                sample(handle.clone(), false).await.unwrap_err(),
                "cyclic volatile result"
            );
            publisher.finish(Value::list([handle.clone()]));
            assert_eq!(settle(handle).await.unwrap_err(), "cyclic volatile result");
        });
    }

    struct Gate;
    impl SettlingSource for Gate {
        fn sample(&self) -> Result<Sample, Fault> {
            Ok(Sample {
                value: Value::num(7.),
                volatile: true,
            })
        }
        fn settled(&self) -> LocalBoxFuture<'static, Result<Value, Fault>> {
            futures::future::pending().boxed_local()
        }
    }

    // r[verify observation.tail-retention]
    #[test]
    fn tail_loop_inside_initializer_retains_only_the_live_continuation() {
        futures::executor::block_on(async {
            let scope = Scope::initial()
                .with_binding("gate", Value::Settling("gate".into(), Rc::new(Gate)))
                .unwrap();
            let (scope, _) = crate::eval::run(
                scope,
                "(let loop (fn (n) (cond ((<= n 0) gate) (true (loop (- n 1))))))",
            )
            .await
            .unwrap();
            let mut sizes = Vec::new();
            for n in [10, 500] {
                let (scope, _) = submit(
                    scope.clone(),
                    crate::read(&format!("(let answer (loop {n}))")).unwrap(),
                )
                .await
                .unwrap();
                let Some(Value::Volatile(job)) = scope.global("answer") else {
                    panic!("expected suspended initializer")
                };
                assert_eq!(job.sample(false).await.unwrap(), Value::num(7.));
                let mut retained = Vec::new();
                job.trace(&mut retained);
                sizes.push(retained.len());
            }
            assert_eq!(sizes[0], sizes[1], "tail prefixes retained: {sizes:?}");
        });
    }
}
