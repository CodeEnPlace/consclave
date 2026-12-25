use crate::{Bindings, Scope};
use futures::future::BoxFuture;
use im::Vector;
pub use iroh_base::PublicKey;
use ordered_float::OrderedFloat;
use std::{cmp::Ordering, fmt, sync::Arc};

use crate::Error;
// r[impl eval.transaction]
pub type Outcome = Result<(Scope, Value), Error>;
// r[impl host.native]
pub type NativeFn = fn(Scope, Vec<Value>) -> BoxFuture<'static, Outcome>;

// r[impl volatile.alias]
// r[impl volatile.demand]
/// The kernel owns the sample stream. Cloning a value observes the same call.
pub trait Pending: Send + Sync {
    // r[impl volatile.alias]
    fn id(&self) -> u64;
    // r[impl volatile.demand]
    fn sample(&self) -> Result<Option<Value>, Error>;
    // r[impl value.volatile]
    fn finished(&self) -> bool;
    // r[impl volatile.demand]
    fn read(&self, preview: bool) -> BoxFuture<'static, Result<Value, Error>>;
}

// r[impl value.variants]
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
    Volatile(Arc<dyn Pending>),
}

// r[impl value.variants]
impl Value {
    // r[impl value.variants]
    pub fn sym(name: impl Into<String>) -> Self {
        Self::Symbol(name.into())
    }
    // r[impl value.variants]
    pub fn num(number: f64) -> Self {
        Self::Number(number.into())
    }
    // r[impl value.variants]
    pub fn list(items: impl IntoIterator<Item = Value>) -> Self {
        Self::List(items.into_iter().collect())
    }

    // r[impl value.plain]
    pub fn is_plain(&self) -> bool {
        match self {
            Self::Number(_) | Self::String(_) | Self::Symbol(_) | Self::Blob(_) => true,
            Self::List(xs) => xs.iter().all(Self::is_plain),
            Self::Map(xs) => xs.entries.iter().all(|(k, v)| k.is_plain() && v.is_plain()),
            _ => false,
        }
    }

    // r[impl value.predicates]
    pub fn is_external(&self) -> bool {
        matches!(self, Self::ExternalQuery(..) | Self::ExternalMutation(..))
    }

    // r[impl value.volatile]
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

    // r[impl value.order]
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

// r[impl value.order]
// r[impl value.number-order]
// r[impl value.callable-order]
impl Ord for Value {
    // r[impl value.order]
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

// r[impl value.order]
impl PartialOrd for Value {
    // r[impl value.order]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
// r[impl value.order]
impl PartialEq for Value {
    // r[impl value.order]
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}
// r[impl value.order]
impl Eq for Value {}
// r[impl reader.roundtrip]
impl fmt::Debug for Value {
    // r[impl reader.roundtrip]
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&crate::print(self))
    }
}
