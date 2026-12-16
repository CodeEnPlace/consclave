//! A source entry owns one execution. Its child slots follow evaluator dispatch order,
//! including repeated calls of the same function body. Previews use private cursors.
use super::{Scope, evaluate, scope::ScopeKey};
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
pub(super) struct Registry(Rc<RefCell<HashMap<usize, Entry>>>, Rc<RefCell<Memos>>);
#[derive(Default)]
struct Memos {
    entries: HashMap<(usize, usize, usize), Memo>,
    inserted: usize,
}

type Transition = Result<(Option<Scope>, Value), Fault>;
struct Memo {
    scope: ScopeKey,
    source: Weak<()>,
    result: Shared<LocalBoxFuture<'static, Transition>>,
}

pub(super) struct Writer {
    key: ScopeKey,
    tx: oneshot::Sender<Transition>,
    pub caller: Option<super::scope::Locals>,
}
impl Writer {
    pub fn finish(self, result: &Outcome) {
        let transition = result
            .as_ref()
            .map(|(scope, value)| {
                let mut scope = scope.clone();
                if let Some(locals) = self.caller {
                    scope.locals = locals
                }
                (
                    (!self.key.matches(&scope)).then(|| detached(scope)),
                    value.clone(),
                )
            })
            .map_err(Clone::clone);
        let _ = self.tx.send(transition);
    }
}
pub(super) enum Lookup {
    Hit(Outcome),
    Miss(Writer),
}
pub(super) async fn lookup(mut scope: Scope, form: &Rc<crate::SourceForm>) -> Lookup {
    let key = scope.key();
    let address = key.address(&form.identity);
    let registry = scope.registry.clone();
    let hit = registry
        .1
        .borrow()
        .entries
        .get(&address)
        .map(|m| m.result.clone());
    if let Some(hit) = hit {
        return Lookup::Hit(hit.await.map(|(transition, value)| {
            if let Some(mut saved) = transition {
                saved.registry = scope.registry;
                saved.cursor = scope.cursor;
                saved.evaluation_depth = scope.evaluation_depth;
                scope = saved;
            }
            (scope, value)
        }));
    }
    let (tx, rx) = oneshot::channel::<Transition>();
    let mut memos = registry.1.borrow_mut();
    if memos.inserted.is_multiple_of(128) {
        memos
            .entries
            .retain(|_, m| m.scope.live() && m.source.strong_count() > 0);
    }
    memos.inserted = memos.inserted.wrapping_add(1);
    memos.entries.insert(
        address,
        Memo {
            scope: key.clone(),
            source: Rc::downgrade(&form.identity),
            result: async move { rx.await.map_err(|_| "evaluation interrupted".to_owned())? }
                .boxed_local()
                .shared(),
        },
    );
    Lookup::Miss(Writer {
        key,
        tx,
        caller: None,
    })
}
pub(super) async fn identified(scope: Scope, form: Rc<crate::SourceForm>) -> Outcome {
    match lookup(scope.clone(), &form).await {
        Lookup::Hit(result) => result,
        Lookup::Miss(writer) => {
            let result = if scope.cursor.is_some() {
                occurrence(scope, form.value.clone()).await
            } else {
                super::plain(scope, form.value.clone()).await
            };
            writer.finish(&result);
            result
        }
    }
}

enum Entry {
    Active(Weak<()>, Scope, Rc<Node>),
    Done(Weak<()>, Result<Value, Fault>),
}

#[derive(Default)]
struct Node {
    children: RefCell<Vec<(Value, Rc<Node>)>>,
    checkpoint: RefCell<Option<Checkpoint>>,
    native_args: RefCell<Option<Vec<Value>>>,
    complete: RefCell<Option<(Option<Scope>, Value)>>,
}

#[derive(Clone)]
struct Checkpoint {
    scope: Scope,
    form: Value,
    next: usize,
    caller: Option<super::scope::Locals>,
}
#[derive(Clone)]
pub(super) struct Cursor {
    node: Rc<Node>,
    next: Rc<Cell<usize>>,
    pub preview: bool,
    residual: Rc<Cell<bool>>,
    tail: Rc<RefCell<Option<Value>>>,
    samples: Rc<RefCell<Vec<(Value, Value)>>>,
}

