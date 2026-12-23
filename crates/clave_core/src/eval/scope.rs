mod trace;

use super::{evaluate, fresh_id, retention::Relink};
use crate::{Fault, Outcome, Value, builtins};
use im::{OrdMap, OrdSet};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    rc::{Rc, Weak},
};

const GC_REGISTRY: &str = "clave-gc-keep";

#[derive(Clone, Default)]
struct Root {
    host_context: Option<Rc<dyn std::any::Any>>,
    bindings: Bindings,
    writes: OrdMap<Value, u64>,
    query_readers: im::Vector<crate::value::Resolver>,
}

impl Root {
    fn new(values: OrdMap<Value, Value>, host_context: Option<Rc<dyn std::any::Any>>) -> Self {
        let writes = values.keys().cloned().map(|key| (key, 0_u64)).collect();
        Self {
            host_context,
            bindings: Bindings {
                values,
                pending: OrdMap::new(),
            },
            writes,
            query_readers: Default::default(),
        }
    }

    fn define(&mut self, key: Value, value: Value) {
        self.writes.insert(key.clone(), fresh_id());
        self.bindings.define(key, value);
    }
}

#[derive(Clone, Default)]
pub(super) struct Bindings {
    values: OrdMap<Value, Value>,
    pending: OrdMap<Value, Pending>,
}

impl Bindings {
    fn get(&self, key: &Value) -> Option<Slot> {
        if let Some(value) = self.values.get(key) {
            Some(Slot::Ready(value.clone()))
        } else {
            self.pending.get(key).cloned().map(Slot::Pending)
        }
    }

    fn define(&mut self, key: Value, value: Value) {
        self.pending.remove(&key);
        self.values.insert(key, value);
    }

    fn reserve(&mut self, key: Value, pending: Pending) {
        self.values.remove(&key);
        self.pending.insert(key, pending);
    }

    fn snapshot(&self) -> OrdMap<Value, Value> {
        let mut map = self.values.clone();
        for (key, pending) in &self.pending {
            if let Some(value) = pending.ready() {
                map.insert(key.clone(), value);
            }
        }
        map
    }

    pub(super) fn trace(&self, work: &mut Vec<Value>) {
        work.extend(self.values.values().cloned());
        work.extend(self.pending.values().filter_map(Pending::trace));
    }

    fn relink(&self, relink: &mut Relink<'_>) -> Option<Self> {
        let values = relink.map(&self.values);
        let mut pending = None;
        for (key, entry) in &self.pending {
            if let Some(link) = relink.link(&entry.link) {
                pending.get_or_insert_with(|| self.pending.clone()).insert(
                    key.clone(),
                    Pending {
                        link,
                        index: entry.index,
                    },
                );
            }
        }
        if values.is_none() && pending.is_none() {
            return None;
        }
        Some(Self {
            values: values.unwrap_or_else(|| self.values.clone()),
            pending: pending.unwrap_or_else(|| self.pending.clone()),
        })
    }
}

#[derive(Clone)]
pub(super) struct Frame {
    id: u64,
    pub(super) bindings: Bindings,
}

impl Frame {
    pub(super) fn relink(&self, relink: &mut Relink<'_>) -> Option<Self> {
        let bindings = self.bindings.relink(relink)?;
        Some(Self {
            id: self.id,
            bindings,
        })
    }
}

// r[impl observation.identity]
#[derive(Clone, Default)]
pub(super) struct Locals(Option<Rc<FrameLink>>);

#[derive(Clone)]
struct FrameLink {
    frame: Frame,
    parent: Locals,
}

impl Locals {
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn back(&self) -> Option<&Frame> {
        self.0.as_ref().map(|link| &link.frame)
    }

    fn back_mut(&mut self) -> Option<&mut Frame> {
        self.0.as_mut().map(|link| &mut Rc::make_mut(link).frame)
    }

    pub(super) fn push_back(&mut self, frame: Frame) {
        let parent = self.clone();
        self.0 = Some(Rc::new(FrameLink { frame, parent }));
    }

    pub(super) fn inner_first(&self) -> impl Iterator<Item = &Frame> {
        std::iter::successors(self.0.as_deref(), |link| link.parent.0.as_deref())
            .map(|link| &link.frame)
    }

