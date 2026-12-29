//! The kernel's initial bindings. All native functions here operate on their arguments only.
use clave_lang::{
    Call, Error,
    NativeEffect::{Impure, Pure},
    Object, Primitive, Step, Value,
};
use futures::{FutureExt, future::BoxFuture};
use std::cmp::Ordering;

// r[impl kernel.initial]
macro_rules! native {
    ($name:ident, $prepare:ident, |$s:ident,$args:ident| $body:block) => {
        fn $name(call: Call<'_>, args: Vec<Value>) -> BoxFuture<'_, Step<Value>> {
            fn run($s: &Call<'_>, $args: Vec<Value>) -> Result<Value, Error> $body
            async move {
                let args=$prepare(args,call.inspecting()).await?;
                Ok(run(&call,args)?)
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
async fn collection_arg(mut args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Error> {
    if let Some(first) = args.first_mut()
        && matches!(first, Value::Volatile(_))
    {
        *first = clave_lang::force(first.clone(), preview).await?;
    }
    Ok(args)
}
// r[impl primitive.collection]
async fn object_args(args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Error> {
    let mut args = collection_arg(args, preview).await?;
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
// r[impl primitive.list-access]
fn list_index(key: &Value, len: usize) -> Result<usize, Error> {
    let Value::Number(n) = key else {
        return Err(Error::TypeMismatch("expected an integer list index"));
    };
    if n.0.fract() != 0.0 {
        return Err(Error::TypeMismatch("expected an integer list index"));
    }
    let index = if n.0 < 0.0 { len as f64 + n.0 } else { n.0 };
    if index < 0.0 || index >= len as f64 {
        return Err(Error::InvalidArguments("list index out of range"));
    }
    Ok(index as usize)
}
// r[impl primitive.collection]
// r[impl primitive.list-access]
native!(get, object_args, |_scope, args| {
    match args.as_slice() {
        [Value::Map(o), key] => o.entries.get(key).cloned().ok_or(Error::MissingKey),
        [Value::Map(o), key, fallback] => Ok(o.entries.get(key).unwrap_or(fallback).clone()),
        [Value::List(xs), key] => Ok(xs[list_index(key, xs.len())?].clone()),
        [Value::List(xs), key, fallback] => match list_index(key, xs.len()) {
            Ok(i) => Ok(xs[i].clone()),
            Err(Error::InvalidArguments(_)) => Ok(fallback.clone()),
            Err(reason) => Err(reason),
        },
        _ => Err(Error::TypeMismatch("get expects a collection and key")),
    }
});
// r[impl primitive.collection]
// r[impl primitive.list-access]
native!(assoc, object_args, |scope, args| {
    match args.as_slice() {
        [Value::Map(o), key, v] => {
            let mut o = o.clone();
            o.set(key.clone(), v.clone(), scope.authority())?;
            Ok(Value::Map(o))
        }
        [Value::List(xs), key, v] => {
            let mut xs = xs.clone();
            xs.set(list_index(key, xs.len())?, v.clone());
            Ok(Value::List(xs))
        }
        _ => Err(Error::TypeMismatch(
            "assoc expects a collection, key and value",
        )),
    }
});
// r[impl primitive.list-access]
native!(append, collection_arg, |_scope, args| {
    let [Value::List(xs), value] = args.as_slice() else {
        return Err(Error::TypeMismatch("append expects a list and value"));
    };
    let mut xs = xs.clone();
    xs.push_back(value.clone());
    Ok(Value::List(xs))
});
// r[impl primitive.list-access]
native!(last, collection_arg, |_scope, args| {
    match args.as_slice() {
        [Value::List(xs)] => xs.back().cloned().ok_or(Error::EmptyList),
        [Value::List(xs), fallback] => Ok(xs.back().unwrap_or(fallback).clone()),
        _ => Err(Error::TypeMismatch(
            "last expects a list and optional fallback",
        )),
    }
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
// r[impl eval.uneval]
native!(uneval, unchanged, |_scope, args| {
    let [value] = args.as_slice() else {
        return Err(Error::InvalidArguments("uneval expects one value"));
    };
    crate::snapshot::uneval(value)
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
// r[impl primitive.fresh-id]
pub fn random_id() -> String {
    // r[impl primitive.fresh-id]
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..8)
        .map(|_| ALPHABET[fastrand::usize(..ALPHABET.len())] as char)
        .collect()
}

// r[impl primitive.fresh-id]
native!(fresh_id, unchanged, |_scope, args| {
    if !args.is_empty() {
        return Err(Error::InvalidArguments("fresh-id expects no arguments"));
    }
    Ok(Value::String(random_id()))
});

// r[impl primitive.clock]
pub fn now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}

// r[impl primitive.clock]
native!(now_ms, unchanged, |_scope, args| {
    if !args.is_empty() {
        return Err(Error::InvalidArguments("now-ms expects no arguments"));
    }
    Ok(Value::num(now() as f64))
});

// r[impl primitive.list]
native!(concat, unchanged, |_scope, args| {
    let mut items = im::Vector::new();
    for list in args {
        let Value::List(values) = list else {
            return Err(Error::TypeMismatch("concat expects lists"));
        };
        items.append(values);
    }
    Ok(Value::List(items))
});

// r[impl primitive.text]
native!(string_to_list, settled, |_scope, args| {
    let [Value::String(text)] = args.as_slice() else {
        return Err(Error::TypeMismatch("string->list expects one string"));
    };
    Ok(Value::list(
        text.chars().map(|c| Value::num(u32::from(c).into())),
    ))
});

// r[impl primitive.text]
native!(list_to_string, settled, |_scope, args| {
    let [Value::List(points)] = args.as_slice() else {
        return Err(Error::TypeMismatch("list->string expects one list"));
    };
    let mut text = String::with_capacity(points.len());
    for point in points {
        let Value::Number(n) = point else {
            return Err(Error::TypeMismatch("expected a Unicode scalar value"));
        };
        let code = n.0 as u32;
        let ch = char::from_u32(code)
            .filter(|_| f64::from(code) == n.0)
            .ok_or(Error::InvalidArguments("invalid Unicode scalar value"))?;
        text.push(ch);
    }
    Ok(Value::String(text))
});
// r[impl primitive.text]
native!(type_of, unchanged, |_scope, args| {
    let [value] = args.as_slice() else {
        return Err(Error::InvalidArguments("type-of expects one value"));
    };
    Ok(Value::sym(match value {
        Value::Number(_) => "number",
        Value::Symbol(_) => "symbol",
        Value::String(_) => "string",
        Value::List(_) => "list",
        Value::Map(_) => "map",
        Value::Blob(_) => "blob",
        Value::ExternalQuery(..) | Value::ExternalMutation(..) => "external",
        Value::Native(..) => "native",
        Value::Function { .. } => "function",
        Value::Volatile(_) => "volatile",
    }))
});
// r[impl kernel.initial]
pub const NATIVES: &[Primitive] = &[
    Primitive::function("+", Pure, add),
    Primitive::function("-", Pure, subtract),
    Primitive::function("*", Pure, multiply),
    Primitive::function("=", Pure, eq),
    Primitive::function("<", Pure, less),
    Primitive::function("list", Pure, list),
    Primitive::function("get", Pure, get),
    Primitive::function("assoc", Pure, assoc),
    Primitive::function("cons", Pure, cons),
    Primitive::function("first", Pure, first),
    Primitive::function("last", Pure, last),
    Primitive::function("append", Pure, append),
    Primitive::function("concat", Pure, concat),
    Primitive::function("rest", Pure, rest),
    Primitive::function("keys", Pure, keys),
    Primitive::function("string->list", Pure, string_to_list),
    Primitive::function("list->string", Pure, list_to_string),
    Primitive::function("type-of", Pure, type_of),
    Primitive::function("fresh-id", Impure, fresh_id),
    Primitive::function("now-ms", Impure, now_ms),
    Primitive::function("read", Pure, parse),
    Primitive::function("print", Pure, render),
    Primitive::function("uneval", Pure, uneval),
    Primitive::function("clave/external-query", Pure, external_query),
    Primitive::function("clave/external-mutation", Pure, external_mutation),
];
// r[impl kernel.initial]
pub fn initial() -> Object {
    NATIVES
        .iter()
        .map(|native| (Value::sym(native.name), Value::Native(native)))
        .collect::<im::OrdMap<_, _>>()
        .into()
}
