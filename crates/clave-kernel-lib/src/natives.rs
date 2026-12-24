//! The kernel's initial bindings. All native functions here operate on their arguments only.
use clave_lang::{Fault, NativeFn, Object, Outcome, Scope, Value};
use futures::{FutureExt, future::LocalBoxFuture};
use std::cmp::Ordering;

macro_rules! native {
    ($name:ident, $prepare:ident, |$s:ident,$args:ident| $body:block) => {
        fn $name(scope: Scope, args: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
            fn run($s: &Scope, $args: Vec<Value>) -> Result<Value, Fault> $body
            async move {
                let args=$prepare(args,scope.inspect).await?;
                let result=run(&scope,args)?;
                Ok((scope,result))
            }.boxed_local()
        }
    };
}
async fn settled(args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Fault> {
    let mut ready = Vec::with_capacity(args.len());
    for arg in args {
        ready.push(clave_lang::force(arg, preview).await?);
    }
    Ok(ready)
}
async fn unchanged(args: Vec<Value>, _: bool) -> Result<Vec<Value>, Fault> {
    Ok(args)
}
async fn object_args(mut args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Fault> {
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
fn numbers(args: &[Value]) -> Result<Vec<f64>, Fault> {
    args.iter()
        .map(|v| match v {
            Value::Number(n) => Ok(n.0),
            _ => Err("expected a number".into()),
        })
        .collect()
}
native!(list, unchanged, |_scope, args| { Ok(Value::list(args)) });
native!(add, settled, |_scope, args| {
    Ok(Value::num(numbers(&args)?.into_iter().sum()))
});
native!(multiply, settled, |_scope, args| {
    Ok(Value::num(numbers(&args)?.into_iter().product()))
});
native!(subtract, settled, |_scope, args| {
    let ns = numbers(&args)?;
    let (n, rest) = ns.split_first().ok_or("expected a number")?;
    Ok(Value::num(if rest.is_empty() {
        -n
    } else {
        rest.iter().fold(*n, |a, b| a - b)
    }))
});
native!(eq, settled, |_scope, args| {
    let [a, b] = args.as_slice() else {
        return Err("= expects two values".into());
    };
    Ok(Value::sym(if a == b { "true" } else { "false" }))
});
native!(less, settled, |_scope, args| {
    let [a, b] = args.as_slice() else {
        return Err("< expects two values".into());
    };
    Ok(Value::sym(if a.cmp(b) == Ordering::Less {
        "true"
    } else {
        "false"
    }))
});
native!(get, object_args, |_scope, args| {
    let [Value::Map(o), key] = args.as_slice() else {
        return Err("get expects an object and key".into());
    };
    o.entries
        .get(key)
        .cloned()
        .ok_or_else(|| "missing key".into())
});
native!(assoc, object_args, |scope, args| {
    let [Value::Map(o), key, v] = args.as_slice() else {
        return Err("assoc expects an object, key and value".into());
    };
    let mut o = o.clone();
    o.set(key.clone(), v.clone(), scope.authority)?;
    Ok(Value::Map(o))
});
native!(cons, unchanged, |_scope, args| {
    let [v, Value::List(tail)] = args.as_slice() else {
        return Err("cons expects a value and a list".into());
    };
    let mut xs = tail.clone();
    xs.push_front(v.clone());
    Ok(Value::List(xs))
});
native!(first, object_args, |_scope, args| {
    let [Value::List(xs)] = args.as_slice() else {
        return Err("first expects a list".into());
    };
    xs.front().cloned().ok_or_else(|| "empty list".into())
});
native!(rest, object_args, |_scope, args| {
    let [Value::List(xs)] = args.as_slice() else {
        return Err("rest expects a list".into());
    };
    let mut xs = xs.clone();
    xs.pop_front();
    Ok(Value::List(xs))
});
native!(keys, object_args, |_scope, args| {
    let [Value::Map(obj)] = args.as_slice() else {
        return Err("keys expects an object".into());
    };
    Ok(Value::list(obj.entries.keys().cloned()))
});
native!(parse, settled, |_scope, args| {
    let [Value::String(s)] = args.as_slice() else {
        return Err("read expects a string".into());
    };
    clave_lang::read(s)
});
native!(render, settled, |_scope, args| {
    let [v] = args.as_slice() else {
        return Err("print expects one value".into());
    };
    Ok(Value::String(clave_lang::print(v)))
});
fn external(args: &[Value], query: bool) -> Result<Value, Fault> {
    let [Value::String(peer), Value::List(parts)] = args else {
        return Err("expected peer key and path list".into());
    };
    let peer = peer.parse().map_err(crate::wire::message)?;
    if parts.is_empty() {
        return Err("empty external path".into());
    }
    let path = parts
        .iter()
        .map(|part| match part {
            Value::String(s) => Ok(s.clone()),
            _ => Err("expected string path component"),
        })
        .collect::<Result<_, _>>()?;
    Ok(if query {
        Value::ExternalQuery(peer, path)
    } else {
        Value::ExternalMutation(peer, path)
    })
}
native!(external_query, settled, |_scope, args| {
    external(&args, true)
});
native!(external_mutation, settled, |_scope, args| {
    external(&args, false)
});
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
    ("external-query", external_query),
    ("external-mutation", external_mutation),
];
pub fn initial() -> Object {
    NATIVES
        .iter()
        .map(|(name, f)| (Value::sym(*name), Value::Native((*name).into(), *f)))
        .collect::<im::OrdMap<_, _>>()
        .into()
}
