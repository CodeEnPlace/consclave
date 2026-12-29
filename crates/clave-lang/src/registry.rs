//! Stock primitive definitions. Each row selects a handler, operand convention and effect policy.
use crate::{
    Call, Error, NativeEffect,
    NativeEffect::{Impure, Pure},
    Object, Primitive, Value,
    analysis::{self, Property, Rule},
    eval::{Context, Step, Stop, arguments, check_call, expression, force, invoke, name, sequence},
    function::{function, validate},
    primitive::Mode::{Eager, Expand, Raw},
};
use futures::FutureExt;
use im::{OrdMap, Vector};
use std::{cmp::Ordering, collections::HashMap, sync::LazyLock};

// r[impl eval.namespace]
#[derive(Clone, Copy)]
pub(crate) enum Shape {
    Any,
    One,
    Two,
    Three,
    AtLeastTwo,
    ParametersAndBody,
}

// r[impl eval.namespace]
impl Shape {
    // r[impl eval.namespace]
    pub(crate) fn check(self, count: usize, first: Option<&Value>) -> Result<(), &'static str> {
        match self {
            Self::One if count != 1 => Err("1 operand"),
            Self::Two if count != 2 => Err("2 operands"),
            Self::Three if count != 3 => Err("3 operands"),
            Self::AtLeastTwo if count < 2 => Err("at least 2 operands"),
            Self::ParametersAndBody if count < 2 || !matches!(first, Some(Value::List(_))) => {
                Err("a parameter list and at least one body form")
            }
            _ => Ok(()),
        }
    }
}

// r[impl host.native]
#[derive(Clone, Copy)]
pub(crate) enum Policy {
    Reserved(Shape, Rule),
    Host(NativeEffect),
}
use Policy::{Host, Reserved};
use Shape::*;

// r[impl kernel.initial]
macro_rules! stock {
    ($($name:literal => $mode:ident, $policy:expr, $handler:ident$(($param:expr))?;)+) => {
        static PRIMITIVES: &[Primitive] = &[$(
            Primitive::new($name, $mode, $policy, |call, args| $handler(call, args $(, $param)?).boxed()),
        )+];
    };
}

// r[impl kernel.initial]
// r[impl eval.namespace]
stock! {
    "begin" => Raw, Reserved(Any, Rule::Sequence), begin;
    "lock" => Raw, Reserved(Any, Rule::Lock), lock(true);
    "unlock" => Raw, Reserved(Any, Rule::Lock), lock(false);
    "clave/locked-by" => Raw, Reserved(Any, Rule::Literal), owner;
    "eval" => Expand, Reserved(One, Rule::Unknown), eval;
    "quasiquote" => Raw, Reserved(One, Rule::Unknown), quasiquote;
    "quote" => Raw, Reserved(One, Rule::Quote), quote;
    "fn" => Raw, Reserved(ParametersAndBody, Rule::Lambda), lambda(false);
    "macro" => Raw, Reserved(ParametersAndBody, Rule::Literal), lambda(true);
    "let" => Raw, Reserved(Any, Rule::Bind), bindings;
    "if" => Raw, Reserved(Three, Rule::Sequence), conditional;
    "do" => Raw, Reserved(Any, Rule::Local), local;
    "peek" => Raw, Reserved(One, Rule::Literal), peek;
    "map" => Raw, Reserved(Two, Rule::Apply), traversal(Traversal::Map);
    "filter" => Raw, Reserved(Two, Rule::Apply), traversal(Traversal::Filter);
    "find" => Raw, Reserved(Three, Rule::Apply), traversal(Traversal::Find);
    "apply" => Raw, Reserved(AtLeastTwo, Rule::Apply), apply;
    "clave/is-pure" => Raw, Reserved(One, Rule::Literal), predicate(Property::Pure);
    "clave/is-unwindable" => Raw, Reserved(One, Rule::Literal), predicate(Property::Unwindable);
    "clave/is-plain" => Raw, Reserved(One, Rule::Literal), predicate(Property::Plain);
    "clave/is-external" => Raw, Reserved(One, Rule::Literal), predicate(Property::External);
    "clave/is-volatile" => Raw, Reserved(One, Rule::Literal), predicate(Property::Volatile);
    "+" => Eager, Host(Pure), add;
    "-" => Eager, Host(Pure), subtract;
    "*" => Eager, Host(Pure), multiply;
    "=" => Eager, Host(Pure), eq;
    "<" => Eager, Host(Pure), less;
    "list" => Eager, Host(Pure), list;
    "get" => Eager, Host(Pure), get;
    "assoc" => Eager, Host(Pure), assoc;
    "cons" => Eager, Host(Pure), cons;
    "first" => Eager, Host(Pure), first;
    "last" => Eager, Host(Pure), last;
    "append" => Eager, Host(Pure), append;
    "concat" => Eager, Host(Pure), concat;
    "rest" => Eager, Host(Pure), rest;
    "keys" => Eager, Host(Pure), keys;
    "string->list" => Eager, Host(Pure), string_to_list;
    "list->string" => Eager, Host(Pure), list_to_string;
    "type-of" => Eager, Host(Pure), type_of;
    "fresh-id" => Eager, Host(Impure), fresh_id;
    "now-ms" => Eager, Host(Impure), now_ms;
    "read" => Eager, Host(Pure), parse;
    "print" => Eager, Host(Pure), render;
    "uneval" => Eager, Host(Pure), uneval;
    "clave/external-query" => Eager, Host(Pure), external_query;
    "clave/external-mutation" => Eager, Host(Pure), external_mutation;
}

