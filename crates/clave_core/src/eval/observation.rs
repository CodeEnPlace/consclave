//! A source entry owns one execution. Its child slots follow evaluator dispatch order,
//! including repeated calls of the same function body. Previews use private cursors.
use super::{
    Scope, evaluate,
    scope::{Group, ScopeKey},
};
use crate::{Fault, Outcome, Value};
use futures::{
    FutureExt,
    channel::oneshot,
    future::{LocalBoxFuture, Shared},
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

#[derive(Clone, Default)]
pub(super) struct Registry(Rc<RefCell<HashMap<usize, Entry>>>);

type Completion = Shared<LocalBoxFuture<'static, Result<Value, Fault>>>;

struct Entry {
    owner: Weak<()>,
    original: ScopeKey,
    completion: Completion,
    retry_scope: Option<Scope>,
    active: Option<(Scope, Rc<Node>)>,
}

// Dropping an unfinished tool evaluation must also release its preview frame.
struct ActiveEntry(Registry, usize);

impl Drop for ActiveEntry {
    fn drop(&mut self) {
        if let Some(entry) = (self.0).0.borrow_mut().get_mut(&self.1) {
            entry.active = None;
        }
    }
}

#[derive(Default)]
pub(super) struct Node {
    resume_from: RefCell<Option<Scope>>,
    children: RefCell<Vec<(Value, Rc<Node>)>>,
    checkpoint: RefCell<Option<Checkpoint>>,
    native_args: RefCell<Option<Vec<Value>>>,
    complete: RefCell<Option<(Option<Scope>, Value)>>,
}

impl Node {
    pub(super) fn trace(&self, work: &mut Vec<Value>) {
        if let Some(checkpoint) = self.checkpoint.borrow().as_ref() {
            work.push(checkpoint.form.clone());
            for frame in checkpoint.scope.locals.inner_first() {
                frame.bindings.trace(work);
            }
        }
        if let Some((_, value)) = self.complete.borrow().as_ref() {
            work.push(value.clone());
        }
        for (form, child) in self.children.borrow().iter() {
            work.push(form.clone());
            child.trace(work);
        }
    }
}

#[derive(Clone)]
struct Checkpoint {
    scope: Scope,
    form: Value,
    next: usize,
    caller: Option<super::scope::Locals>,
}
type Groups = Rc<RefCell<HashMap<u64, Rc<Group>>>>;

#[derive(Clone)]
pub(super) struct Cursor {
    node: Rc<Node>,
    next: Rc<Cell<usize>>,
    pub groups: Option<Groups>,
    residual: Rc<Cell<bool>>,
    tail: Rc<RefCell<Option<Value>>>,
    samples: Rc<RefCell<Vec<(Value, Value)>>>,
}

impl Cursor {
    pub(super) fn new(node: Rc<Node>, preview: bool) -> Rc<Self> {
        Self::with_groups(node, preview.then(Default::default))
    }

    fn with_groups(node: Rc<Node>, groups: Option<Groups>) -> Rc<Self> {
        Rc::new(Self {
            node,
            groups,
            next: Default::default(),
            residual: Default::default(),
            tail: Default::default(),
            samples: Default::default(),
        })
    }

    fn child(&self, form: &Value) -> Rc<Self> {
        let index = self.next.get();
        self.next.set(index + 1);
        let mut children = self.node.children.borrow_mut();
        let node = match children.get(index) {
            Some((saved, node)) if saved == form => node.clone(),
            _ if self.is_preview() => Rc::default(),
            _ => {
                let node = Rc::default();
                children.push((form.clone(), Rc::clone(&node)));
                node
            }
        };
        Self::with_groups(node, self.groups.clone())
    }

    pub(super) fn is_preview(&self) -> bool {
        self.groups.is_some()
    }

    pub fn resume_from(&self) -> Option<Scope> {
        self.node.resume_from.borrow().clone()
    }

    pub fn record_wait(&self, mut baseline: Scope) {
        baseline.waiting = None;
        self.node.resume_from.replace(Some(detached(baseline)));
    }

    // r[impl observation.tail-retention]
    pub fn save_continuation(
        &self,
        scope: &Scope,
        form: &Value,
        caller: &Option<super::scope::Locals>,
    ) {
        // Completed tail prefixes are unreachable from the current continuation.
        self.next.set(0);
        self.node.children.borrow_mut().clear();
        self.node.native_args.borrow_mut().take();
        self.node.checkpoint.replace(Some(Checkpoint {
            scope: detached(scope.clone()),
            form: form.clone(),
            next: self.next.get(),
            caller: caller.clone(),
        }));
    }
    pub fn tail(&self, form: &Value) -> bool {
        if self.residual.get() {
            return false;
        }
        self.samples.borrow_mut().clear();
        self.tail.replace(Some(form.clone()));
        true
    }
    pub fn operands(&self) {
        self.samples.borrow_mut().clear();
    }
    pub fn native_args(&self, forms: Vec<Value>) -> Vec<Value> {
        let args: Vec<_> = forms.into_iter().map(Value::source).collect();
        self.node.native_args.replace(Some(args.clone()));
        args
    }
    pub fn next_demanded(&self) -> Option<Value> {
        self.node
            .children
            .borrow()
            .get(self.next.get())
            .map(|(form, _)| form.clone())
    }
    pub fn block(&self) {
        self.residual.set(true);
    }
}

fn detached(mut scope: Scope) -> Scope {
    scope.registry = Registry::default();
    scope.cursor = None;
    scope
}

// r[impl observation.cache] r[impl observation.identity] r[impl peek.dependencies]
pub(super) async fn occurrence(mut scope: Scope, form: Value, demand: super::Demand) -> Outcome {
    let parent = scope.cursor.clone().unwrap();
    let cursor = parent.child(&form);
    let complete = cursor.node.complete.borrow().clone();
    if let Some((saved, value)) = complete {
        if let Some(mut saved) = saved {
            saved.registry = scope.registry.clone();
            saved.read_only |= scope.read_only;
            saved.cursor = scope.cursor;
            scope = saved;
        }
        if parent.is_preview() {
            parent.samples.borrow_mut().push((form, value.clone()));
        }
        return Ok((scope, value));
    }
    let entry = scope.clone();
    let mut actual_form = form.clone();
    let mut caller = None;
    if cursor.is_preview()
        && let Some(checkpoint) = cursor.node.checkpoint.borrow().clone()
    {
        let read_only = scope.read_only;
        let registry = scope.registry;
        scope = checkpoint.scope;
        scope.read_only |= read_only;
        scope.registry = registry;
        caller = checkpoint.caller;
        actual_form = checkpoint.form;
        cursor.next.set(checkpoint.next);
    }
    scope.cursor = Some(cursor.clone());
    let result = super::plain(scope, actual_form, demand)
        .await
        .map(|(mut scope, value)| {
            if let Some(locals) = caller {
                scope.locals = locals;
            }
            (scope, value)
        });
    let (mut next, value) = if cursor.is_preview() && cursor.residual.get() {
        parent.block();
        let tail = cursor.tail.borrow();
        let context = tail.as_ref().unwrap_or(&form);
        let value = match context {
            Value::List(items) => {
                let mut args = items.clone();
                let samples = cursor.samples.borrow();
                if let Some(slots) = cursor.node.native_args.borrow().as_ref() {
                    for (form, value) in samples.iter() {
                        if let Value::Source(target) = form
                            && let Some(slot) = slots.iter().position(
                                |s| matches!(s,Value::Source(saved) if Rc::ptr_eq(saved,target)),
                            )
                            && slot + 1 < args.len()
                        {
                            args[slot + 1] = value.clone();
                        }
                    }
                } else {
                    let mut used = 0;
                    for index in 1..args.len() {
                        if let Some(offset) =
                            samples[used..].iter().position(|(f, _)| f == &args[index])
                        {
                            args[index] = samples[used + offset].1.clone();
                            used += offset + 1;
                        }
                    }
                }
                Value::List(args)
            }
            _ => context.clone(),
        };
        (entry.clone(), value)
    } else {
        result?
    };
    next.cursor = Some(parent.clone());
    if cursor.is_preview() {
        parent.samples.borrow_mut().push((form, value.clone()));
    } else {
        let transition = (!entry.same_bindings(&next)).then(|| detached(next.clone()));
        cursor.node.resume_from.borrow_mut().take();
        cursor.node.checkpoint.borrow_mut().take();
        cursor.node.children.borrow_mut().clear();
        cursor
            .node
            .complete
            .replace(Some((transition, value.clone())));
    }
    Ok((next, value))
}

fn key(source: &Value) -> Result<(&Rc<crate::SourceForm>, usize), Fault> {
    let Value::Source(form) = source else {
        return Err("no associated evaluation".into());
    };
    Ok((form, Rc::as_ptr(&form.identity) as usize))
}

// r[impl observation.history]
pub fn recorded(scope: Scope, source: Value) -> LocalBoxFuture<'static, Outcome> {
    async move {
        let (_, id) = key(&source)?;
        let result = super::volatile::terminal(scope.clone(), source, submit_recorded).await?;
        let saved = scope.registry.0.borrow().get(&id).and_then(|entry| {
            entry
                .original
                .matches(&scope)
                .then(|| entry.retry_scope.clone())
                .flatten()
        });
        let (mut next, value) = result;
        if let Some(saved) = saved {
            next = next.at_wait(&saved);
        }
        Ok((next, value))
    }
    .boxed_local()
}

