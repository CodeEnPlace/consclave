//! Evaluation proceeds left to right. Function bodies have lexical locals and read globals at call time.
use crate::{Error, Outcome, Scope, Value, primitive::Mode};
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
    pub(crate) nesting: usize,
    pub(crate) peeking: bool,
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
#[derive(Debug)]
pub enum Stop {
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
pub type Step<T> = Result<T, Stop>;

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
                let callee = if let Some(syntax) = crate::forms::resolve(xs) {
                    Value::Native(&syntax.primitive)
                } else {
                    let callee =
                        force(expression(scope, head, ctx.descend()).await?, scope.inspect).await?;
                    check_call(scope, &callee, form, ctx)?;
                    callee
                };
                let mode = match &callee {
                    Value::Function { is_macro: true, .. } => Mode::Expand,
                    Value::Native(primitive) => primitive.mode,
                    _ => Mode::Eager,
                };
                // r[impl form.macro]
                let args = if mode != Mode::Eager {
                    args
                } else {
                    arguments(scope, &args, ctx.descend()).await?
                };
                let value = invoke(scope, callee, args, form, ctx.descend()).await?;
                // r[impl eval.macro-scope]
                if mode == Mode::Expand {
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
pub(crate) async fn arguments(
    scope: &mut Scope,
    forms: &[Value],
    ctx: Context,
) -> Step<Vec<Value>> {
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
pub(crate) fn check_call(scope: &Scope, callee: &Value, form: &Value, ctx: Context) -> Step<()> {
    if ctx.peeking && !crate::inspect::pure_callable(scope, callee) {
        return Err(Stop::Impure(Box::new(form.clone())));
    }
    if scope.inspect {
        match callee {
            Value::ExternalMutation(..) => {
                return Err(Error::ReadOnly("external mutation in read-only evaluation").into());
            }
            Value::Native(primitive) if !primitive.approved(scope) => {
                return Err(Error::ReadOnly("native call in read-only evaluation").into());
            }
            _ => {}
        }
    }
    Ok(())
}

// r[impl host.native]
// r[impl value.plain]
pub(crate) async fn invoke(
    scope: &mut Scope,
    callee: Value,
    args: Vec<Value>,
    form: &Value,
    ctx: Context,
) -> Step<Value> {
    match &callee {
        Value::Native(primitive) => primitive.call(scope, form, args, ctx).await,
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
pub(crate) async fn traverse(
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
        let value = invoke(scope, callee.clone(), vec![item.clone()], form, ctx).await?;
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