// r[impl kernel.initial]
static VALUES: LazyLock<HashMap<&'static str, Value>> = LazyLock::new(|| {
    PRIMITIVES
        .iter()
        .map(|p| (p.name, Value::Native(p)))
        .collect()
});

// r[impl kernel.initial]
pub fn stock_primitives() -> &'static [Primitive] {
    PRIMITIVES
}

// r[impl kernel.initial]
pub fn stock(name: &str) -> Option<&'static Value> {
    VALUES.get(name)
}

// r[impl kernel.initial]
pub fn initial() -> Object {
    PRIMITIVES
        .iter()
        .filter(|p| p.syntax_rule().is_none())
        .map(|p| (Value::sym(p.name), Value::Native(p)))
        .collect::<OrdMap<_, _>>()
        .into()
}

// r[impl form.begin]
async fn begin(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    sequence(call.scope, &args, call.ctx).await
}

// r[impl locks.entries]
async fn owner(call: Call<'_>, path: Vec<Value>) -> Step<Value> {
    Ok(call
        .scope
        .globals
        .owner(&path)?
        .map(|key| Value::String(key.to_string()))
        .unwrap_or_else(|| Value::sym("false")))
}

// r[impl locks.entries]
async fn lock(call: Call<'_>, path: Vec<Value>, lock: bool) -> Step<Value> {
    if call.ctx.peeking {
        return Err(Stop::Impure(Box::new(call.form.clone())));
    }
    if call.scope.inspect {
        return Err(Error::ReadOnly("lock change in read-only evaluation").into());
    }
    call.scope.lock_global(&path, lock)?;
    Ok(Value::sym("true"))
}

// r[impl eval.fresh]
// r[impl eval.eval]
async fn eval(mut call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    Ok(force(call.eval(&args[0]).await?, call.scope.inspect).await?)
}

// r[impl form.quasiquote]
async fn quasiquote(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    crate::template::expand(call.scope, &args[0], 1, call.ctx).await
}

// r[impl form.quote]
async fn quote(_: Call<'_>, mut args: Vec<Value>) -> Step<Value> {
    Ok(args.remove(0))
}

// r[impl function.arguments]
// r[impl form.bindings]
async fn lambda(call: Call<'_>, args: Vec<Value>, is_macro: bool) -> Step<Value> {
    let mut args = args.into_iter();
    let Some(Value::List(params)) = args.next() else {
        unreachable!()
    };
    validate(&params)?;
    Ok(function(
        params,
        args.collect(),
        call.scope.locals.clone(),
        is_macro,
    ))
}

// r[impl scope.let-value]
// r[impl scope.shadow]
async fn bindings(mut call: Call<'_>, pairs: Vec<Value>) -> Step<Value> {
    if call.ctx.peeking {
        return Err(Stop::Impure(Box::new(call.form.clone())));
    }
    if call.scope.inspect && !pairs.is_empty() {
        return Err(Error::ReadOnly("binding in read-only evaluation").into());
    }
    if pairs.len() % 2 != 0 {
        return Err(Error::InvalidArguments("let expects name/value pairs").into());
    }
    let mut bound = OrdMap::new();
    for pair in pairs.as_chunks::<2>().0 {
        let key = name(&pair[0])?.to_owned();
        if bound.contains_key(&Value::sym(&key)) {
            return Err(Error::DuplicateBinding(key).into());
        }
        let value = call.eval(&pair[1]).await?;
        if call.scope.local_frame {
            call.scope.locals.insert(key.clone(), value.clone());
        } else {
            call.scope.bind_global(&key, value.clone())?;
        }
        bound.insert(Value::sym(key), value);
    }
    Ok(Value::Map(bound.into()))
}

