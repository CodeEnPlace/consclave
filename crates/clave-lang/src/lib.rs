#![recursion_limit = "256"]
//! Clave language definition. Start with Value, then evaluate, then function calls.
mod error;
pub use error::Error;
mod eval;
mod function;
mod inspect;
mod object;
mod reader;
mod scope;
mod template;
mod value;

pub use eval::{evaluate, evaluate_read_only, force};
pub use function::restore_function;
pub use object::{Authority, Object};
pub use reader::{print, read};
pub use scope::{Bindings, Host, Scope};
pub use value::*;

mod interpreter;
pub use interpreter::Interpreter;
