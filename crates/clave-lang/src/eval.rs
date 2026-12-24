//! Evaluation proceeds left to right. Function bodies have lexical locals and read globals at call time.
use crate::{
    Error, Outcome, Scope, Value,
    function::{function, validate},
};
use futures::{FutureExt, future::LocalBoxFuture};
use im::{OrdMap, Vector};

pub(crate) fn name(form: &Value) -> Result<&str, Error> {
    match form {
        Value::Symbol(s) => Ok(s),
        _ => Err(Error::TypeMismatch("expected a symbol")),
    }
}

pub fn evaluate<'a>(mut scope: Scope, form: &'a Value) -> LocalBoxFuture<'a, Outcome> {
    async move {
        let result = expression(&mut scope, form, 0).await?;
        Ok((scope, result))
    }
    .boxed_local()
}

/// Evaluate against a persistent snapshot. Reaching a mutation aborts the read.
pub async fn evaluate_read_only(scope: &Scope, form: &Value) -> Result<Value, Error> {
    let mut snapshot = scope.clone();
    snapshot.inspect = true;
    expression(&mut snapshot, form, 0).await
}

pub(crate) fn expression<'a>(
    scope: &'a mut Scope,
    form: &'a Value,
    depth: usize,
) -> LocalBoxFuture<'a, Result<Value, Error>> {
    async move {
        if depth >= 128 {
            return Err(Error::NestingLimit);
        }
        match form {
            Value::Symbol(s) if s == "true" || s == "false" => Ok(form.clone()),
            Value::Symbol(s) => scope
                .lookup(s)
                .cloned()
                .ok_or_else(|| Error::UnboundSymbol(s.clone())),
            Value::List(xs) if !xs.is_empty() => {
                let head = &xs[0];
                let args: Vec<_> = xs.iter().skip(1).cloned().collect();
                if let Value::Symbol(tag) = head {
                    match (tag.as_str(), args.as_slice()) {
                        ("begin", forms) => return sequence(scope, forms, depth + 1).await,
                        ("lock" | "unlock" | "clave/locked-by", path) => {
                            if tag == "clave/locked-by" {
                                let owner = scope.globals.owner(path)?;
                                return Ok(owner
                                    .map(|key| Value::String(key.to_string()))
                                    .unwrap_or_else(|| Value::sym("false")));
                            }
                            if scope.inspect {
                                return Err(Error::ReadOnly("lock change in read-only evaluation"));
                            }
                            scope.globals.lock(path, scope.authority, tag == "lock")?;
                            return Ok(Value::sym("true"));
                        }
                        ("eval", [code]) => {
                            let form =
                                force(expression(scope, code, depth + 1).await?, scope.inspect)
                                    .await?;
                            return expression(scope, &form, depth + 1).await;
                        }
                        ("quasiquote", [v]) => {
                            return crate::template::expand(scope, v, 1, depth + 1).await;
                        }
                        ("quote", [v]) => return Ok(v.clone()),
                        ("fn" | "macro", [Value::List(params), body @ ..]) if !body.is_empty() => {
                            validate(params)?;
                            return Ok(function(
                                params.clone(),
                                body.iter().cloned().collect(),
                                scope.locals.clone(),
                                tag == "macro",
                            ));
                        }
                        ("let", pairs) => {
                            if scope.inspect && !pairs.is_empty() {
                                return Err(Error::ReadOnly("binding in read-only evaluation"));
                            }
                            if pairs.len() % 2 != 0 {
                                return Err(Error::InvalidArguments(
                                    "let expects name/value pairs",
                                ));
                            }
                            let mut bound = OrdMap::new();
                            for pair in pairs.as_chunks::<2>().0 {
                                let key = name(&pair[0])?.to_owned();
                                if bound.contains_key(&Value::sym(&key)) {
                                    return Err(Error::DuplicateBinding(key));
                                }
                                let value = expression(scope, &pair[1], depth + 1).await?;
                                if scope.local_frame {
                                    scope.locals.insert(key.clone(), value.clone());
                                } else {
                                    scope.bind_global(&key, value.clone())?;
                                }
                                bound.insert(Value::sym(key), value);
                            }
                            return Ok(Value::Map(bound.into()));
                        }
                        ("if", [test, yes, no]) => {
                            let cond =
                                force(expression(scope, test, depth + 1).await?, scope.inspect)
                                    .await?;
                            return expression(
                                scope,
                                if cond == Value::sym("false") { no } else { yes },
                                depth + 1,
                            )
                            .await;
                        }
                        ("do", forms) => {
                            let mut local = scope.clone();
                            local.local_frame = true;
                            let result = sequence(&mut local, forms, depth + 1).await?;
                            scope.globals = local.globals;
                            return Ok(result);
                        }
                        ("peek", [form]) => {
                            let mut preview = scope.clone();
                            preview.inspect = true;
                            return force(expression(&mut preview, form, depth + 1).await?, true)
                                .await;
                        }
                        ("apply", [target, prefix @ .., tail]) => {
                            let callee = expression(scope, target, depth + 1).await?;
                            check_call(scope, &callee)?;
                            let mut values = arguments(scope, prefix, depth + 1).await?;
                            let Value::List(rest) = expression(scope, tail, depth + 1).await?
                            else {
                                return Err(Error::InvalidArguments("apply expects a final list"));
                            };
                            values.extend(rest);
                            return invoke(scope, callee, values, depth + 1).await;
                        }
                        (s, [form])
                            if matches!(
                                s,
                                "clave/is-pure"
                                    | "clave/is-unwindable"
                                    | "clave/is-plain"
                                    | "clave/is-external"
                                    | "clave/is-volatile"
                            ) =>
                        {
                            return Ok(crate::inspect::predicate(scope, s, form));
                        }
                        _ => {}
                    }
                }
                let callee =
                    force(expression(scope, head, depth + 1).await?, scope.inspect).await?;
                check_call(scope, &callee)?;
                let is_macro = matches!(callee, Value::Function { is_macro: true, .. });
                let args = if is_macro {
                    args
                } else {
                    arguments(scope, &args, depth + 1).await?
                };
                let value = invoke(scope, callee, args, depth + 1).await?;
                if is_macro {
                    expression(scope, &value, depth + 1).await
                } else {
                    Ok(value)
                }
            }
            _ => Ok(form.clone()),
        }
    }
    .boxed_local()
}

