//! Persistent Clave interpreter and asynchronous host interface.
pub mod builtins;
pub mod eval;
mod layout;
pub mod model_catalog;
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
    published: std::rc::Rc<std::cell::RefCell<Scope>>,
}

impl Session {
    pub fn new(root: Scope) -> Self {
        use std::{cell::RefCell, rc::Rc};
        let published = Rc::new(RefCell::new(root.clone()));
        let updates = Rc::downgrade(&published);
        let current = updates.clone();
        let root = root
            .with_current_root(Rc::new(move || {
                current.upgrade().map(|root| root.borrow().clone())
            }))
            .with_updates(Rc::new(move |before, after| {
                if let Some(published) = updates.upgrade() {
                    let next = published.borrow().merge_updates(&before, &after);
                    published.replace(next);
                }
                Ok(())
            }));
        published.replace(root.clone());
        Self { root, published }
    }

    pub fn root(&self) -> &Scope {
        &self.root
    }

    /// Publish bindings, then deliver the terminal result. A settlement fault preserves published bindings.
    // r[impl error.abort]
    pub async fn submit(&mut self, source: &str) -> Result<Value, Value> {
        let tagged = |reason| Value::list([Value::sym("error"), Value::String(reason)]);
        self.root = self.published.borrow().clone();
        let form = read(source).map_err(tagged)?;
        let (next, value) = eval::submit(self.root.clone(), form)
            .await
            .map_err(tagged)?;
        self.published.replace(next.clone());
        self.root = next;
        let result = eval::settle(value).await;
        self.root = self.published.borrow().clone();
        result.map_err(tagged)
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new(Scope::initial())
    }
}