// r[impl form.if]
async fn conditional(mut call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let test = force(call.eval(&args[0]).await?, call.scope.inspect).await?;
    call.eval(if test == Value::sym("false") {
        &args[2]
    } else {
        &args[1]
    })
    .await
}

// r[impl form.do]
async fn local(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let mut scope = call.scope.clone();
    scope.local_frame = true;
    let result = sequence(&mut scope, &args, call.ctx).await?;
    call.scope.globals = scope.globals;
    Ok(result)
}

// r[impl peek.dependencies]
async fn peek(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let mut preview = call.scope.clone();
    preview.inspect = true;
    let inner = Context {
        peeking: true,
        ..call.ctx
    };
    match expression(&mut preview, &args[0], inner).await {
        Ok(value) => Ok(force(value, true).await?),
        Err(Stop::Impure(form)) => Ok(*form),
        Err(error) => Err(error),
    }
}

// r[impl eval.list-traversal]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Traversal {
    Map,
    Filter,
    Find,
}

// r[impl eval.list-traversal]
async fn traversal(mut call: Call<'_>, args: Vec<Value>, operation: Traversal) -> Step<Value> {
    let callee = call.eval(&args[0]).await?;
    check_call(call.scope, &callee, call.form, call.ctx)?;
    let items = call.eval(&args[1]).await?;
    let items = match items {
        Value::Volatile(pending) => pending.read(call.inspecting()).await?,
        items => items,
    };
    let Value::List(items) = items else {
        return Err(Error::TypeMismatch("expected a list").into());
    };
    let mut output = Vector::new();
    for item in items {
        let value = invoke(
            call.scope,
            callee.clone(),
            vec![item.clone()],
            call.form,
            call.ctx,
        )
        .await?;
        if operation == Traversal::Map {
            output.push_back(value);
        } else if force(value, call.inspecting()).await? != Value::sym("false") {
            if operation == Traversal::Find {
                return Ok(item);
            }
            output.push_back(item);
        }
    }
    match args.get(2) {
        Some(fallback) => call.eval(fallback).await,
        None => Ok(Value::List(output)),
    }
}

// r[impl eval.apply]
async fn apply(mut call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let [target, prefix @ .., tail] = args.as_slice() else {
        unreachable!()
    };
    let callee = call.eval(target).await?;
    check_call(call.scope, &callee, call.form, call.ctx)?;
    let mut values = arguments(call.scope, prefix, call.ctx).await?;
    let Value::List(rest) = call.eval(tail).await? else {
        return Err(Error::InvalidArguments("apply expects a final list").into());
    };
    values.extend(rest);
    invoke(call.scope, callee, values, call.form, call.ctx).await
}

// r[impl value.predicates]
async fn predicate(call: Call<'_>, args: Vec<Value>, property: Property) -> Step<Value> {
    let yes = analysis::analyze(call.scope, &args[0]).satisfies(property);
    Ok(Value::sym(if yes { "true" } else { "false" }))
}

// r[impl kernel.initial]
macro_rules! native {
    ($name:ident, $prepare:ident, |$s:ident,$args:ident| $body:block) => {
        async fn $name(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
            fn run($s: &Call<'_>, $args: Vec<Value>) -> Result<Value, Error> $body
            let args = $prepare(args, call.inspecting()).await?;
            Ok(run(&call, args)?)
        }
    };
}
// r[impl kernel.initial]
async fn settled(args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Error> {
    let mut ready = Vec::with_capacity(args.len());
    for arg in args {
        ready.push(crate::force(arg, preview).await?);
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
        *first = crate::force(first.clone(), preview).await?;
    }
    Ok(args)
}
// r[impl primitive.collection]
async fn object_args(args: Vec<Value>, preview: bool) -> Result<Vec<Value>, Error> {
    let mut args = collection_arg(args, preview).await?;
    if let Some(key) = args.get_mut(1) {
        *key = crate::force(key.clone(), preview).await?;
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
    crate::read(s)
});
// r[impl primitive.serialization]
native!(render, settled, |_scope, args| {
    let [v] = args.as_slice() else {
        return Err(Error::InvalidArguments("print expects one value"));
    };
    Ok(Value::String(crate::print(v)))
});
// r[impl eval.uneval]
native!(uneval, unchanged, |_scope, args| {
    let [value] = args.as_slice() else {
        return Err(Error::InvalidArguments("uneval expects one value"));
    };
    crate::source::uneval(value)
});
// r[impl external.handle]
fn external(args: &[Value], query: bool) -> Result<Value, Error> {
    let [Value::String(peer), Value::List(parts)] = args else {
        return Err(Error::TypeMismatch("expected peer key and path list"));
    };
    let peer = peer
        .parse::<crate::PublicKey>()
        .map_err(|e| Error::InvalidPublicKey(e.to_string()))?;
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