async fn arguments(scope: &mut Scope, forms: &[Value], depth: usize) -> Result<Vec<Value>, Error> {
    let mut values = Vec::new();
    for form in forms {
        values.push(expression(scope, form, depth).await?);
    }
    Ok(values)
}

pub(crate) async fn sequence(
    scope: &mut Scope,
    forms: &[Value],
    depth: usize,
) -> Result<Value, Error> {
    let mut result = Value::list([]);
    for form in forms {
        result = expression(scope, form, depth).await?;
    }
    Ok(result)
}

fn check_call(scope: &Scope, callee: &Value) -> Result<(), Error> {
    if scope.inspect {
        match callee {
            Value::ExternalMutation(..) => {
                return Err(Error::ReadOnly("external mutation in read-only evaluation"));
            }
            Value::Native(name, _)
                if !scope
                    .host
                    .as_ref()
                    .is_some_and(|host| host.pure_native(name)) =>
            {
                return Err(Error::ReadOnly("native call in read-only evaluation"));
            }
            _ => {}
        }
    }
    Ok(())
}

async fn invoke(
    scope: &mut Scope,
    callee: Value,
    args: Vec<Value>,
    depth: usize,
) -> Result<Value, Error> {
    match &callee {
        Value::Native(_, f) => {
            let (next, result) = f(scope.clone(), args).await?;
            if scope.inspect {
                if next.globals != scope.globals || next.locals != scope.locals {
                    return Err(Error::ReadOnly(
                        "native binding change in read-only evaluation",
                    ));
                }
            } else {
                *scope = next;
            }
            Ok(result)
        }
        Value::ExternalQuery(..) | Value::ExternalMutation(..) => {
            let mut plain = Vec::new();
            for arg in args {
                let v = force(arg, scope.inspect).await?;
                if !v.is_plain() {
                    return Err(Error::TypeMismatch("external arguments must be plain"));
                }
                plain.push(v);
            }
            scope
                .host
                .as_ref()
                .ok_or(Error::NoHost)?
                .call(&callee, plain)
        }
        Value::Function { .. } => crate::function::call(scope, callee, args, depth).await,
        _ => Err(Error::TypeMismatch("expected a callable value")),
    }
}

pub fn force(value: Value, preview: bool) -> LocalBoxFuture<'static, Result<Value, Error>> {
    async move {
        match value {
            Value::Volatile(call) => call.read(preview).await,
            Value::List(items) => {
                let mut out = Vector::new();
                for v in items {
                    out.push_back(force(v, preview).await?);
                }
                Ok(Value::List(out))
            }
            Value::Map(items) => {
                let mut out = OrdMap::new();
                for (k, v) in items.entries {
                    out.insert(force(k, preview).await?, force(v, preview).await?);
                }
                Ok(Value::Map(crate::Object {
                    entries: out,
                    owners: items.owners,
                }))
            }
            v => Ok(v),
        }
    }
    .boxed_local()
}
