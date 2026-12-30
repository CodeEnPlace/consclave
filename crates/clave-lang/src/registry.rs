//! Each stock definition declares its calling convention, effects, operand requirements and handler.
use crate::{
    Arity::{AtLeast, Exact, MultipleOf, Range},
    Authority, Call, Error, NativeEffect,
    NativeEffect::{Impure, Pure},
    Object, Primitive, Value,
    analysis::{self, Property, Rule},
    eval::{Context, Step, Stop, arguments, check_call, expression, force, invoke, name, sequence},
    function::{function, validate},
    primitive::Mode::{Eager, Expand, Raw},
};
use futures::FutureExt;
use im::{OrdMap, Vector};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    num::NonZeroUsize,
    sync::LazyLock,
};

// r[impl host.native]
#[derive(Clone, Copy)]
pub(crate) enum Policy {
    Reserved(Rule),
    Host(NativeEffect),
}
use Policy::{Host, Reserved};

// r[impl kernel.initial]
macro_rules! stock {
    ($($name:literal => $mode:ident, $policy:expr, $arity:expr $(=> $syntax:ident)?, $handler:ident$(($param:expr))?;)+) => {
        static PRIMITIVES: &[Primitive] = &[$(
            Primitive::new($name, $mode, $policy, $arity, |call, args| $handler(call, args $(, $param)?).boxed())
                $(.with_syntax($syntax))?,
        )+];
    };
}

