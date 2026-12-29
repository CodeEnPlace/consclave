//! Reserved operator spellings and their evaluation and inspection rules.
use crate::{
    Call, Error, NativeEffect, Primitive, Value,
    eval::{
        Context, Step, Stop, arguments, check_call, expression, force, invoke, name, sequence,
        traverse,
    },
    function::{function, validate},
};
use futures::FutureExt;
use im::{OrdMap, Vector};

// r[impl inspect.effects]
#[derive(Clone, Copy)]
pub(crate) enum Analysis {
    Literal,
    Unknown,
    Sequence,
    Local,
    Bind,
    Lock,
    Apply,
}

// r[impl eval.namespace]
#[derive(Clone, Copy)]
enum Shape {
    Any,
    One,
    Two,
    Three,
    Apply,
    Lambda,
}

// r[impl eval.namespace]
pub(crate) struct Syntax {
    pub(crate) primitive: Primitive,
    pub(crate) analysis: Analysis,
    shape: Shape,
}

// r[impl eval.namespace]
impl Shape {
    // r[impl eval.namespace]
    fn accepts(self, form: &Vector<Value>) -> bool {
        let arity = form.len() - 1;
        match self {
            Self::Any => true,
            Self::One => arity == 1,
            Self::Two => arity == 2,
            Self::Three => arity == 3,
            Self::Apply => arity >= 2,
            Self::Lambda => arity >= 2 && matches!(form.get(1), Some(Value::List(_))),
        }
    }
}

// r[impl eval.namespace]
macro_rules! forms {
    ($($name:literal => $kind:ident $handler:ident($shape:ident, $analysis:ident)),* $(,)?) => {
        pub(crate) fn resolve(form: &Vector<Value>) -> Option<&'static Syntax> {
            let Value::Symbol(name) = form.front()? else { return None };
            let syntax = match name.as_str() {
                $($name => &const { Syntax {
                    primitive: Primitive::$kind($name, NativeEffect::Pure, |call, args| $handler(call, args).boxed()),
                    analysis: Analysis::$analysis,
                    shape: Shape::$shape,
                } },)*
                _ => return None,
            };
            syntax.shape.accepts(form).then_some(syntax)
        }
    };
}

// r[impl eval.namespace]
forms! {
    "begin" => form begin(Any, Sequence),
    "lock" => form lock(Any, Lock),
    "unlock" => form lock(Any, Lock),
    "clave/locked-by" => form owner(Any, Literal),
    "eval" => expander eval(One, Unknown),
    "quasiquote" => form quasiquote(One, Unknown),
    "quote" => form quote(One, Literal),
    "fn" => form lambda(Lambda, Literal),
    "macro" => form lambda(Lambda, Literal),
    "let" => form bindings(Any, Bind),
    "if" => form conditional(Three, Sequence),
    "do" => form local(Any, Local),
    "peek" => form peek(One, Literal),
    "map" => form traversal(Two, Apply),
    "filter" => form traversal(Two, Apply),
    "find" => form traversal(Three, Apply),
    "apply" => form apply(Apply, Apply),
    "clave/is-pure" => form predicate(One, Literal),
    "clave/is-unwindable" => form predicate(One, Literal),
    "clave/is-plain" => form predicate(One, Literal),
    "clave/is-external" => form predicate(One, Literal),
    "clave/is-volatile" => form predicate(One, Literal),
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
async fn lock(call: Call<'_>, path: Vec<Value>) -> Step<Value> {
    if call.ctx.peeking {
        return Err(Stop::Impure(Box::new(call.form.clone())));
    }
    if call.scope.inspect {
        return Err(Error::ReadOnly("lock change in read-only evaluation").into());
    }
    call.scope
        .lock_global(&path, call.primitive.name == "lock")?;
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
async fn lambda(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    let mut args = args.into_iter();
    let Some(Value::List(params)) = args.next() else {
        unreachable!()
    };
    validate(&params)?;
    Ok(function(
        params,
        args.collect(),
        call.scope.locals.clone(),
        call.primitive.name == "macro",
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
async fn traversal(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    traverse(
        call.scope,
        call.primitive.name,
        &args[0],
        &args[1],
        args.get(2),
        call.form,
        call.ctx,
    )
    .await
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
async fn predicate(call: Call<'_>, args: Vec<Value>) -> Step<Value> {
    Ok(crate::inspect::predicate(
        call.scope,
        call.primitive.name,
        &args[0],
    ))
}