pub fn submit_recorded(scope: Scope, source: Value) -> LocalBoxFuture<'static, Outcome> {
    submit_recorded_inner(scope, source, None)
}

pub fn submit_recorded_cancellable(
    scope: Scope,
    source: Value,
    cancellation: futures::future::AbortRegistration,
) -> LocalBoxFuture<'static, Outcome> {
    submit_recorded_inner(scope, source, Some(cancellation))
}

fn submit_recorded_inner(
    mut scope: Scope,
    source: Value,
    cancellation: Option<futures::future::AbortRegistration>,
) -> LocalBoxFuture<'static, Outcome> {
    async move {
        let (form, id) = key(&source)?;
        let registry = scope.registry.clone();
        let previous = registry
            .0
            .borrow()
            .get(&id)
            .map(|entry| (entry.original.matches(&scope), entry.completion.clone()));
        if let Some((original, completion)) = previous {
            if !original {
                return super::volatile::capture_with_trace(
                    scope,
                    form.value.clone(),
                    Rc::default(),
                    cancellation,
                )
                .await;
            }
            let value = completion.await?;
            let transition = registry.0.borrow()[&id].retry_scope.clone();
            if let Some(mut saved) = transition {
                saved.registry = registry;
                saved.evaluation_depth = scope.evaluation_depth;
                saved.cursor = scope.cursor;
                scope = saved;
            }
            return Ok((scope, value));
        }
        let node = Rc::default();
        let (tx, rx) = oneshot::channel::<Result<Value, Fault>>();
        let completion = async move { rx.await.map_err(|_| "evaluation interrupted".to_owned())? }
            .boxed_local()
            .shared();
        registry.0.borrow_mut().retain(|_, entry| {
            if !entry.original.live() {
                entry.retry_scope = None;
            }
            entry.owner.strong_count() > 0
        });
        let original = scope.key();
        registry.0.borrow_mut().insert(
            id,
            Entry {
                owner: Rc::downgrade(&form.identity),
                original: original.clone(),
                completion,
                retry_scope: None,
                active: Some((detached(scope.clone()), Rc::clone(&node))),
            },
        );
        let previous_updates = scope.updates.clone();
        let weak = Rc::downgrade(&registry.0);
        scope = scope.with_updates(Rc::new(move |before, after| {
            if let Some(registry) = weak.upgrade()
                && let Some(entry) = registry.borrow_mut().get_mut(&id)
                && entry.original.live()
            {
                let base = entry.retry_scope.as_ref().unwrap_or(&before);
                entry.retry_scope = Some(detached(base.merge_updates(&before, &after)));
            }
            Ok(())
        }));
        let active = ActiveEntry(registry.clone(), id);
        let result =
            super::volatile::capture_with_trace(scope, form.value.clone(), node, cancellation)
                .await;
        drop(active);
        {
            let mut entries = registry.0.borrow_mut();
            let entry = entries.get_mut(&id).unwrap();
            if let Ok((next, _)) = &result
                && original.live()
                && !original.matches(next)
            {
                entry.retry_scope = Some(detached(next.clone()));
            }
        }
        let _ = tx.send(
            result
                .as_ref()
                .map(|(_, value)| value.clone())
                .map_err(Clone::clone),
        );
        result.map(|(mut scope, value)| {
            scope.cursor = None;
            scope.updates = previous_updates;
            (scope, value)
        })
    }
    .boxed_local()
}

