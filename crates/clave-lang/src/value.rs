use crate::{Bindings, Scope};
use futures::future::LocalBoxFuture;
use im::Vector;
pub use iroh_base::PublicKey;
use ordered_float::OrderedFloat;
use std::{cmp::Ordering, fmt, rc::Rc};

pub type Fault = String;
pub type Outcome = Result<(Scope, Value), Fault>;
pub type NativeFn = fn(Scope, Vec<Value>) -> LocalBoxFuture<'static, Outcome>;

/// The kernel owns the sample stream. Cloning a value observes the same call.
pub trait Pending {
    fn id(&self) -> u64;
    fn sample(&self) -> Result<Option<Value>, Fault>;
    fn finished(&self) -> bool;
    fn read(&self, preview: bool) -> LocalBoxFuture<'static, Result<Value, Fault>>;
}

#[derive(Clone)]
pub enum Value {
    Number(OrderedFloat<f64>),
    Symbol(String),
    String(String),
    List(Vector<Value>),
    Map(crate::Object),
    Blob([u8; 8]),
    ExternalQuery(PublicKey, Vector<String>),
    ExternalMutation(PublicKey, Vector<String>),
    Native(String, NativeFn),
    Function {
        id: u64,
        parameters: Vector<Value>,
        body: Vector<Value>,
        captures: Bindings,
        is_macro: bool,
    },
    Volatile(Rc<dyn Pending>),
}

impl Value {
    pub fn sym(name: impl Into<String>) -> Self {
        Self::Symbol(name.into())
    }
    pub fn num(number: f64) -> Self {
        Self::Number(number.into())
    }
    pub fn list(items: impl IntoIterator<Item = Value>) -> Self {
        Self::List(items.into_iter().collect())
    }

    pub fn is_plain(&self) -> bool {
        match self {
            Self::Number(_) | Self::String(_) | Self::Symbol(_) | Self::Blob(_) => true,
            Self::List(xs) => xs.iter().all(Self::is_plain),
            Self::Map(xs) => xs.entries.iter().all(|(k, v)| k.is_plain() && v.is_plain()),
            _ => false,
        }
    }

    pub fn is_external(&self) -> bool {
        matches!(self, Self::ExternalQuery(..) | Self::ExternalMutation(..))
    }

    pub fn is_volatile(&self) -> bool {
        match self {
            Self::Volatile(call) => !call.finished(),
            Self::List(xs) => xs.iter().any(Self::is_volatile),
            Self::Map(xs) => xs
                .entries
                .iter()
                .any(|(k, v)| k.is_volatile() || v.is_volatile()),
            Self::Function { captures, .. } => captures.values().any(Self::is_volatile),
            _ => false,
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Number(_) => 0,
            Self::Symbol(_) => 1,
            Self::String(_) => 2,
            Self::List(_) => 3,
            Self::Map(_) => 4,
            Self::Blob(_) => 5,
            Self::ExternalQuery(..) => 6,
            Self::ExternalMutation(..) => 7,
            Self::Native(..) => 8,
            Self::Function { .. } => 9,
            Self::Volatile(_) => 10,
        }
    }
}

impl Ord for Value {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.cmp(b),
            (Self::Symbol(a), Self::Symbol(b))
            | (Self::String(a), Self::String(b))
            | (Self::Native(a, _), Self::Native(b, _)) => a.cmp(b),
            (Self::List(a), Self::List(b)) => a.cmp(b),
            (Self::Map(a), Self::Map(b)) => a.cmp(b),
            (Self::Blob(a), Self::Blob(b)) => a.cmp(b),
            (Self::ExternalQuery(a, p), Self::ExternalQuery(b, q))
            | (Self::ExternalMutation(a, p), Self::ExternalMutation(b, q)) => (a, p).cmp(&(b, q)),
            (Self::Function { id: a, .. }, Self::Function { id: b, .. }) => a.cmp(b),
            (Self::Volatile(a), Self::Volatile(b)) => a.id().cmp(&b.id()),
            _ => self.rank().cmp(&other.rank()),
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
