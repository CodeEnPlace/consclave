//! Lexical capture, parameter binding and wrapper closures for partial calls.
use crate::{
    Bindings, Error, Scope, Value,
    eval::{expression, name, sequence},
};
use im::Vector;
use std::{
    collections::HashSet,
    sync::atomic::{AtomicU64, Ordering},
};
// r[impl value.callable-order]
static NEXT_FUNCTION: AtomicU64 = AtomicU64::new(1);

// r[impl function.arguments]
// r[impl function.capture]
pub(crate) fn function(
    parameters: Vector<Value>,
    body: Vector<Value>,
    captures: Bindings,
    is_macro: bool,
) -> Value {
    Value::Function {
        id: NEXT_FUNCTION.fetch_add(1, Ordering::Relaxed),
        parameters,
        body,
        captures,
        is_macro,
    }
}

// r[impl eval.parameter-validation]
// r[impl function.parameters]
pub(crate) fn validate(params: &Vector<Value>) -> Result<(), Error> {
    let mut seen = HashSet::new();
    let mut optional = false;
    let mut iter = params.iter();
    while let Some(p) = iter.next() {
        let key = match p {
            Value::List(pair) if pair.len() == 2 => {
                optional = true;
                name(&pair[0])?
            }
            Value::Symbol(s) if s == "&" => {
                let key = name(
                    iter.next()
                        .ok_or(Error::InvalidArguments("missing rest parameter"))?,
                )?;
                if iter.next().is_some() {
                    return Err(Error::InvalidArguments("rest parameter must be last"));
                }
                key
            }
            Value::Symbol(s) if !optional => s,
            _ => return Err(Error::InvalidArguments("invalid parameter list")),
        };
        if key == "&" || !seen.insert(key) {
            return Err(Error::InvalidArguments("invalid or duplicate parameter"));
        }
    }
    Ok(())
}

// r[impl function.partial]
// r[impl function.defaults]
// r[impl function.excess]
// r[impl function.body]
pub(crate) async fn call(
    scope: &mut Scope,
    callee: Value,
    args: Vec<Value>,
    ctx: crate::eval::Context,
) -> crate::eval::Step<Value> {
    let Value::Function {
        parameters,
        body,
        captures,
        is_macro,
        ..
    } = &callee
    else {
        return Err(Error::TypeMismatch("expected a function").into());
    };
    let required = parameters
        .iter()
        .take_while(|p| matches!(p,Value::Symbol(s) if s!="&"))
        .count();
    if args.len() < required {
        // The wrapper has its own frame. Its body contains only these synthetic names.
        let is_macro = *is_macro;
        let target = Value::sym("$callee");
        let rest = Value::sym("$rest");
        let mut env = Bindings::new();
        env.insert("$callee".into(), callee);
        let mut call = vec![Value::sym("apply"), target];
        for (i, v) in args.into_iter().enumerate() {
            let key = format!("$arg{i}");
            env.insert(key.clone(), v);
            call.push(Value::sym(key));
        }
        call.push(rest.clone());
        return Ok(function(
            [Value::sym("&"), rest].into_iter().collect(),
            [Value::list(call)].into_iter().collect(),
            env,
            is_macro,
        ));
    }
    let mut local = scope.clone();
    local.locals = captures.clone();
    local.local_frame = true;
    let mut args = args.into_iter();
    let mut params = parameters.iter();
    while let Some(param) = params.next() {
        if param == &Value::sym("&") {
            local.locals.insert(
                name(
                    params
                        .next()
                        .ok_or(Error::InvalidArguments("missing rest name"))?,
                )?
                .into(),
                Value::list(args.by_ref()),
            );
            break;
        }
        let (key, v) = match param {
            Value::List(pair) => (
                name(&pair[0])?,
                match args.next() {
                    Some(v) => v,
                    None => expression(&mut local, &pair[1], ctx).await?,
                },
            ),
            p => (
                name(p)?,
                args.next()
                    .ok_or(Error::InvalidArguments("missing argument"))?,
            ),
        };
        local.locals.insert(key.into(), v);
    }
    if args.next().is_some() {
        return Err(Error::InvalidArguments("too many arguments").into());
    }
    let forms: Vec<_> = body.iter().cloned().collect();
    let result = sequence(&mut local, &forms, ctx).await?;
    scope.globals = local.globals;
    Ok(result)
}
// r[impl value.callable-order]
pub fn restore_function(
    id: u64,
    parameters: Vector<Value>,
    body: Vector<Value>,
    captures: Bindings,
    is_macro: bool,
) -> Result<Value, Error> {
    validate(&parameters)?;
    reserve_function_id(id)?;
    Ok(Value::Function {
        id,
        parameters,
        body,
        captures,
        is_macro,
    })
}

// r[impl value.callable-order]
/// Reserve all saved ranks before loading a graph that may also need freshly constructed Lisp functions.
pub fn reserve_function_id(id: u64) -> Result<(), Error> {
    NEXT_FUNCTION.fetch_max(
        id.checked_add(1).ok_or(Error::IdentityOverflow)?,
        Ordering::Relaxed,
    );
    Ok(())
}