    pub(super) fn relink(&self, relink: &mut Relink<'_>) -> Option<Self> {
        let link = self.0.as_ref()?;
        let parent = link.parent.relink(relink);
        let frame = link.frame.relink(relink);
        if parent.is_none() && frame.is_none() {
            return None;
        }
        let mut locals = parent.unwrap_or_else(|| link.parent.clone());
        locals.push_back(frame.unwrap_or_else(|| link.frame.clone()));
        Some(locals)
    }
}

#[derive(Clone)]
pub(super) struct ScopeKey(Weak<Root>, Option<Weak<FrameLink>>);
impl ScopeKey {
    pub fn live(&self) -> bool {
        self.0.strong_count() > 0 && self.1.as_ref().is_none_or(|frame| frame.strong_count() > 0)
    }

    pub fn matches(&self, scope: &Scope) -> bool {
        self.0.as_ptr() == Rc::as_ptr(&scope.root)
            && self.1.as_ref().map(Weak::as_ptr) == scope.locals.0.as_ref().map(Rc::as_ptr)
    }
}
impl Scope {
    pub(super) fn key(&self) -> ScopeKey {
        ScopeKey(
            Rc::downgrade(&self.root),
            self.locals.0.as_ref().map(Rc::downgrade),
        )
    }
}
// r[impl scope.root]
#[derive(Clone)]
pub struct Scope {
    execution_context: Option<Rc<dyn std::any::Any>>,
    pub(super) driver: Option<super::volatile::Driver>,
    pub(super) waiting: Option<Rc<super::volatile::Waitpoint>>,
    pub(super) updates: Option<super::volatile::Updates>,
    current_root: Option<Rc<dyn Fn() -> Option<Scope>>>,
    pub(super) registry: super::observation::Registry,
    pub(super) cursor: Option<Rc<super::observation::Cursor>>,
    root: Rc<Root>,
    pub(super) locals: Locals,
    pub(super) evaluation_depth: u8,
    pub(super) read_only: bool,
}

impl Scope {
    // r[impl value.boolean]
    // r[impl eval.gc-registry]
    pub fn initial() -> Self {
        // r[impl minds.skills]
        let language = im::ordmap! {
            Value::sym("description") => Value::String("info on the clave language".into()),
            Value::sym("body") => Value::String(include_str!("../../../../docs/spec/clave.md").into())
        };
        let model_options = crate::model_catalog::options();
        let bindings = builtins::bindings()
            .into_iter()
            .chain([
                ("true".to_owned(), Value::sym("true")),
                ("false".to_owned(), Value::sym("false")),
                ("mind/model-options".to_owned(), model_options.clone()),
                ("clave/models/options".to_owned(), model_options),
                (
                    "skills".to_owned(),
                    Value::Map(im::ordmap! {Value::sym("clave") => Value::Map(language)}),
                ),
            ])
            .chain([(GC_REGISTRY.to_owned(), Value::Map(OrdMap::new()))]);
        Self {
            root: Rc::new(Root::new(
                bindings
                    .map(|(name, value)| (Value::sym(name), value))
                    .collect(),
                None,
            )),
            execution_context: None,
            locals: Locals::default(),
            evaluation_depth: 0,
            read_only: false,
            driver: None,
            updates: None,
            current_root: None,
            waiting: None,
            registry: Default::default(),
            cursor: None,
        }
    }

