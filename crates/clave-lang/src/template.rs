//! Quasiquote preserves data and evaluates each unquote at its matching nesting level.
use crate::{Error, Scope, Value, eval::expression};
use futures::{FutureExt, future::LocalBoxFuture};
use im::Vector;

fn operator(v: &Value) -> Option<&str> {
    let Value::List(xs) = v else { return None };
    match xs.front() {
        Some(Value::Symbol(s)) => Some(s),
        _ => None,
    }
}
fn operand(v: &Value) -> Result<&Value, Error> {
    match v {
        Value::List(xs) if xs.len() == 2 => Ok(&xs[1]),
        _ => Err(Error::TypeMismatch("expected one template operand")),
    }
}
pub(crate) fn expand<'a>(
    scope: &'a mut Scope,
    v: &'a Value,
    level: usize,
    depth: usize,
) -> LocalBoxFuture<'a, Result<Value, Error>> {
    async move {
        if depth >= 128 {
            return Err(Error::NestingLimit);
        }
        match operator(v) {
            Some("unquote") if level == 1 => {
                return expression(scope, operand(v)?, depth + 1).await;
            }
            Some("unquote-splicing") if level == 1 => {
                return Err(Error::InvalidArguments("splice requires a list element"));
            }
            Some(op @ ("quasiquote" | "unquote" | "unquote-splicing")) => {
                let nested = if op == "quasiquote" {
                    level + 1
                } else {
                    level - 1
                };
                return Ok(Value::list([
                    Value::sym(op),
                    expand(scope, operand(v)?, nested, depth + 1).await?,
                ]));
            }
            _ => {}
        }
        match v {
            Value::List(xs) => {
                let mut out = Vector::new();
                for x in xs {
                    if level == 1 && operator(x) == Some("unquote-splicing") {
                        let Value::List(items) = expression(scope, operand(x)?, depth + 1).await?
                        else {
                            return Err(Error::TypeMismatch("splice expects a list"));
                        };
                        out.append(items);
                    } else {
                        out.push_back(expand(scope, x, level, depth + 1).await?);
                    }
                }
                Ok(Value::List(out))
            }
            Value::Map(obj) => {
                let mut out = crate::Object::default();
                for (k, v) in &obj.entries {
                    let key = expand(scope, k, level, depth + 1).await?;
                    if let Some(owner) = obj.owners.get(k) {
                        out.owners.insert(key.clone(), *owner);
                    }
                    out.entries
                        .insert(key, expand(scope, v, level, depth + 1).await?);
                }
                Ok(Value::Map(out))
            }
            _ => Ok(v.clone()),
        }
    }
    .boxed_local()
}