// r[impl peek.source] r[impl observation.preview]
pub(super) async fn peek(scope: &Scope, source: &Value) -> Result<Value, Fault> {
    let Ok((form, id)) = key(source) else {
        return Ok(source.clone());
    };
    let (active, completion) = {
        let registry = scope.registry.0.borrow();
        let Some(entry) = registry.get(&id) else {
            return Ok(source.clone());
        };
        (entry.active.clone(), entry.completion.clone())
    };
    let Some((mut entry, node)) = active else {
        return match completion.await? {
            Value::Volatile(job) => job.sample(scope.read_only).await,
            value => Ok(value),
        };
    };
    entry.read_only |= scope.read_only;
    entry.registry = scope.registry.clone();
    entry.evaluation_depth = scope.evaluation_depth;
    entry.cursor = Some(Cursor::new(node, true));
    evaluate(entry, form.value.clone()).await.map(|(_, v)| v)
}

pub fn inspect(mut scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    let entry = scope.clone();
    let groups = Groups::default();
    if let Some(parent) = scope.cursor.as_ref().and_then(|c| c.groups.as_ref()) {
        groups.borrow_mut().extend(
            parent
                .borrow()
                .iter()
                .map(|(id, group)| (*id, Rc::new((**group).clone()))),
        );
    }
    scope.cursor = Some(Cursor::with_groups(Rc::default(), Some(groups)));
    async move { evaluate(scope, form).await.map(|(_, value)| (entry, value)) }.boxed_local()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_observation_releases_obsolete_retry_scope() {
        futures::executor::block_on(async {
            let input = Scope::initial();
            let source = Value::source(crate::read("(cond ((let x 7) x))").unwrap());
            let (output, value) = recorded(input.clone(), source.clone()).await.unwrap();
            let observer = output.clone().with_binding("x", Value::num(8.)).unwrap();
            let historical = output.key();
            drop(output);
            assert!(historical.live());
            drop(input);
            recorded(observer.clone(), Value::source(Value::num(0.)))
                .await
                .unwrap();
            assert!(!historical.live());
            assert_eq!(peek(&observer, &source).await.unwrap(), value);
        });
    }
}