    /// Invocation metadata is inherited by continuations and never stored in a root or captured in Lisp functions.
    pub fn with_execution_context<T: 'static>(mut self, context: T) -> Self {
        self.execution_context = Some(Rc::new(context));
        self
    }

    pub fn execution_context<T: 'static>(&self) -> Option<&T> {
        self.execution_context.as_ref()?.downcast_ref()
    }

    pub fn with_host_context<T: 'static>(mut self, context: T) -> Self {
        Rc::make_mut(&mut self.root).host_context = Some(Rc::new(context));
        self
    }

    pub fn host_context<T: 'static>(&self) -> Option<&T> {
        self.root.host_context.as_ref()?.downcast_ref()
    }

    /// Register a host External whose resolver may run inside read-only subscriptions.
    pub fn with_query_external(mut self, name: &str, value: Value) -> Result<Self, Fault> {
        let Value::External(_, resolver) = &value else {
            return Err("expected a query-readable External".into());
        };
        Rc::make_mut(&mut self.root)
            .query_readers
            .push_back(resolver.clone());
        self.with_binding(name, value)
    }

    pub(super) fn permits_reader(&self, resolver: &crate::value::Resolver) -> bool {
        self.root
            .query_readers
            .iter()
            .any(|known| Rc::ptr_eq(known, resolver))
    }

    pub fn is_preview(&self) -> bool {
        self.cursor
            .as_ref()
            .is_some_and(|cursor| cursor.is_preview())
    }

    /// Evaluate against this immutable snapshot without publishing speculative writes to its host.
    pub fn isolated(&self) -> Self {
        let mut scope = self.clone();
        scope.driver = None;
        scope.updates = None;
        scope.current_root = None;
        scope.waiting = None;
        scope.registry = Default::default();
        scope.cursor = None;
        scope
    }

    pub fn with_driver(mut self, driver: super::volatile::Driver) -> Self {
        self.driver = Some(driver);
        self
    }

    pub fn with_current_root(mut self, read: Rc<dyn Fn() -> Option<Scope>>) -> Self {
        self.current_root = Some(read);
        self
    }

    pub(super) fn current(&self) -> Option<Self> {
        self.current_root.as_ref().and_then(|read| read())
    }

    pub(super) fn refresh_from(&mut self, previous: &Scope) {
        if let Some(current) = self.current() {
            self.root = self.merge_updates(previous, &current).root;
        }
    }

    pub(super) fn snapshot_at_wait(&self) -> Self {
        let mut snapshot = self.clone();
        snapshot.waiting = None;
        snapshot.cursor = None;
        snapshot
    }

    pub(super) fn mark_wait(&self) -> Result<(), Fault> {
        if let Some(waiting) = &self.waiting {
            waiting.reached(self)?;
        }
        Ok(())
    }

    /// Install a host publication check for this execution and its continuations, before durable writes.
    pub fn guard_updates(
        mut self,
        check: impl Fn(&Scope, &Scope, &Scope) -> Result<Scope, Fault> + 'static,
    ) -> Self {
        let publish = self.updates.take();
        self.updates = Some(Rc::new(move |before, after| {
            let latest = before.current().unwrap_or_else(|| before.clone());
            let candidate = check(&latest, &before, &after)?;
            if let Some(publish) = &publish {
                publish(latest, candidate)?;
            }
            Ok(())
        }));
        self
    }

    pub fn with_updates(mut self, updates: super::volatile::Updates) -> Self {
        self.updates = Some(match self.updates.take() {
            Some(previous) => Rc::new(move |before, after| {
                previous(before.clone(), after.clone())?;
                updates(before, after)
            }),
            None => updates,
        });
        self
    }

    /// Detect an explicit write, including rebinding a global to its previous value.
    pub fn global_written_since(&self, before: &Scope, name: &str) -> bool {
        let key = Value::sym(name);
        self.root.writes.get(&key) != before.root.writes.get(&key)
    }

    /// Apply the globals written by a resumed computation to the latest host root.
    pub fn merge_updates(&self, before: &Scope, after: &Scope) -> Scope {
        let mut next = self.clone();
        if !before.same_root(after) {
            // An explicit write of the previous value must still win against an intervening rebind.
            for diff in before.root.writes.diff(&after.root.writes) {
                use im::ordmap::DiffItem;
                let root = Rc::make_mut(&mut next.root);
                match diff {
                    DiffItem::Add(key, stamp)
                    | DiffItem::Update {
                        new: (key, stamp), ..
                    } => {
                        if let Some(value) = after.root.bindings.get(key).and_then(Slot::ready) {
                            root.writes.insert(key.clone(), *stamp);
                            root.bindings.define(key.clone(), value);
                        }
                    }
                    DiffItem::Remove(key, _) => {
                        root.writes.remove(key);
                        root.bindings.values.remove(key);
                    }
                }
            }
        }
        next
    }

    pub(super) fn ready_binding(&self, name: &str) -> Option<Value> {
        let key = Value::sym(name);
        self.locals
            .inner_first()
            .find_map(|frame| frame.bindings.get(&key))
            .or_else(|| self.root.bindings.get(&key))
            .and_then(Slot::ready)
    }

    pub(super) fn at_wait(&self, blocked: &Scope) -> Self {
        let mut next = self.clone();
        next.root = blocked.root.clone();
        if let Some(original) = next.locals.back()
            && let Some(frame) = blocked.locals.inner_first().find(|f| f.id == original.id)
        {
            *next.locals.back_mut().unwrap() = frame.clone();
        }
        next
    }

    pub fn same_root(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.root, &other.root)
    }

    /// Compare immutable global and lexical environments retained by two evaluations.
    pub fn same_bindings(&self, other: &Self) -> bool {
        self.same_root(other)
            && match (&self.locals.0, &other.locals.0) {
                (Some(left), Some(right)) => Rc::ptr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
    }

    /// Inspect a committed global without invoking an External resolver.
    pub fn global(&self, name: &str) -> Option<Value> {
        self.root
            .bindings
            .get(&Value::sym(name))
            .and_then(|slot| slot.ready())
    }

    pub(super) fn global_bindings(&self) -> Value {
        Value::Map(self.root.bindings.snapshot())
    }

    pub(super) fn replace_global(mut self, name: Value, value: Value) -> Result<Self, Fault> {
        if self.read_only || self.is_preview() {
            return Err("cannot edit state during a query or preview".into());
        }
        Rc::make_mut(&mut self.root).define(name, value);
        Ok(self)
    }

    /// Install a host binding in the root while preserving any earlier root.
    pub fn with_binding(mut self, name: impl Into<String>, value: Value) -> Result<Self, Fault> {
        if self.read_only {
            return Err("query cannot write a global binding".into());
        }
        let name = name.into();
        let key = Value::sym(name.clone());
        // r[impl writer.host-symbol]
        let value = match value {
            Value::PreviewNative(_, native) => Value::PreviewNative(name, native),
            Value::Native(_, native) => Value::Native(name, native),
            Value::Settling(_, source) => Value::Settling(name, source),
            Value::External(_, resolver) => Value::External(name, resolver),
            other => other,
        };
        Rc::make_mut(&mut self.root).define(key, value);
        Ok(self)
    }

    pub(super) fn push_frame(&mut self) {
        self.locals.push_back(Frame {
            id: fresh_id(),
            bindings: Bindings::default(),
        });
    }

    pub(super) fn bind_local(&mut self, name: &str, value: Value) -> Result<(), Fault> {
        let frame = self
            .locals
            .back_mut()
            .expect("function call must open a local frame");
        let key = Value::sym(name);
        frame.bindings.define(key, value);
        Ok(())
    }

    fn bindings(&self) -> &Bindings {
        self.locals
            .back()
            .map(|frame| &frame.bindings)
            .unwrap_or(&self.root.bindings)
    }

    fn bindings_mut(&mut self) -> &mut Bindings {
        if let Some(frame) = self.locals.back_mut() {
            &mut frame.bindings
        } else {
            &mut Rc::make_mut(&mut self.root).bindings
        }
    }

    pub(super) async fn lookup(self, name: &str) -> Result<(Self, Option<Value>), Fault> {
        let key = Value::sym(name);
        let slot = self
            .locals
            .inner_first()
            .find_map(|frame| frame.bindings.get(&key))
            .or_else(|| self.root.bindings.get(&key));
        match slot {
            Some(Slot::Ready(value)) => Ok((self, Some(value))),
            Some(Slot::Pending(pending)) => {
                let group = pending
                    .link
                    .group()
                    .ok_or("recursive binding is no longer available")?;
                // r[impl peek.private-initializer]
                let group =
                    if let Some(groups) = self.cursor.as_ref().and_then(|c| c.groups.as_ref()) {
                        groups
                            .borrow_mut()
                            .entry(group.id)
                            .or_insert_with(|| Rc::new((*group).clone()))
                            .clone()
                    } else {
                        group
                    };
                let (scope, value) = group.force(self, pending.index).await?;
                Ok((scope, Some(value)))
            }
            None => Ok((self, None)),
        }
    }

    // r[impl scope.let-value]
    // r[impl scope.recursion]
    // r[impl scope.forward]
    // r[impl scope.shadow]
    pub(super) async fn bind_group(mut self, forms: &[Value]) -> Outcome {
        if self.read_only && self.locals.is_empty() {
            return Err("query cannot write a global binding".into());
        }
        let mut seen = HashSet::new();
        let (pairs, remainder) = forms.as_chunks::<2>();
        if forms.is_empty() || !remainder.is_empty() {
            return Err("let expects one or more key and initializer pairs".into());
        }
        let mut names = Vec::with_capacity(pairs.len());
        let mut slots = Vec::with_capacity(pairs.len());
        for pair in pairs {
            let Value::Symbol(name) = pair[0].datum() else {
                return Err("let expects a symbol key".into());
            };
            if !seen.insert(name) {
                return Err(format!("duplicate binding {name}"));
            }
            names.push(Value::sym(name));
            slots.push(State::Pending(pair[1].clone()));
        }
        let group = Rc::new(Group {
            id: fresh_id(),
            frame: self.locals.back().map(|frame| frame.id),
            names,
            slots: RefCell::new(slots),
            declaration: RefCell::new(Some(self.locals.clone())),
            dependencies: RefCell::default(),
        });
        let preview_groups = self.cursor.as_ref().and_then(|c| c.groups.clone());
        if let Some(groups) = &preview_groups {
            groups.borrow_mut().insert(group.id, group.clone());
        }
        group.install(&mut self);
        for index in 0..group.names.len() {
            (self, _) = group.force(self, index).await?;
        }
        if let Some(groups) = preview_groups {
            groups.borrow_mut().remove(&group.id);
        }
        group.declaration.borrow_mut().take();
        let mut restore = Relink::restore();
        for (name, state) in group.names.iter().zip(group.slots.borrow().iter()) {
            let State::Ready(value) = state else {
                unreachable!()
            };
            let value = group.restore(value.clone(), &mut restore);
            if let Some(frame) = self.locals.back_mut() {
                frame.bindings.define(name.clone(), value);
            } else {
                Rc::make_mut(&mut self.root).define(name.clone(), value);
            }
        }
        let map = self.bindings().snapshot();
        Ok((self, Value::Map(map)))
    }

    // r[impl gc.root]
    // r[impl gc.trace]
    // r[impl gc.map]
    // r[impl eval.gc-registry]
    pub(super) fn collect(mut self) -> Outcome {
        if self.read_only {
            return Err("query cannot collect globals".into());
        }
        let registry = Value::sym(GC_REGISTRY);
        let value = self
            .root
            .bindings
            .get(&registry)
            .and_then(|slot| slot.ready());
        let Some(value @ Value::Map(_)) = value.map(Value::into_datum) else {
            return Err(format!("gc requires a registry map at {GC_REGISTRY}"));
        };
        let mut marked = OrdSet::unit(registry);
        let mut work = vec![value];
        let mut collections = trace::Collections::default();
        let mut functions = HashSet::new();
        let mut jobs = HashSet::new();
        work.extend(self.root.bindings.pending.keys().cloned());
        while let Some(value) = work.pop() {
            match value {
                key @ Value::Symbol(_) => {
                    if marked.insert(key.clone()).is_none()
                        && let Some(value) =
                            self.root.bindings.get(&key).and_then(|slot| slot.trace())
                    {
                        work.push(value);
                    }
                }
                Value::List(list) => {
                    collections.push_list(std::rc::Rc::unwrap_or_clone(list.values), &mut work)
                }
                Value::Source(form) => work.push(form.value.clone()),
                Value::Map(map) => collections.push_map(map, &mut work),
                Value::Function(function) if functions.insert(function.id()) => {
                    function.trace(&mut work)
                }
                Value::Volatile(job) if jobs.insert(job.id) => job.trace(&mut work),
                _ => {}
            }
        }
        let root = Rc::make_mut(&mut self.root);
        let discard: Vec<_> = root
            .bindings
            .values
            .keys()
            .filter(|key| !marked.contains(key))
            .cloned()
            .collect();
        for key in discard {
            root.writes.remove(&key);
            root.bindings.values.remove(&key);
        }
        Ok((self, Value::list([])))
    }
}

