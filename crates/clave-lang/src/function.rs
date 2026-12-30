//! Procedures are tagged lists. Calls specialize their source or evaluate it in a fresh parameter frame.
use crate::{
    Bindings, Error, Scope, Value,
    eval::{expression, name, sequence},
};
use im::Vector;
use std::collections::HashSet;

// r[impl value.callable-order]
// r[impl function.arguments]
pub(crate) struct Procedure<'a> {
    pub fields: &'a Vector<Value>,
    pub parameters: &'a Vector<Value>,
    pub is_macro: bool,
}

// r[impl function.arguments]
pub(crate) fn procedure(value: &Value) -> Result<Option<Procedure<'_>>, Error> {
    let Value::List(fields) = value else {
        return Ok(None);
    };
    let Some(Value::Symbol(head)) = fields.front() else {
        return Ok(None);
    };
    let is_macro = match head.as_str() {
        "proc" => false,
        "macro-proc" => true,
        _ => return Ok(None),
    };
    let Some(Value::List(parameters)) = fields.get(1) else {
        return Err(Error::InvalidArguments(
            "expected a procedure parameter list",
        ));
    };
    if fields.len() < 3 {
        return Err(Error::InvalidArguments("expected a procedure body"));
    }
    validate(parameters)?;
    Ok(Some(Procedure {
        fields,
        parameters,
        is_macro,
    }))
}

// r[impl function.arguments]
// r[impl function.capture]
pub(crate) fn function(
    parameters: Vector<Value>,
    body: Vector<Value>,
    captures: Bindings,
    is_macro: bool,
) -> Value {
    let (parameters, body) = if captures.is_empty() {
        (parameters, body)
    } else {
        crate::capture::inline(&parameters, &body, &captures)
    };
    crate::source::tagged(
        if is_macro { "macro-proc" } else { "proc" },
        std::iter::once(Value::List(parameters)).chain(body),
    )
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
    let proc = procedure(&callee)?.ok_or(Error::TypeMismatch("expected a procedure"))?;
    let parameters = proc.parameters;
    let required = parameters
        .iter()
        .take_while(|p| matches!(p,Value::Symbol(s) if s!="&"))
        .count();
    if args.len() < required {
        if args.is_empty() {
            return Ok(callee);
        }
        let supplied = args.len();
        let bindings = parameters
            .iter()
            .zip(args)
            .map(|(p, value)| Ok((name(p)?.to_owned(), value)))
            .collect::<Result<Bindings, Error>>()?;
        return Ok(function(
            parameters.iter().skip(supplied).cloned().collect(),
            proc.fields.iter().skip(2).cloned().collect(),
            bindings,
            proc.is_macro,
        ));
    }
    let mut local = scope.clone();
    local.locals = Bindings::new();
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
    let result = sequence(&mut local, proc.fields.iter().skip(2), ctx).await?;
    scope.globals = local.globals;
    Ok(result)
}
