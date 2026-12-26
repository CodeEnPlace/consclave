//! Evaluation proceeds left to right. Function bodies have lexical locals and read globals at call time.
use crate::{
    Error, Outcome, Scope, Value,
    function::{function, validate},
};
use futures::{FutureExt, future::BoxFuture};
use im::{OrdMap, Vector};

// r[impl scope.let-value]
pub(crate) fn name(form: &Value) -> Result<&str, Error> {
    match form {
        Value::Symbol(s) => Ok(s),
        _ => Err(Error::TypeMismatch("expected a symbol")),
    }
}

// r[impl limits.evaluation-depth]
#[derive(Default, Clone, Copy)]
pub(crate) struct Context {
    nesting: usize,
    peeking: bool,
}
// r[impl limits.evaluation-depth]
impl Context {
    // r[impl limits.evaluation-depth]
    pub(crate) fn descend(self) -> Self {
        Self {
            nesting: self.nesting + 1,
            ..self
        }
    }
    // r[impl limits.evaluation-depth]
    pub(crate) fn check_depth(self) -> Result<(), Error> {
        if self.nesting >= 128 {
            Err(Error::NestingLimit)
        } else {
            Ok(())
        }
    }
}

// r[impl peek.dependencies]
// r[impl error.abort]
pub(crate) enum Stop {
    Fault(Error),
    Impure(Box<Value>),
}
// r[impl error.abort]
impl From<Error> for Stop {
    // r[impl error.abort]
    fn from(error: Error) -> Self {
        Self::Fault(error)
    }
}
// r[impl error.abort]
pub(crate) type Step<T> = Result<T, Stop>;

// r[impl peek.dependencies]
fn finish(result: Step<Value>) -> Result<Value, Error> {
    match result {
        Ok(value) => Ok(value),
        Err(Stop::Impure(form)) => Ok(*form),
        Err(Stop::Fault(error)) => Err(error),
    }
}

// r[impl eval.transaction]
pub fn evaluate<'a>(mut scope: Scope, form: &'a Value) -> BoxFuture<'a, Outcome> {
    async move {
        let result = finish(expression(&mut scope, form, Context::default()).await)?;
        Ok((scope, result))
    }
    .boxed()
}

// r[impl query.read-only]
/// Evaluate against a persistent snapshot. Reaching a mutation aborts the read.
pub async fn evaluate_read_only(scope: &Scope, form: &Value) -> Result<Value, Error> {
    let mut snapshot = scope.clone();
    snapshot.inspect = true;
    finish(expression(&mut snapshot, form, Context::default()).await)
}