enum Slot {
    Ready(Value),
    Pending(Pending),
}

impl Slot {
    fn ready(self) -> Option<Value> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Pending(pending) => pending.ready(),
        }
    }

    fn trace(self) -> Option<Value> {
        match self {
            Self::Ready(value) => Some(value),
            Self::Pending(pending) => pending.trace(),
        }
    }
}

#[derive(Clone)]
struct Pending {
    link: GroupLink,
    index: usize,
}

impl Pending {
    fn ready(&self) -> Option<Value> {
        self.link.group()?.ready(self.index)
    }

    fn trace(&self) -> Option<Value> {
        let group = self.link.group()?;
        match &group.slots.borrow()[self.index] {
            State::Pending(value) | State::Ready(value) => Some(value.clone()),
            State::Running | State::Failed(_) => None,
        }
    }
}

#[derive(Clone)]
pub(super) enum GroupLink {
    Live {
        group: Rc<Group>,
        _dependencies: Rc<Vec<Rc<Group>>>,
    },
    StoredStrong(Rc<Group>),
    StoredWeak(Weak<Group>),
}

impl GroupLink {
    pub(super) fn group(&self) -> Option<Rc<Group>> {
        match self {
            Self::Live { group, .. } | Self::StoredStrong(group) => Some(group.clone()),
            Self::StoredWeak(group) => group.upgrade(),
        }
    }
}

