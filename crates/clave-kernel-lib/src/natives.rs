//! The kernel's initial bindings. All native functions here operate on their arguments only.
use clave_lang::{Error, NativeFn, Object, Outcome, Scope, Value};
use futures::{FutureExt, future::BoxFuture};
use std::cmp::Ordering;

// r[impl kernel.initial]
macro_rules! native {
    ($name:ident, $prepare:ident, |$s:ident,$args:ident| $body:block) => {
        fn $name(scope: Scope, args: Vec<Value>) -> BoxFuture<'static, Outcome> {
            fn run($s: &Scope, $args: Vec<Value>) -> Result<Value, Error> $body
            async move {
                let args=$prepare(args,scope.inspect).await?;
                let result=run(&scope,args)?;
                Ok((scope,result))
            }.boxed()
        }
    };
}
// r[impl kernel.initial]
async fn settled(args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Error> {
    let mut ready = Vec::with_capacity(args.len());
    for arg in args {
        ready.push(clave_lang::force(arg, preview).await?);
    }
    Ok(ready)
}
// r[impl kernel.initial]
async fn unchanged(args: Vec<Value>, _: bool) -> Result<Vec<Value>, Error> {
    Ok(args)
}
// r[impl kernel.initial]
async fn object_args(mut args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Error> {
    if let Some(first) = args.first_mut()
        && matches!(first, Value::Volatile(_))
    {
        *first = clave_lang::force(first.clone(), preview).await?;
    }
    if let Some(key) = args.get_mut(1) {
        *key = clave_lang::force(key.clone(), preview).await?;
    }
    Ok(args)
}
// r[impl primitive.number]
fn numbers(args: &[Value]) -> Result<Vec<f64>, Error> {
    args.iter()
        .map(|v| match v {
            Value::Number(n) => Ok(n.0),
            _ => Err(Error::TypeMismatch("expected a number")),
        })
        .collect()
}
// r[impl primitive.list]
native!(list, unchanged, |_scope, args| { Ok(Value::list(args)) });
// r[impl primitive.number]
native!(add, settled, |_scope, args| {
    Ok(Value::num(numbers(&args)?.into_iter().sum()))
});
// r[impl primitive.number]
native!(multiply, settled, |_scope, args| {
    Ok(Value::num(numbers(&args)?.into_iter().product()))
});
// r[impl primitive.number]
native!(subtract, settled, |_scope, args| {
    let ns = numbers(&args)?;
    let (n, rest) = ns
        .split_first()
        .ok_or(Error::TypeMismatch("expected a number"))?;
    Ok(Value::num(if rest.is_empty() {
        -n
    } else {
        rest.iter().fold(*n, |a, b| a - b)
    }))
});
// r[impl builtin.logic]
native!(eq, settled, |_scope, args| {
    let [a, b] = args.as_slice() else {
        return Err(Error::InvalidArguments("= expects two values"));
    };
    Ok(Value::sym(if a == b { "true" } else { "false" }))
});
// r[impl builtin.logic]
native!(less, settled, |_scope, args| {
    let [a, b] = args.as_slice() else {
        return Err(Error::InvalidArguments("< expects two values"));
    };
    Ok(Value::sym(if a.cmp(b) == Ordering::Less {
        "true"
    } else {
        "false"
    }))
});
// r[impl primitive.collection]
native!(get, object_args, |_scope, args| {
    let [Value::Map(o), key] = args.as_slice() else {
        return Err(Error::TypeMismatch("get expects an object and key"));
    };
    o.entries.get(key).cloned().ok_or(Error::MissingKey)
});
// r[impl primitive.collection]
native!(assoc, object_args, |scope, args| {
    let [Value::Map(o), key, v] = args.as_slice() else {
        return Err(Error::TypeMismatch(
            "assoc expects an object, key and value",
        ));
    };
    let mut o = o.clone();
    o.set(key.clone(), v.clone(), scope.effective_authority())?;
    Ok(Value::Map(o))
});
// r[impl primitive.list]
native!(cons, unchanged, |_scope, args| {
    let [v, Value::List(tail)] = args.as_slice() else {
        return Err(Error::InvalidArguments("cons expects a value and a list"));
    };
    let mut xs = tail.clone();
    xs.push_front(v.clone());
    Ok(Value::List(xs))
});
// r[impl primitive.list]
native!(first, object_args, |_scope, args| {
    let [Value::List(xs)] = args.as_slice() else {
        return Err(Error::TypeMismatch("first expects a list"));
    };
    xs.front().cloned().ok_or(Error::EmptyList)
});
// r[impl primitive.list]
native!(rest, object_args, |_scope, args| {
    let [Value::List(xs)] = args.as_slice() else {
        return Err(Error::TypeMismatch("rest expects a list"));
    };
    let mut xs = xs.clone();
    xs.pop_front();
    Ok(Value::List(xs))
});
// r[impl primitive.collection]
native!(keys, object_args, |_scope, args| {
    let [Value::Map(obj)] = args.as_slice() else {
        return Err(Error::TypeMismatch("keys expects an object"));
    };
    Ok(Value::list(obj.entries.keys().cloned()))
});
// r[impl primitive.serialization]
native!(parse, settled, |_scope, args| {
    let [Value::String(s)] = args.as_slice() else {
        return Err(Error::InvalidArguments("read expects a string"));
    };
    clave_lang::read(s)
});
// r[impl primitive.serialization]
native!(render, settled, |_scope, args| {
    let [v] = args.as_slice() else {
        return Err(Error::InvalidArguments("print expects one value"));
    };
    Ok(Value::String(clave_lang::print(v)))
});
// r[impl external.handle]
fn external(args: &[Value], query: bool) -> Result<Value, Error> {
    let [Value::String(peer), Value::List(parts)] = args else {
        return Err(Error::TypeMismatch("expected peer key and path list"));
    };
    let peer = peer
        .parse()
        .map_err(|e| Error::InvalidPublicKey(crate::wire::message(e)))?;
    if parts.is_empty() {
        return Err(Error::InvalidArguments("empty external path"));
    }
    let path = parts
        .iter()
        .map(|part| match part {
            Value::String(s) => Ok(s.clone()),
            _ => Err(Error::TypeMismatch("expected string path component")),
        })
        .collect::<Result<_, _>>()?;
    Ok(if query {
        Value::ExternalQuery(peer, path)
    } else {
        Value::ExternalMutation(peer, path)
    })
}
// r[impl external.handle]
native!(external_query, settled, |_scope, args| {
    external(&args, true)
});
// r[impl external.handle]
native!(external_mutation, settled, |_scope, args| {
    external(&args, false)
});
// r[impl kernel.initial]
pub const NATIVES: &[(&str, NativeFn)] = &[
    ("+", add),
    ("-", subtract),
    ("*", multiply),
    ("=", eq),
    ("<", less),
    ("list", list),
    ("get", get),
    ("assoc", assoc),
    ("cons", cons),
    ("first", first),
    ("rest", rest),
    ("keys", keys),
    ("read", parse),
    ("print", render),
    ("clave/external-query", external_query),
    ("clave/external-mutation", external_mutation),
];
// r[impl kernel.initial]
pub fn initial() -> Object {
    NATIVES
        .iter()
        .map(|(name, f)| (Value::sym(*name), Value::Native((*name).into(), *f)))
        .collect::<im::OrdMap<_, _>>()
        .into()
}
