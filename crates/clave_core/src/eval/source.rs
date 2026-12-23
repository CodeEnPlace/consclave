//! Source expressions and a flat object table for shared values and recursive captures.
mod decode;
mod encode;

use super::{Scope, forms::quote};
use crate::{Fault, Value};

/// Write a reconstructing expression using the default width of 80 columns.
// r[impl writer.source]
pub fn write_source(value: &Value) -> Result<String, Fault> {
    write_source_with_width(value, 80)
}

/// Write one reconstructing expression at the requested target width.
// r[impl writer.layout]
pub fn write_source_with_width(value: &Value, width: usize) -> Result<String, Fault> {
    Ok(crate::layout::render(&encode::source(value)?, width))
}

/// Load one writer expression against this scope's host registrations, without resolving Externals.
// r[impl writer.host-symbol]
pub fn load_source(scope: &Scope, source: &str) -> Result<Value, Fault> {
    let form = crate::read(source)?;
    match &form {
        Value::Symbol(_) => scope.raw_host(&form),
        Value::List(items) if !items.is_empty() => {
            let args: Vec<_> = items.iter().skip(1).cloned().collect();
            match &items[0] {
                Value::Symbol(s) if s == "restore-value" => restore(scope, &args),
                Value::Symbol(s) if s == "quote" && args.len() == 1 => Ok(args[0].clone()),
                Value::Symbol(s) if s == "fn" || s == "macro" => super::Function::from_source(
                    form,
                    Default::default(),
                    Default::default(),
                    super::fresh_id(),
                ),
                _ => Err("expected a saved Clave value".into()),
            }
        }
        _ => Ok(form),
    }
}

pub(super) use decode::restore;

fn tagged(name: &str, args: impl IntoIterator<Item = Value>) -> Value {
    Value::list(std::iter::once(Value::sym(name)).chain(args))
}

pub use encode::RevisionEncoder;
pub(super) use encode::identity_source;