#[derive(Clone)]
enum State {
    Pending(Value),
    Running,
    Ready(Value),
    Failed(Fault),
}

#[derive(Clone)]
pub(super) struct Group {
    pub(super) id: u64,
    frame: Option<u64>,
    names: Vec<Value>,
    slots: RefCell<Vec<State>>,
    declaration: RefCell<Option<Locals>>,
    dependencies: RefCell<HashMap<u64, Weak<Group>>>,
}

impl Group {
    fn install(self: &Rc<Self>, scope: &mut Scope) {
        let bindings = scope.bindings_mut();
        let link = GroupLink::Live {
            group: self.clone(),
            _dependencies: Rc::default(),
        };
        for (index, name) in self.names.iter().enumerate() {
            bindings.reserve(
                name.clone(),
                Pending {
                    link: link.clone(),
                    index,
                },
            );
        }
    }

    fn ready(&self, index: usize) -> Option<Value> {
        match &self.slots.borrow()[index] {
            State::Ready(value) => Some(self.restore(value.clone(), &mut Relink::restore())),
            _ => None,
        }
    }

    fn restore(&self, value: Value, relink: &mut Relink<'_>) -> Value {
        if self.frame.is_none() || self.declaration.borrow().is_some() {
            return value;
        }
        relink.value(&value).unwrap_or(value)
    }

