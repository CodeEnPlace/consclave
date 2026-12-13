use crate::eval::Scope;
use futures::future::LocalBoxFuture;
use std::rc::Rc;
use im::{OrdMap, Vector};
use ordered_float::OrderedFloat;

pub type Fault = String;
pub type Outcome = Result<(Scope, Value), Fault>;
pub type NativeFn = fn(Scope, Vec<Value>) -> LocalBoxFuture<'static, Outcome>;
pub type Resolver = Rc<dyn Fn(Scope) -> LocalBoxFuture<'static, Result<Value, Fault>>>;

#[derive(Clone)]
pub enum Value {
    Number(OrderedFloat<f64>),
    Symbol(String),
    String(String),
    List(Vector<Value>),
    Map(OrdMap<Value, Value>),
    External(String, Resolver),
    Native(String, NativeFn),
    Function(Rc<crate::eval::Function>),
}
impl Value {
    pub fn sym(s: impl Into<String>) -> Self { Self::Symbol(s.into()) }
    pub fn num(n: f64) -> Self { Self::Number(n.into()) }
    pub fn list(xs: impl IntoIterator<Item=Value>) -> Self { Self::List(xs.into_iter().collect()) }
}