// r[impl eval.namespace]
pub(crate) fn expression<'a>(
    scope: &'a mut Scope,
    form: &'a Value,
    ctx: Context,
) -> BoxFuture<'a, Step<Value>> {
    async move {
        ctx.check_depth()?;
        match form {
            // r[impl value.boolean]
            Value::Symbol(s) if s == "true" || s == "false" => Ok(form.clone()),
            Value::Symbol(s) => scope
                .lookup(s)
                .cloned()
                .ok_or_else(|| Stop::from(Error::UnboundSymbol(s.clone()))),
            Value::List(xs) if !xs.is_empty() => {
                let head = &xs[0];
                let args: Vec<_> = xs.iter().skip(1).cloned().collect();
                if let Value::Symbol(tag) = head {
                    match (tag.as_str(), args.as_slice()) {
                        // r[impl form.begin]
                        ("begin", forms) => return sequence(scope, forms, ctx.descend()).await,
                        ("lock" | "unlock" | "clave/locked-by", path) => {
                            if tag == "clave/locked-by" {
                                let owner = scope.globals.owner(path)?;
                                return Ok(owner
                                    .map(|key| Value::String(key.to_string()))
                                    .unwrap_or_else(|| Value::sym("false")));
                            }
                            if ctx.peeking {
                                return Err(Stop::Impure(Box::new(form.clone())));
                            }
                            if scope.inspect {
                                return Err(
                                    Error::ReadOnly("lock change in read-only evaluation").into()
                                );
                            }
                            scope.lock_global(path, tag == "lock")?;
                            return Ok(Value::sym("true"));
                        }
                        // r[impl eval.fresh]
                        // r[impl eval.eval]
                        ("eval", [code]) => {
                            let form =
                                force(expression(scope, code, ctx.descend()).await?, scope.inspect)
                                    .await?;
                            return expression(scope, &form, ctx.descend()).await;
                        }
                        ("quasiquote", [v]) => {
                            return crate::template::expand(scope, v, 1, ctx.descend()).await;
                        }
                        // r[impl form.quote]
                        ("quote", [v]) => return Ok(v.clone()),
                        // r[impl function.arguments]
                        // r[impl form.bindings]
                        ("fn" | "macro", [Value::List(params), body @ ..]) if !body.is_empty() => {
                            validate(params)?;
                            return Ok(function(
                                params.clone(),
                                body.iter().cloned().collect(),
                                scope.locals.clone(),
                                tag == "macro",
                            ));
                        }
                        // r[impl scope.let-value]
                        // r[impl scope.shadow]
                        ("let", pairs) => {
                            if ctx.peeking {
                                return Err(Stop::Impure(Box::new(form.clone())));
                            }
                            if scope.inspect && !pairs.is_empty() {
                                return Err(
                                    Error::ReadOnly("binding in read-only evaluation").into()
                                );
                            }
                            if pairs.len() % 2 != 0 {
                                return Err(Error::InvalidArguments(
                                    "let expects name/value pairs",
                                )
                                .into());
                            }
                            let mut bound = OrdMap::new();
                            for pair in pairs.as_chunks::<2>().0 {
                                let key = name(&pair[0])?.to_owned();
                                if bound.contains_key(&Value::sym(&key)) {
                                    return Err(Error::DuplicateBinding(key).into());
                                }
                                let value = expression(scope, &pair[1], ctx.descend()).await?;
                                if scope.local_frame {
                                    scope.locals.insert(key.clone(), value.clone());
                                } else {
                                    scope.bind_global(&key, value.clone())?;
                                }
                                bound.insert(Value::sym(key), value);
                            }
                            return Ok(Value::Map(bound.into()));
                        }
                        // r[impl form.if]
                        ("if", [test, yes, no]) => {
                            let cond =
                                force(expression(scope, test, ctx.descend()).await?, scope.inspect)
                                    .await?;
                            return expression(
                                scope,
                                if cond == Value::sym("false") { no } else { yes },
                                ctx.descend(),
                            )
                            .await;
                        }
                        // r[impl form.do]
                        ("do", forms) => {
                            let mut local = scope.clone();
                            local.local_frame = true;
                            let result = sequence(&mut local, forms, ctx.descend()).await?;
                            scope.globals = local.globals;
                            return Ok(result);
                        }
                        // r[impl peek.dependencies]
                        ("peek", [form]) => {
                            let mut preview = scope.clone();
                            preview.inspect = true;
                            let inner = Context {
                                peeking: true,
                                ..ctx.descend()
                            };
                            return match expression(&mut preview, form, inner).await {
                                Ok(value) => Ok(force(value, true).await?),
                                Err(Stop::Impure(form)) => Ok(*form),
                                Err(error) => Err(error),
                            };
                        }
                        // r[impl eval.list-traversal]
                        ("map" | "filter", [target, items]) => {
                            return traverse(scope, tag, target, items, None, form, ctx.descend())
                                .await;
                        }
                        ("find", [target, items, fallback]) => {
                            return traverse(
                                scope,
                                tag,
                                target,
                                items,
                                Some(fallback),
                                form,
                                ctx.descend(),
                            )
                            .await;
                        }
                        // r[impl eval.apply]
                        ("apply", [target, prefix @ .., tail]) => {
                            let callee = expression(scope, target, ctx.descend()).await?;
                            check_call(scope, &callee, form, ctx)?;
                            let mut values = arguments(scope, prefix, ctx.descend()).await?;
                            let Value::List(rest) = expression(scope, tail, ctx.descend()).await?
                            else {
                                return Err(
                                    Error::InvalidArguments("apply expects a final list").into()
                                );
                            };
                            values.extend(rest);
                            return invoke(scope, callee, values, ctx.descend()).await;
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
                    force(expression(scope, head, ctx.descend()).await?, scope.inspect).await?;
                check_call(scope, &callee, form, ctx)?;
                let is_macro = matches!(callee, Value::Function { is_macro: true, .. });
                // r[impl form.macro]
                let args = if is_macro {
                    args
                } else {
                    arguments(scope, &args, ctx.descend()).await?
                };
                let value = invoke(scope, callee, args, ctx.descend()).await?;
                // r[impl eval.macro-scope]
                if is_macro {
                    expression(scope, &value, ctx.descend()).await
                } else {
                    Ok(value)
                }
            }
            _ => Ok(form.clone()),
        }
    }
    .boxed()
}

// r[impl function.operands]
async fn arguments(scope: &mut Scope, forms: &[Value], ctx: Context) -> Step<Vec<Value>> {
    let mut values = Vec::new();
    for form in forms {
        values.push(expression(scope, form, ctx).await?);
    }
    Ok(values)
}

// r[impl function.body]
// r[impl form.begin]
pub(crate) async fn sequence(scope: &mut Scope, forms: &[Value], ctx: Context) -> Step<Value> {
    let mut result = Value::list([]);
    for form in forms {
        result = expression(scope, form, ctx).await?;
    }
    Ok(result)
}

// r[impl query.read-only]
// r[impl peek.dependencies]
fn check_call(scope: &Scope, callee: &Value, form: &Value, ctx: Context) -> Step<()> {
    if ctx.peeking && !crate::inspect::pure_callable(scope, callee) {
        return Err(Stop::Impure(Box::new(form.clone())));
    }
    if scope.inspect {
        match callee {
            Value::ExternalMutation(..) => {
                return Err(Error::ReadOnly("external mutation in read-only evaluation").into());
            }
            Value::Native(name, _)
                if !scope
                    .host
                    .as_ref()
                    .is_some_and(|host| host.pure_native(name)) =>
            {
                return Err(Error::ReadOnly("native call in read-only evaluation").into());
            }
            _ => {}
        }
    }
    Ok(())
}

// r[impl host.native]
// r[impl value.plain]
async fn invoke(scope: &mut Scope, callee: Value, args: Vec<Value>, ctx: Context) -> Step<Value> {
    match &callee {
        Value::Native(_, f) => {
            let (next, result) = f(scope.clone(), args).await?;
            if scope.inspect {
                if next.globals != scope.globals || next.locals != scope.locals {
                    return Err(
                        Error::ReadOnly("native binding change in read-only evaluation").into(),
                    );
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
                    return Err(Error::TypeMismatch("external arguments must be plain").into());
                }
                plain.push(v);
            }
            scope
                .host
                .as_ref()
                .ok_or(Error::NoHost)?
                .call(&callee, plain)
                .map_err(Stop::from)
        }
        Value::Function { .. } => crate::function::call(scope, callee, args, ctx).await,
        _ => Err(Error::TypeMismatch("expected a callable value").into()),
    }
}

// r[impl eval.list-traversal]
async fn traverse(
    scope: &mut Scope,
    operation: &str,
    target: &Value,
    items: &Value,
    fallback: Option<&Value>,
    form: &Value,
    ctx: Context,
) -> Step<Value> {
    let callee = expression(scope, target, ctx).await?;
    check_call(scope, &callee, form, ctx)?;
    let items = expression(scope, items, ctx).await?;
    let items = if let Value::Volatile(call) = items {
        call.read(scope.inspect).await?
    } else {
        items
    };
    let Value::List(items) = items else {
        return Err(Error::TypeMismatch("expected a list").into());
    };
    let mut output = Vector::new();
    for item in items {
        let value = invoke(scope, callee.clone(), vec![item.clone()], ctx).await?;
        if operation == "map" {
            output.push_back(value);
        } else if force(value, scope.inspect).await? != Value::sym("false") {
            if fallback.is_some() {
                return Ok(item);
            }
            output.push_back(item);
        }
    }
    match fallback {
        Some(form) => expression(scope, form, ctx).await,
        None => Ok(Value::List(output)),
    }
}

// r[impl volatile.demand]
pub fn force(value: Value, preview: bool) -> BoxFuture<'static, Result<Value, Error>> {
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
    .boxed()
}
