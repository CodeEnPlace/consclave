//! A call reads captured locals first and current globals second.
use crate::{Error, Value};
use im::OrdMap;
use std::sync::Arc;
pub type Bindings = OrdMap<String, Value>;
#[derive(Clone, Default)]
pub struct Scope {
    pub globals: crate::Object,
    pub authority: crate::Authority,
    pub locals: Bindings,
    pub local_frame: bool,
    pub inspect: bool,
    pub host: Option<Arc<dyn Host>>,
}

pub trait Host: Send + Sync {
    fn call(&self, external: &Value, args: Vec<Value>) -> Result<Value, Error>;
    fn pure_native(&self, name: &str) -> bool;
}

impl Scope {
    pub fn bind_global(&mut self, key: &str, value: Value) -> Result<(), Error> {
        if self.inspect {
            return Err(Error::ReadOnly("global binding in read-only evaluation"));
        }
        self.globals.set(Value::sym(key), value, self.authority)
    }

    pub fn lookup(&self, name: &str) -> Option<&Value> {
        self.locals
            .get(name)
            .or_else(|| self.globals.entries.get(&Value::sym(name)))
    }
}