    // r[impl eval.recursive-storage]
    pub(super) fn store_link(&self, group: Rc<Group>) -> GroupLink {
        self.dependencies
            .borrow_mut()
            .insert(group.id, Rc::downgrade(&group));
        // An initializing group can acquire a link back to this group. Completed groups have fixed edges.
        let complete = group.declaration.borrow().is_none();
        if complete {
            GroupLink::StoredStrong(group)
        } else {
            GroupLink::StoredWeak(Rc::downgrade(&group))
        }
    }

    pub(super) fn restore_link(self: Rc<Self>) -> GroupLink {
        let mut seen = HashSet::from([self.id]);
        let mut dependencies = Vec::new();
        let mut work: Vec<_> = self
            .dependencies
            .borrow()
            .values()
            .filter_map(Weak::upgrade)
            .collect();
        while let Some(group) = work.pop() {
            if seen.insert(group.id) {
                work.extend(
                    group
                        .dependencies
                        .borrow()
                        .values()
                        .filter_map(Weak::upgrade),
                );
                dependencies.push(group);
            }
        }
        GroupLink::Live {
            group: self,
            _dependencies: Rc::new(dependencies),
        }
    }

    // r[impl eval.forward-context]
    async fn force(self: &Rc<Self>, mut scope: Scope, index: usize) -> Outcome {
        let state = self.slots.borrow()[index].clone();
        let initializer = match state {
            State::Pending(initializer) => initializer,
            State::Ready(value) => return Ok((scope, self.restore(value, &mut Relink::restore()))),
            State::Running => {
                return Err(format!(
                    "eager binding cycle at {}",
                    crate::print(&self.names[index])
                ));
            }
            State::Failed(fault) => return Err(fault),
        };
        self.slots.borrow_mut()[index] = State::Running;
        let declaration = self
            .declaration
            .borrow()
            .clone()
            .expect("pending group must have a declaration");
        let foreign = scope.locals.back().map(|frame| frame.id) != self.frame;
        let caller = foreign.then(|| {
            let locals = std::mem::replace(&mut scope.locals, declaration);
            if !scope.locals.is_empty() {
                self.install(&mut scope);
            }
            locals
        });
        let evaluation =
            if scope.waiting.is_some() && !scope.cursor.as_ref().is_some_and(|c| c.is_preview()) {
                super::volatile::initialize(scope, initializer).await
            } else {
                evaluate(scope, initializer).await
            };
        match evaluation {
            Ok((mut scope, value)) => {
                let value = match value {
                    Value::Symbol(_) => value.identify_code(),
                    value => value,
                };
                let stored = if self.frame.is_some() {
                    Relink::store(self)
                        .value(&value)
                        .unwrap_or_else(|| value.clone())
                } else {
                    value.clone()
                };
                self.slots.borrow_mut()[index] = State::Ready(stored.clone());
                if let Some(caller) = caller {
                    scope.locals = caller;
                }
                Ok((scope, stored))
            }
            Err(fault) => {
                self.slots.borrow_mut()[index] = State::Failed(fault.clone());
                Err(fault)
            }
        }
    }
}

