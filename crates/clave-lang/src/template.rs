//! Quasiquote preserves data and evaluates each unquote at its matching nesting level.
use crate::{Error, Scope, Value, eval::expression};
use futures::{FutureExt, future::BoxFuture};
use im::Vector;

// r[impl form.quasiquote]
fn operator(v: &Value) -> Option<&str> {
    let Value::List(xs) = v else { return None };
    match xs.front() {
        Some(Value::Symbol(s)) => Some(s),
        _ => None,
    }
}
// r[impl eval.quasiquote]
fn operand(v: &Value) -> Result<&Value, Error> {
    match v {
        Value::List(xs) if xs.len() == 2 => Ok(&xs[1]),
        _ => Err(Error::TypeMismatch("expected one template operand")),
    }
}
// r[impl form.quasiquote]
// r[impl eval.quasiquote]
pub(crate) fn expand<'a>(
    scope: &'a mut Scope,
    v: &'a Value,
    level: usize,
    ctx: crate::eval::Context,
) -> BoxFuture<'a, crate::eval::Step<Value>> {
    async move {
        ctx.check_depth()?;
        match operator(v) {
            Some("unquote") if level == 1 => {
                return expression(scope, operand(v)?, ctx.descend()).await;
            }
            Some("unquote-splicing") if level == 1 => {
                return Err(Error::InvalidArguments("splice requires a list element").into());
            }
            Some(op @ ("quasiquote" | "unquote" | "unquote-splicing")) => {
                let nested = if op == "quasiquote" {
                    level + 1
                } else {
                    level - 1
                };
                return Ok(Value::list([
                    Value::sym(op),
                    expand(scope, operand(v)?, nested, ctx.descend()).await?,
                ]));
            }
            _ => {}
        }
        match v {
            Value::List(xs) => {
                let mut out = Vector::new();
                for x in xs {
                    if level == 1 && operator(x) == Some("unquote-splicing") {
                        let Value::List(items) =
                            expression(scope, operand(x)?, ctx.descend()).await?
                        else {
                            return Err(Error::TypeMismatch("splice expects a list").into());
                        };
                        out.append(items);
                    } else {
                        out.push_back(expand(scope, x, level, ctx.descend()).await?);
                    }
                }
                Ok(Value::List(out))
            }
            Value::Map(obj) => {
                let mut out = crate::Object::default();
                for (k, v) in &obj.entries {
                    let key = expand(scope, k, level, ctx.descend()).await?;
                    if let Some(owner) = obj.owners.get(k) {
                        out.owners.insert(key.clone(), *owner);
                    }
                    out.entries
                        .insert(key, expand(scope, v, level, ctx.descend()).await?);
                }
                Ok(Value::Map(out))
            }
            _ => Ok(v.clone()),
        }
    }
    .boxed()
}
