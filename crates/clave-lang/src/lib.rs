#![recursion_limit = "256"]
//! Clave language definition. Start with Value, then evaluate, then function calls.
// r[impl error.abort]
mod error;
pub use error::Error;
// r[impl eval.transaction]
mod eval;
// r[impl eval.namespace]
mod registry;
pub use registry::{initial, now, random_id, restored_native, stock, stock_primitives};
// r[impl eval.uneval]
pub mod source;
// r[impl function.arguments]
mod function;
// r[impl host.native]
mod primitive;
pub use eval::{Step, Stop};
pub use primitive::{Arity, Call, Handler, NativeEffect, Primitive, SyntaxValidator};
// r[impl value.predicate-inspection]
mod analysis;
// r[impl locks.entries]
mod object;
// r[impl reader.form]
mod reader;
// r[impl scope.root]
mod scope;
// r[impl form.quasiquote]
mod template;
// r[impl value.variants]
mod value;

pub use eval::{evaluate, evaluate_read_only, force};
pub use function::{reserve_function_id, restore_function};
pub use object::{Authority, Object};
pub use reader::{print, read};
pub use scope::{Bindings, Host, Scope};
pub use value::*;

// r[impl interpreter.readers]
mod interpreter;
pub use interpreter::Interpreter;

#[cfg(any(test, feature = "proptest"))]
// r[verify value.variants]
pub mod arbitrary;
#[cfg(test)]
#[path = "../tests/lookup/properties.rs"]
// r[verify eval.namespace]
mod lookup_properties;
