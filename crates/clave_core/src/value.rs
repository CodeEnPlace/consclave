use crate::eval::{Function, Scope};
use futures::future::LocalBoxFuture;
use im::{OrdMap, Vector};
use ordered_float::OrderedFloat;
use std::{cmp::Ordering, fmt, rc::Rc};

pub type Fault = String;
pub type Outcome = Result<(Scope, Value), Fault>;
pub type NativeFn = fn(Scope, Vec<Value>) -> LocalBoxFuture<'static, Outcome>;
pub type Resolver = Rc<dyn Fn(Scope) -> LocalBoxFuture<'static, Result<Value, Fault>>>;

/// A host observation. A final sample remains fixed for the source's lifetime.
pub struct Sample {
    pub value: Value,
    pub volatile: bool,
}

// r[impl observation.cache]
pub trait SettlingSource {
    /// Read the current sample without starting work or waiting for progress.
    fn sample(&self) -> Result<Sample, Fault>;
    /// Subscribe to completion, including when the source has already settled.
    fn settled(&self) -> LocalBoxFuture<'static, Result<Value, Fault>>;
}

/// Relinking closure captures for recursive storage changes their Rust representation.
#[derive(Clone)]
pub struct SourceForm {
    pub(crate) identity: Rc<()>,
    pub(crate) value: Value,
}

impl std::ops::Deref for SourceForm {
    type Target = Value;
    fn deref(&self) -> &Value {
        &self.value
    }
}

/// Clones share an occurrence token. Editing a persistent list produces a fresh occurrence.
#[derive(Clone)]
pub struct List {
    pub(crate) values: Rc<Vector<Value>>,
    pub(crate) identity: Rc<()>,
}

impl From<Vector<Value>> for List {
    fn from(values: Vector<Value>) -> Self {
        Self {
            values: Rc::new(values),
            identity: Rc::new(()),
        }
    }
}
impl FromIterator<Value> for List {
    fn from_iter<I: IntoIterator<Item = Value>>(items: I) -> Self {
        Self::from(items.into_iter().collect::<Vector<_>>())
    }
}
impl IntoIterator for List {
    type Item = Value;
    type IntoIter = <Vector<Value> as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        Rc::unwrap_or_clone(self.values).into_iter()
    }
}
impl std::ops::Deref for List {
    type Target = Vector<Value>;
    fn deref(&self) -> &Self::Target {
        &self.values
    }
}
impl std::ops::DerefMut for List {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.identity = Rc::new(());
        Rc::make_mut(&mut self.values)
    }
}

// r[impl value.variants]
// r[impl value.persistence]
#[derive(Clone)]
pub enum Value {
    Number(OrderedFloat<f64>),
    Symbol(String),
    String(String),
    List(List),
    Map(OrdMap<Value, Value>),
    External(String, Resolver),
    Native(String, NativeFn),
    /// Host asserts the callback is safe to invoke on provisional arguments.
    PreviewNative(String, NativeFn),
    Function(Rc<Function>),
    Settling(String, Rc<dyn SettlingSource>),
    Source(Rc<SourceForm>),
    Volatile(Rc<crate::eval::Invocation>),
}

impl Value {
    // r[impl observation.identity]
    pub fn source(form: Value) -> Self {
        Self::Source(Rc::new(SourceForm {
            identity: Rc::new(()),
            value: form,
        }))
    }

    pub(crate) fn identify_code(self) -> Self {
        match self {
            Value::List(ref list) => Self::Source(Rc::new(SourceForm {
                identity: list.identity.clone(),
                value: self,
            })),
            Value::Symbol(_) => Self::source(self),
            value => value,
        }
    }

    pub fn datum(&self) -> &Value {
        match self {
            Value::Source(form) => form.datum(),
            value => value,
        }
    }

    pub fn into_datum(self) -> Value {
        match self {
            Value::Source(form) => Rc::unwrap_or_clone(form).value.into_datum(),
            value => value,
        }
    }

    pub fn sym(s: impl Into<String>) -> Self {
        Self::Symbol(s.into())
    }

    pub fn num(n: f64) -> Self {
        Self::Number(n.into())
    }

    pub fn list(xs: impl IntoIterator<Item = Value>) -> Self {
        Self::List(xs.into_iter().collect())
    }

    fn precedence(&self) -> u8 {
        match self {
            Self::Number(_) => 0,
            Self::Symbol(_) => 1,
            Self::String(_) => 2,
            Self::List(_) => 3,
            Self::Map(_) => 4,
            Self::Source(form) => form.precedence(),
            Self::External(..) | Self::Settling(..) => 5,
            Self::Native(..) | Self::PreviewNative(..) => 6,
            Self::Function(_) => 7,
            Self::Volatile(_) => 8,
        }
    }
}

// r[impl value.order]
// r[impl value.number-order]
// r[impl value.callable-order]
impl Ord for Value {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.datum(), other.datum()) {
            (Self::Number(left), Self::Number(right)) => left.cmp(right),
            (Self::Symbol(left), Self::Symbol(right))
            | (Self::String(left), Self::String(right))
            | (
                Self::External(left, _) | Self::Settling(left, _),
                Self::External(right, _) | Self::Settling(right, _),
            )
            | (
                Self::Native(left, _) | Self::PreviewNative(left, _),
                Self::Native(right, _) | Self::PreviewNative(right, _),
            ) => left.cmp(right),
            (Self::List(left), Self::List(right)) => left.cmp(right),
            (Self::Map(left), Self::Map(right)) => left.cmp(right),
            (Self::Volatile(left), Self::Volatile(right)) => left.id.cmp(&right.id),
            (Self::Function(left), Self::Function(right)) => left.id().cmp(&right.id()),
            _ => self.precedence().cmp(&other.precedence()),
        }
    }
}

impl PartialOrd for Value {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Value {}

impl fmt::Debug for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::print(self))
    }
}