impl Cursor {
    fn new(node: Rc<Node>, preview: bool) -> Rc<Self> {
        Rc::new(Self {
            node,
            preview,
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
            _ if self.preview => Rc::default(),
            _ => {
                let node = Rc::default();
                children.push((form.clone(), Rc::clone(&node)));
                node
            }
        };
        Self::new(node, self.preview)
    }

    pub fn checkpoint(&self, scope: &Scope, form: &Value, caller: &Option<super::scope::Locals>) {
        if scope.forkable() {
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
pub(super) async fn occurrence(mut scope: Scope, form: Value) -> Outcome {
    let parent = scope.cursor.clone().unwrap();
    let cursor = parent.child(&form);
    let complete = cursor.node.complete.borrow().clone();
    if let Some((saved, value)) = complete {
        if let Some(mut saved) = saved {
            saved.registry = scope.registry.clone();
            saved.cursor = scope.cursor;
            scope = saved;
        }
        if parent.preview {
            parent.samples.borrow_mut().push((form, value.clone()));
        }
        return Ok((scope, value));
    }
    let entry = scope.clone();
    let mut actual_form = form.clone();
    let mut caller = None;
    if cursor.preview
        && let Some(checkpoint) = cursor.node.checkpoint.borrow().clone()
    {
        let registry = scope.registry;
        scope = checkpoint.scope;
        scope.registry = registry;
        caller = checkpoint.caller;
        actual_form = checkpoint.form;
        cursor.next.set(checkpoint.next);
    }
    scope.cursor = Some(cursor.clone());
    let result = super::plain(scope, actual_form)
        .await
        .map(|(mut scope, value)| {
            if let Some(locals) = caller {
                scope.locals = locals;
            }
            (scope, value)
        });
    let (mut next, value) = if cursor.preview && cursor.residual.get() {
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
    if cursor.preview {
        parent.samples.borrow_mut().push((form, value.clone()));
    } else {
        let transition = (!entry.same_bindings(&next)).then(|| detached(next.clone()));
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
pub fn recorded(mut scope: Scope, source: Value) -> LocalBoxFuture<'static, Outcome> {
    async move {
        let (form, id) = key(&source)?;
        let registry = scope.registry.clone();
        if registry.0.borrow().get(&id).is_some_and(|e| match e {
            Entry::Done(owner, _) | Entry::Active(owner, ..) => owner.upgrade().is_some(),
        }) {
            return identified(scope, form.clone()).await;
        }
        let node = Rc::default();
        registry.0.borrow_mut().retain(|_, e| match e {
            Entry::Done(owner, _) | Entry::Active(owner, ..) => owner.strong_count() > 0,
        });
        registry.0.borrow_mut().insert(
            id,
            Entry::Active(
                Rc::downgrade(&form.identity),
                detached(scope.clone()),
                Rc::clone(&node),
            ),
        );
        scope.cursor = Some(Cursor::new(node, false));
        let result = identified(scope, form.clone()).await;
        registry.0.borrow_mut().insert(
            id,
            Entry::Done(
                Rc::downgrade(&form.identity),
                result
                    .as_ref()
                    .map(|(_, v)| v.clone())
                    .map_err(Clone::clone),
            ),
        );
        result.map(|(mut scope, value)| {
            scope.cursor = None;
            (scope, value)
        })
    }
    .boxed_local()
}

// r[impl peek.source] r[impl observation.preview]
pub(super) async fn peek(scope: &Scope, source: &Value) -> Result<Value, Fault> {
    let missing = || {
        Value::list([
            Value::sym("error"),
            Value::String("no associated evaluation".into()),
        ])
    };
    let Ok((form, id)) = key(source) else {
        return Ok(missing());
    };
    let (mut entry, node) = match scope.registry.0.borrow().get(&id) {
        Some(Entry::Done(owner, result)) if owner.strong_count() > 0 => return result.clone(),
        Some(Entry::Active(owner, scope, node)) if owner.strong_count() > 0 => {
            (scope.clone(), node.clone())
        }
        _ => return Ok(missing()),
    };
    entry.registry = scope.registry.clone();
    entry.evaluation_depth = scope.evaluation_depth;
    entry.cursor = Some(Cursor::new(node, true));
    evaluate(entry, form.value.clone()).await.map(|(_, v)| v)
}

pub fn inspect(mut scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    let entry = scope.clone();
    scope.cursor = Some(Cursor::new(Rc::default(), true));
    async move { evaluate(scope, form).await.map(|(_, value)| (entry, value)) }.boxed_local()
}