// r[impl kernel.initial]
// r[impl eval.namespace]
stock! {
    "do" => Raw, Reserved(Rule::Sequence), AtLeast(0), sequence_forms;
    "lock" => Raw, Reserved(Rule::Lock), AtLeast(1), lock(Lock::Caller);
    "unlock" => Raw, Reserved(Rule::Lock), AtLeast(1), lock(Lock::Unlock);
    "lock-for" => Raw, Reserved(Rule::Lock), AtLeast(2), lock(Lock::Named);
    "clave/locked-by" => Raw, Reserved(Rule::Literal), AtLeast(1), owner;
    "eval" => Expand, Reserved(Rule::Unknown), Exact(1), eval;
    "quasiquote" => Raw, Reserved(Rule::Unknown), Exact(1), quasiquote;
    "quote" => Raw, Reserved(Rule::Quote), Exact(1), quote;
    "fn" => Raw, Reserved(Rule::Lambda), AtLeast(2) => parameters, lambda(false);
    "macro" => Raw, Reserved(Rule::Literal), AtLeast(2) => parameters, lambda(true);
    "let" => Raw, Reserved(Rule::Bind), MultipleOf(NonZeroUsize::new(2).unwrap()) => binding_names, bindings;
    "if" => Raw, Reserved(Rule::Sequence), Exact(3), conditional;
    "peek" => Raw, Reserved(Rule::Literal), Exact(1), peek;
    "map" => Raw, Reserved(Rule::Traversal), Exact(2), map;
    "apply" => Raw, Reserved(Rule::Apply), AtLeast(2), apply;
    "clave/is-pure" => Raw, Reserved(Rule::Literal), Exact(1), predicate(Property::Pure);
    "clave/is-unwindable" => Raw, Reserved(Rule::Literal), Exact(1), predicate(Property::Unwindable);
    "clave/is-plain" => Raw, Reserved(Rule::Literal), Exact(1), predicate(Property::Plain);
    "clave/is-external" => Raw, Reserved(Rule::Literal), Exact(1), predicate(Property::External);
    "clave/is-volatile" => Raw, Reserved(Rule::Literal), Exact(1), predicate(Property::Volatile);
    "+" => Eager, Host(Pure), AtLeast(0), add;
    "-" => Eager, Host(Pure), AtLeast(1), subtract;
    "*" => Eager, Host(Pure), AtLeast(0), multiply;
    "=" => Eager, Host(Pure), Exact(2), eq;
    "<" => Eager, Host(Pure), Exact(2), less;
    "list" => Eager, Host(Pure), AtLeast(0), list;
    "get" => Eager, Host(Pure), Range { min: 2, max: 3 }, get;
    "get-deep" => Eager, Host(Pure), Range { min: 2, max: 3 }, get_deep;
    "set" => Eager, Host(Pure), Exact(3), set;
    "set-deep" => Eager, Host(Pure), Exact(3), set_deep;
    "len" => Eager, Host(Pure), Exact(1), len;
    "cons" => Eager, Host(Pure), Exact(2), cons;
    "append" => Eager, Host(Pure), Exact(2), append;
    "concat" => Eager, Host(Pure), AtLeast(0), concat;
    "rest" => Eager, Host(Pure), Exact(1), rest;
    "keys" => Eager, Host(Pure), Exact(1), keys;
    "string->list" => Eager, Host(Pure), Exact(1), string_to_list;
    "list->string" => Eager, Host(Pure), Exact(1), list_to_string;
    "type-of" => Eager, Host(Pure), Exact(1), type_of;
    "fresh-id" => Eager, Host(Impure), Exact(0), fresh_id;
    "now-ms" => Eager, Host(Impure), Exact(0), now_ms;
    "wasm/call" => Eager, Host(Pure), Exact(3), wasm_call;
    "read" => Eager, Host(Pure), Exact(1), parse;
    "print" => Eager, Host(Pure), Exact(1), render;
    "uneval" => Eager, Host(Pure), Exact(1), uneval;
    "clave/external-query" => Eager, Host(Pure), Exact(1), external_query;
    "clave/external-mutation" => Eager, Host(Pure), Exact(1), external_mutation;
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
// r[impl eval.list-traversal]
fn stock_lisp() -> impl Iterator<Item = (Value, Value)> {
    // r[impl kernel.initial]
    static FORMS: LazyLock<[(Value, Value); 2]> = LazyLock::new(|| {
        [
            ("filter", include_str!("filter.cl")),
            ("find", include_str!("find.cl")),
        ]
        .map(|(name, source)| {
            (
                Value::sym(name),
                crate::read(source).expect("valid stock Lisp source"),
            )
        })
    });
    FORMS.iter().map(|(name, form)| {
        let (_, value) = crate::evaluate(crate::Scope::default(), form)
            .now_or_never()
            .expect("constructing stock callables does not suspend")
            .expect("valid stock Lisp definition");
        (name.clone(), value)
    })
}

// r[impl kernel.initial]
pub fn initial() -> Object {
    PRIMITIVES
        .iter()
        .filter(|p| p.syntax_rule().is_none())
        .map(|p| (Value::sym(p.name), Value::Native(p)))
        .chain(stock_lisp())
        .collect::<OrdMap<_, _>>()
        .into()
}

// r[impl wasm.call]
async fn wasm_call(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let [module, export, args]: [Value; 3] = args.try_into().expect("registry checked arity");
    let Value::String(export) = export else {
        return Err(Error::TypeMismatch("wasm/call expects an export name string").into());
    };
    let (Value::Blob(module), Value::List(args)) = (module, args) else {
        return Err(Error::Host(format!(
            "wasm/call {export:?}: expected a module blob and a list of arguments"
        ))
        .into());
    };
    Ok(call
        .scope
        .host
        .as_ref()
        .ok_or(Error::NoHost)?
        .wasm_call(module, export, args)
        .await?)
}

// r[impl form.do]
async fn sequence_forms(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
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

// r[impl locks.for]
enum Lock {
    Caller,
    Named,
    Unlock,
}

// r[impl locks.entries]
// r[impl locks.for]
async fn lock(call: Call<'_>, path: Vec<Value>, lock: Lock) -> Step<Value> {
    if call.ctx.peeking {
        return Err(Stop::Impure(Box::new(call.form.clone())));
    }
    if call.scope.inspect {
        return Err(Error::ReadOnly("lock change in read-only evaluation").into());
    }
    match lock {
        Lock::Caller => call.scope.lock_global(&path, true)?,
        Lock::Unlock => call.scope.lock_global(&path, false)?,
        Lock::Named => {
            let who = call.scope.effective_authority();
            if !who.is_admin {
                return Err(Error::AdminMembershipRequired.into());
            }
            let [Value::String(text), path @ ..] = path.as_slice() else {
                return Err(
                    Error::TypeMismatch("lock-for expects a literal owner key string").into(),
                );
            };
            let owner = text
                .parse()
                .map_err(|_| Error::InvalidArguments("invalid lock owner public key"))?;
            call.scope.globals.assign_lock(path, who, Some(owner))?;
        }
    }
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

// r[impl eval.parameter-validation]
fn parameters(args: &mut dyn Iterator<Item = &Value>) -> Result<(), Error> {
    let Some(Value::List(params)) = args.next() else {
        return Err(Error::InvalidArguments("expected a parameter list"));
    };
    validate(params)
}

// r[impl scope.let-value]
fn binding_names(args: &mut dyn Iterator<Item = &Value>) -> Result<(), Error> {
    let mut names = HashSet::new();
    for key in args.step_by(2) {
        let key = name(key)?;
        if !names.insert(key) {
            return Err(Error::DuplicateBinding(key.to_owned()));
        }
    }
    Ok(())
}

// r[impl function.arguments]
// r[impl form.bindings]
async fn lambda(call: Call<'_>, args: Vec<Value>, is_macro: bool) -> Step<Value> {
    let mut args = args.into_iter();
    let Some(Value::List(params)) = args.next() else {
        unreachable!()
    };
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
    let mut bound = OrdMap::new();
    for pair in pairs.as_chunks::<2>().0 {
        let key = name(&pair[0])?.to_owned();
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
async fn map(mut call: Call<'_>, args: Vec<Value>) -> Step<Value> {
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
        output
            .push_back(invoke(call.scope, callee.clone(), vec![item], call.form, call.ctx).await?);
    }
    Ok(Value::List(output))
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
    Ok(Value::sym(if args[0] == args[1] {
        "true"
    } else {
        "false"
    }))
});
// r[impl builtin.logic]
native!(less, settled, |_scope, args| {
    Ok(Value::sym(if args[0].cmp(&args[1]) == Ordering::Less {
        "true"
    } else {
        "false"
    }))
});
// r[impl primitive.list-access]
fn index(key: &Value, len: usize) -> Result<Option<usize>, Error> {
    let Value::Number(n) = key else {
        return Err(Error::TypeMismatch("expected an integer list index"));
    };
    if n.0.fract() != 0.0 {
        return Err(Error::TypeMismatch("expected an integer list index"));
    }
    let n = if n.0 < 0.0 { len as f64 + n.0 } else { n.0 };
    Ok((n >= 0.0 && n < len as f64).then_some(n as usize))
}

// r[impl primitive.collection]
// r[impl primitive.list-access]
fn entry<'a>(collection: &'a Value, key: &Value) -> Result<Option<&'a Value>, Error> {
    match collection {
        Value::Map(map) => Ok(map.entries.get(key)),
        Value::List(xs) => Ok(index(key, xs.len())?.and_then(|i| xs.get(i))),
        _ => Err(Error::TypeMismatch("expected a list or object")),
    }
}

// r[impl primitive.collection]
// r[impl primitive.list-access]
fn replace(
    mut collection: Value,
    key: Value,
    mut value: Value,
    who: Authority,
) -> Result<Value, Error> {
    match &mut collection {
        Value::Map(map) => map.set(key, value, who)?,
        Value::List(xs) => {
            let i =
                index(&key, xs.len())?.ok_or(Error::InvalidArguments("list index out of range"))?;
            crate::object::preserve(&xs[i], &mut value, who)?;
            xs.set(i, value);
        }
        _ => return Err(Error::TypeMismatch("expected a list or object")),
    }
    Ok(collection)
}

// r[impl volatile.demand]
async fn outer(value: Value, preview: bool) -> Result<Value, Error> {
    match value {
        Value::Volatile(call) => call.read(preview).await,
        v => Ok(v),
    }
}

// r[impl primitive.collection]
// r[impl primitive.list-access]
async fn get(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let collection = outer(args[0].clone(), call.inspecting()).await?;
    let key = force(args[1].clone(), call.inspecting()).await?;
    Ok(entry(&collection, &key)?
        .or_else(|| args.get(2))
        .cloned()
        .unwrap_or_else(|| Value::list([])))
}

// r[impl primitive.collection]
// r[impl primitive.list-access]
async fn set(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let collection = outer(args[0].clone(), call.inspecting()).await?;
    let key = force(args[1].clone(), call.inspecting()).await?;
    Ok(replace(collection, key, args[2].clone(), call.authority())?)
}

// r[impl primitive.collection]
async fn len(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let len = match outer(args[0].clone(), call.inspecting()).await? {
        Value::Map(map) => map.entries.len(),
        Value::List(xs) => xs.len(),
        _ => return Err(Error::TypeMismatch("len expects a list or object").into()),
    };
    Ok(Value::num(len as f64))
}

// r[impl primitive.collection]
async fn get_deep(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let Value::List(path) = outer(args[1].clone(), call.inspecting()).await? else {
        return Err(Error::TypeMismatch("expected a path list").into());
    };
    let mut value = args[0].clone();
    for key in path {
        let collection = outer(value, call.inspecting()).await?;
        let key = force(key, call.inspecting()).await?;
        let Some(child) = entry(&collection, &key)? else {
            return Ok(args.get(2).cloned().unwrap_or_else(|| Value::list([])));
        };
        value = child.clone();
    }
    Ok(value)
}

// r[impl primitive.collection]
// r[impl locks.entries]
async fn set_deep(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let Value::List(path) = outer(args[1].clone(), call.inspecting()).await? else {
        return Err(Error::TypeMismatch("expected a path list").into());
    };
    let mut collection = args[0].clone();
    let mut replacement = args[2].clone();
    let who = call.authority();
    if path.is_empty() {
        crate::object::preserve(&collection, &mut replacement, who)?;
        return Ok(replacement);
    }
    let mut parents = Vec::with_capacity(path.len());
    let mut keys = path.into_iter().peekable();
    while let Some(key) = keys.next() {
        collection = outer(collection, call.inspecting()).await?;
        let key = force(key, call.inspecting()).await?;
        if keys.peek().is_none() {
            replacement = replace(collection, key, replacement, who)?;
            break;
        }
        let child = entry(&collection, &key)?
            .cloned()
            .ok_or(Error::MissingKey)?;
        parents.push((collection, key));
        collection = child;
    }
    for (parent, key) in parents.into_iter().rev() {
        replacement = replace(parent, key, replacement, who)?;
    }
    Ok(replacement)
}

// r[impl primitive.list-access]
native!(append, collection_arg, |_scope, args| {
    let [Value::List(xs), value] = args.as_slice() else {
        return Err(Error::TypeMismatch("append expects a list and value"));
    };
    let mut xs = xs.clone();
    xs.push_back(value.clone());
    Ok(Value::List(xs))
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
    Ok(Value::String(crate::print(&args[0])))
});
// r[impl eval.uneval]
native!(uneval, unchanged, |_scope, args| {
    crate::source::uneval(&args[0])
});
// r[impl external.handle]
fn external(args: &[Value], query: bool) -> Result<Value, Error> {
    let [Value::String(peer)] = args else {
        return Err(Error::TypeMismatch("expected external service key"));
    };
    let peer = peer
        .parse::<crate::PublicKey>()
        .map_err(|e| Error::InvalidPublicKey(e.to_string()))?;
    Ok(if query {
        Value::ExternalQuery(peer)
    } else {
        Value::ExternalMutation(peer)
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
native!(fresh_id, unchanged, |_scope, _args| {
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
native!(now_ms, unchanged, |_scope, _args| {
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
    Ok(Value::sym(match &args[0] {
        Value::Number(_) => "number",
        Value::Symbol(_) => "symbol",
        Value::String(_) => "string",
        Value::List(_) => "list",
        Value::Map(_) => "map",
        Value::Blob(_) => "blob",
        Value::ExternalQuery(..) | Value::ExternalMutation(..) => "external",
        Value::Native(..) => "native",
        Value::Volatile(_) => "volatile",
    }))
});