impl Scope {
    pub(super) fn raw_host(&self, key: &Value) -> Result<Value, Fault> {
        self.root
            .bindings
            .get(key)
            .and_then(Slot::ready)
            .filter(|value| {
                matches!(
                    value,
                    Value::Native(..)
                        | Value::PreviewNative(..)
                        | Value::External(..)
                        | Value::Settling(..)
                )
            })
            .ok_or_else(|| format!("expected registered host binding {}", crate::print(key)))
    }
}

impl Frame {
    pub(super) fn source_bindings(&self) -> Result<OrdMap<Value, Value>, Fault> {
        let map = self.bindings.snapshot();
        if map.len() != self.bindings.values.len() + self.bindings.pending.len() {
            return Err("cannot save uninitialized lexical binding".into());
        }
        Ok(map)
    }

    pub(super) fn from_source(
        group: &Rc<Group>,
        names: Vec<(Value, usize)>,
    ) -> Result<Self, Fault> {
        let mut bindings = Bindings::default();
        for (name, index) in names {
            if !matches!(name, Value::Symbol(_)) || bindings.pending.contains_key(&name) {
                return Err("invalid saved lexical binding name".into());
            }
            bindings.reserve(
                name,
                Pending {
                    link: GroupLink::StoredWeak(Rc::downgrade(group)),
                    index,
                },
            );
        }
        Ok(Self {
            id: fresh_id(),
            bindings,
        })
    }
}

impl Group {
    // The table owns captured values. Stored closures point back weakly, just like recursive let slots.
    pub(super) fn source_table() -> Rc<Self> {
        Rc::new(Self {
            id: fresh_id(),
            frame: Some(fresh_id()),
            names: Vec::new(),
            slots: RefCell::default(),
            declaration: RefCell::default(),
            dependencies: RefCell::default(),
        })
    }

    pub(super) fn finish_source(&self, captures: Vec<Value>, root: Value) -> Value {
        if captures.is_empty() {
            return root;
        }
        self.slots
            .replace(captures.into_iter().map(State::Ready).collect());
        self.restore(root, &mut Relink::restore())
    }
}

fn upgrade_legacy_predicates(values: &mut OrdMap<Value, Value>) {
    let type_of = Value::sym("type-of");
    if !values.contains_key(&type_of) {
        return;
    }
    let mut added = Vec::new();
    for (name, native) in builtins::predicate_bindings() {
        let key = Value::sym(name);
        if !values.contains_key(&key) {
            values.insert(key.clone(), native);
            added.push(key);
        }
    }
    if let Some(Value::Map(keep)) = values.get_mut(&Value::sym(GC_REGISTRY))
        && let Some(Value::List(core)) = keep.get_mut(&Value::String("core".into()))
        && core.contains(&type_of)
    {
        core.extend(added);
    }
}

impl Scope {
    /// Serialize the committed root bindings.
    // r[impl cli.state]
    pub fn write_state(&self) -> Result<String, Fault> {
        crate::write_source(&self.state_value())
    }

