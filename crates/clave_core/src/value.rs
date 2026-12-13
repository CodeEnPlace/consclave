use crate::eval::{Function, Scope};
use futures::future::LocalBoxFuture;
use im::{OrdMap, Vector};
use ordered_float::OrderedFloat;
use std::{cmp::Ordering, fmt, rc::Rc};

pub type Fault = String;
pub type Outcome = Result<(Scope, Value), Fault>;
pub type NativeFn = fn(Scope, Vec<Value>) -> LocalBoxFuture<'static, Outcome>;
pub type Resolver = Rc<dyn Fn(Scope) -> LocalBoxFuture<'static, Result<Value, Fault>>>;

// r[impl value.variants]
// r[impl value.persistence]
#[derive(Clone)]
pub enum Value {
    Number(OrderedFloat<f64>),
    Symbol(String),
    String(String),
    List(Vector<Value>),
    Map(OrdMap<Value, Value>),
    External(String, Resolver),
    Native(String, NativeFn),
    Function(Rc<Function>),
}

impl Value {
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
            Self::External(_, _) => 5,
            Self::Native(_, _) => 6,
            Self::Function(_) => 7,
        }
    }
}

// r[impl value.order]
// r[impl value.number-order]
// r[impl value.callable-order]
impl Ord for Value {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.cmp(right),
            (Self::Symbol(left), Self::Symbol(right))
            | (Self::String(left), Self::String(right))
            | (Self::External(left, _), Self::External(right, _))
            | (Self::Native(left, _), Self::Native(right, _)) => left.cmp(right),
            (Self::List(left), Self::List(right)) => left.cmp(right),
            (Self::Map(left), Self::Map(right)) => left.cmp(right),
            (Self::Function(left), Self::Function(right)) => {
                Rc::as_ptr(left).addr().cmp(&Rc::as_ptr(right).addr())
            }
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
