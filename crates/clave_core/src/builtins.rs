//! Native bindings installed in the initial scope.

mod collection;
mod text;

use crate::eval::{Scope, evaluate};
use crate::{Fault, NativeFn, Outcome, Value};
use futures::future::LocalBoxFuture;

fn primitives() -> Vec<(String, Value)> {
    macro_rules! native {
        ($name:literal, $operation:path) => {
            (
                $name,
                (|scope, forms| strict(scope, forms, $name, $operation)) as NativeFn,
            )
        };
    }

    let primitives = [
        native!("nand", nand),
        native!("<=", less_equal),
        native!("type-of", type_of),
        native!("-", subtract),
        native!("*", multiply),
        native!("/", divide),
        native!("floor", floor),
        ("list", list),
        native!("cons", collection::cons),
        native!("first", collection::first),
        native!("rest", collection::rest),
        native!("get", collection::get),
        native!("set", collection::set),
        native!("del", collection::del),
        native!("keys", collection::keys),
        native!("string->list", text::string_to_list),
        native!("list->string", text::list_to_string),
        native!("string->symbol", text::string_to_symbol),
        native!("symbol->string", text::symbol_to_string),
        native!("read", text::read),
        native!("print", text::print),
    ];
    preview_natives(primitives)
}

pub(crate) fn predicate_bindings() -> Vec<(String, Value)> {
    macro_rules! predicate {
        ($name:literal, $variant:ident) => {
            (
                concat!("clave/is-", $name),
                (|scope, forms| Predicate::$variant.inspect(scope, forms)) as NativeFn,
            )
        };
    }

    let predicates = [
        predicate!("number", Number),
        predicate!("symbol", Symbol),
        predicate!("string", String),
        predicate!("list", List),
        predicate!("map", Map),
        predicate!("native", Native),
        predicate!("function", Function),
        predicate!("macro", Macro),
        predicate!("external", External),
        predicate!("volatile", Volatile),
    ];
    preview_natives(predicates)
}

fn preview_natives<const N: usize>(entries: [(&str, NativeFn); N]) -> Vec<(String, Value)> {
    entries
        .into_iter()
        .map(|(name, function)| {
            (
                name.to_owned(),
                Value::PreviewNative(name.to_owned(), function),
            )
        })
        .collect()
}

pub fn bindings() -> Vec<(String, Value)> {
    let mut bindings = primitives();
    bindings.extend(predicate_bindings());
    bindings.extend(crate::eval::meta_bindings());
    bindings
}

#[derive(Clone, Copy, PartialEq)]
enum Predicate {
    Number,
    Symbol,
    String,
    List,
    Map,
    Native,
    Function,
    Macro,
    External,
    Volatile,
}

// r[impl value.predicate-inspection] r[impl value.predicates]
impl Predicate {
    fn inspect(self, scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
        Box::pin(async move {
            let [form] =
                <[Value; 1]>::try_from(forms).map_err(|_| "predicate expects one operand")?;
            let (scope, value) =
                crate::eval::evaluate_result(scope, form, crate::eval::Demand::OuterHandle).await?;
            let matched = self.matches(value)?;
            Ok((scope, Value::sym(if matched { "true" } else { "false" })))
        })
    }

    fn matches(self, mut value: Value) -> Result<bool, Fault> {
        loop {
            return Ok(match value.datum() {
                Value::Volatile(invocation) => match invocation.terminal() {
                    None => self == Self::Volatile,
                    Some(Err(_)) => false,
                    Some(Ok(result)) => {
                        value = result;
                        continue;
                    }
                },
                Value::Settling(_, source) => {
                    self == Self::External || (self == Self::Volatile && source.sample()?.volatile)
                }
                Value::External(..) => self == Self::External,
                Value::Symbol(_) => self == Self::Symbol,
                Value::Number(_) => self == Self::Number,
                Value::String(_) => self == Self::String,
                Value::List(_) => self == Self::List,
                Value::Map(_) => self == Self::Map,
                Value::Native(..) | Value::PreviewNative(..) => self == Self::Native,
                Value::Function(f) => {
                    self == Self::Function || (self == Self::Macro && f.is_macro())
                }
                Value::Source(_) => unreachable!("datum unwraps source metadata"),
            });
        }
    }
}