    pub(super) fn state_value(&self) -> Value {
        Value::Map(im::ordmap! {
            Value::sym("bindings") => Value::Map(self.root.bindings.snapshot()),
            Value::sym("version") => Value::num(3.0)
        })
    }

    /// Reconstruct a committed root. The host scope supplies named handles during decoding.
    // r[impl cli.state]
    pub fn load_state(host: &Scope, source: &str) -> Result<Self, Fault> {
        Self::load_state_versioned(host, source).map(|(scope, _)| scope)
    }

    /// Return the envelope version so the host can migrate its own bundled bindings once.
    pub fn load_state_versioned(host: &Scope, source: &str) -> Result<(Self, u8), Fault> {
        Self::from_envelope(host, crate::load_source(host, source)?)
    }

    pub fn from_revision(host: &Scope, definitions: Value, root: Value) -> Result<Self, Fault> {
        let state = super::source::restore(host, &[definitions, root])?;
        Self::from_envelope(host, state).map(|(scope, _)| scope)
    }

    fn from_envelope(host: &Scope, value: Value) -> Result<(Self, u8), Fault> {
        let Value::Map(mut state) = value else {
            return Err("expected a state map".into());
        };
        let Some(Value::Map(mut values)) = state.remove(&Value::sym("bindings")) else {
            return Err("expected a bindings map".into());
        };
        let version = match state.remove(&Value::sym("version")) {
            None => {
                upgrade_legacy_predicates(&mut values);
                1
            }
            Some(version) if version == Value::num(2.0) => 2,
            Some(version) if version == Value::num(3.0) => 3,
            Some(_) => return Err("unknown state version".into()),
        };
        // Older roots carry a list of reserved binding names.
        if let Some(legacy) = state.remove(&Value::sym("locks"))
            && !matches!(legacy, Value::List(names) if names.iter().all(|v| matches!(v, Value::Symbol(_))))
        {
            return Err("invalid legacy locks list".into());
        }
        if !state.is_empty() || !values.keys().all(|key| matches!(key, Value::Symbol(_))) {
            return Err("invalid state fields or binding names".into());
        }
        Ok((
            Self {
                root: Rc::new(Root {
                    query_readers: host.root.query_readers.clone(),
                    ..Root::new(values, host.root.host_context.clone())
                }),
                execution_context: None,
                locals: Locals::default(),
                evaluation_depth: 0,
                read_only: false,
                driver: host.driver.clone(),
                updates: host.updates.clone(),
                current_root: host.current_root.clone(),
                waiting: None,
                registry: Default::default(),
                cursor: None,
            },
            version,
        ))
    }
}

#[cfg(test)]
mod updates {
    use super::*;

    #[test]
    fn an_explicit_write_of_the_same_value_wins_against_an_intervening_rebind() {
        let original = Scope::initial().with_binding("x", Value::num(1.)).unwrap();
        let concurrent = original.clone().with_binding("x", Value::num(2.)).unwrap();
        let (after, _) =
            futures::executor::block_on(super::super::run(original.clone(), "(let x 1)")).unwrap();
        assert_eq!(
            concurrent.merge_updates(&original, &after).global("x"),
            Some(Value::num(1.))
        );
    }
}

#[cfg(test)]
mod previews {
    use super::*;

    // r[verify peek.private-initializer]
    #[test]
    fn a_fault_in_a_speculative_forward_reference_leaves_its_initializer_pending() {
        futures::executor::block_on(async {
            let mut scope = Scope::initial();
            let group = Rc::new(Group {
                id: fresh_id(),
                frame: None,
                names: vec![Value::sym("x")],
                slots: RefCell::new(vec![State::Pending(Value::sym("x"))]),
                declaration: RefCell::new(Some(scope.locals.clone())),
                dependencies: Default::default(),
            });
            group.install(&mut scope);
            for form in ["x", "(peek x)"] {
                let result = super::super::inspect(scope.clone(), crate::read(form).unwrap()).await;
                assert_eq!(result.err().as_deref(), Some("eager binding cycle at x"));
                assert!(matches!(group.slots.borrow()[0], State::Pending(_)));
            }
            assert_eq!(
                evaluate(scope, Value::sym("x")).await.err().as_deref(),
                Some("eager binding cycle at x")
            );
            assert!(matches!(group.slots.borrow()[0], State::Failed(_)));
        })
    }
}
