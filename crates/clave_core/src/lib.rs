//! Persistent Clave interpreter and asynchronous host interface.
pub mod builtins;
pub mod eval;
mod layout;
pub mod reader;
pub mod value;
pub use eval::{Scope, evaluate, load_source, write_source, write_source_with_width};
pub use layout::format_reply;
pub use reader::{print, read};
pub use value::*;

/// Clave source for the standard prelude, also available as `prelude.clave` in the distribution.
// r[impl prelude.derived] r[impl form.do] r[impl prelude.library]
// r[impl prelude.append] r[impl prelude.list-aliases]
// r[impl prelude.get-or] r[impl prelude.string-append]
// r[impl prelude.comment] r[impl prelude.if] r[impl prelude.sequences]
// r[impl error.chain] r[impl prelude.chain-syntax]
pub const PRELUDE: &str = include_str!("../../../prelude.clave");

/// In-memory host retaining the last committed top-level scope.
pub struct Session {
    root: Scope,
}

impl Session {
    pub fn new(root: Scope) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Scope {
        &self.root
    }

    /// Evaluate one form, committing only on success. An abort returns a tagged Clave error.
    // r[impl error.abort]
    pub async fn submit(&mut self, source: &str) -> Result<Value, Value> {
        let (next, value) = eval::run(self.root.clone(), source)
            .await
            .map_err(|reason| Value::list([Value::sym("error"), Value::String(reason)]))?;
        self.root = next;
        Ok(value)
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new(Scope::initial())
    }
}