// r[impl host.native]
// r[impl primitive.operands]
// r[impl error.abort]
fn strict<const N: usize>(
    scope: Scope,
    forms: Vec<Value>,
    name: &'static str,
    operation: fn([Value; N]) -> Result<Value, Fault>,
) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        if forms.len() != N {
            return Err(format!(
                "{name}: expected {N} operand(s), got {}",
                forms.len()
            ));
        }
        let (scope, values) = operands(scope, forms).await?;
        let Ok(values) = values.try_into() else {
            unreachable!("evaluation produces one value per operand");
        };
        let value = operation(values).map_err(|reason| format!("{name}: {reason}"))?;
        Ok((scope, value))
    })
}

// r[impl primitive.operands]
async fn operands(scope: Scope, forms: Vec<Value>) -> Result<(Scope, Vec<Value>), Fault> {
    let mut scope = scope;
    let mut values = Vec::with_capacity(forms.len());
    for form in forms {
        let (next, value) = evaluate(scope, form).await?;
        scope = next;
        values.push(value);
    }
    Ok((scope, values))
}

// r[impl builtin.collection]
// r[impl primitive.list]
fn list(scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        let (scope, values) = operands(scope, forms).await?;
        Ok((scope, Value::list(values)))
    })
}

fn number(value: Value) -> Result<f64, Fault> {
    match value.into_datum() {
        Value::Number(number) => Ok(number.into_inner()),
        _ => Err("expected a number".into()),
    }
}

fn boolean(value: Value) -> Result<bool, Fault> {
    match value.into_datum() {
        Value::Symbol(symbol) if symbol == "true" => Ok(true),
        Value::Symbol(symbol) if symbol == "false" => Ok(false),
        _ => Err("expected a boolean".into()),
    }
}

// r[impl error.result]
fn tagged(result: Result<Value, impl Into<String>>) -> Value {
    let (tag, payload) = match result {
        Ok(value) => ("ok", value),
        Err(reason) => ("error", Value::String(reason.into())),
    };
    Value::list([Value::sym(tag), payload])
}

// r[impl builtin.logic]
// r[impl primitive.logic]
fn nand([left, right]: [Value; 2]) -> Result<Value, Fault> {
    let left = boolean(left)?;
    let right = boolean(right)?;
    Ok(Value::sym(if left && right { "false" } else { "true" }))
}

// r[impl builtin.logic]
// r[impl primitive.logic]
fn less_equal([left, right]: [Value; 2]) -> Result<Value, Fault> {
    Ok(Value::sym(if left <= right { "true" } else { "false" }))
}

// r[impl builtin.logic]
// r[impl primitive.logic]
fn type_of([value]: [Value; 1]) -> Result<Value, Fault> {
    let name = match value.into_datum() {
        Value::Number(_) => "number",
        Value::Symbol(_) => "symbol",
        Value::String(_) => "string",
        Value::List(_) => "list",
        Value::Map(_) => "map",
        Value::Source(form) => return type_of([form.value.clone()]),
        Value::External(..) | Value::Settling(..) => "external",
        Value::Native(..) | Value::PreviewNative(..) => "native",
        Value::Function(_) => "function",
        Value::Volatile(_) => "volatile",
    };
    Ok(Value::sym(name))
}

// r[impl builtin.number]
// r[impl primitive.number]
fn subtract([left, right]: [Value; 2]) -> Result<Value, Fault> {
    Ok(Value::num(number(left)? - number(right)?))
}

// r[impl builtin.number]
// r[impl primitive.number]
fn multiply([left, right]: [Value; 2]) -> Result<Value, Fault> {
    Ok(Value::num(number(left)? * number(right)?))
}

// r[impl builtin.number]
// r[impl primitive.number]
fn divide([left, right]: [Value; 2]) -> Result<Value, Fault> {
    let dividend = number(left)?;
    let divisor = number(right)?;
    let quotient = if divisor == 0.0 {
        Err("division by zero")
    } else {
        Ok(Value::num(dividend / divisor))
    };
    Ok(tagged(quotient))
}

// r[impl builtin.number]
// r[impl primitive.number]
fn floor([value]: [Value; 1]) -> Result<Value, Fault> {
    Ok(Value::num(number(value)?.floor()))
}
