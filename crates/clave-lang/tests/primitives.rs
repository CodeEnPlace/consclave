#![recursion_limit = "256"]

use clave_lang::{
    Error, Host,
    NativeEffect::{Impure, Pure},
    Primitive, Scope, Value, evaluate, evaluate_read_only, read,
};
use futures::{FutureExt, executor::block_on};
use std::sync::Arc;

// r[verify host.native]
static EAGER: Primitive = Primitive::function("eager", Pure, |_, args| {
    async move { Ok(Value::list(args)) }.boxed()
});
// r[verify host.native]
static SKIP: Primitive = Primitive::form("skip", Pure, |mut call, args| {
    async move {
        let [_, selected] = args.as_slice() else {
            return Err(Error::InvalidArguments("skip expects two operands").into());
        };
        call.eval(selected).await
    }
    .boxed()
});
// r[verify host.native]
static EXPAND: Primitive = Primitive::expander("expand", Pure, |_, args| {
    async move {
        let [_, expansion] = args.as_slice() else {
            return Err(Error::InvalidArguments("expand expects two operands").into());
        };
        Ok(expansion.clone())
    }
    .boxed()
});
// r[verify host.native]
static DENIED: Primitive = Primitive::function("denied", Pure, |_, _| panic!("denied handler ran"));
// r[verify host.native]
static IMPURE: Primitive =
    Primitive::function("impure", Impure, |_, _| panic!("impure handler ran"));
// r[verify host.native]
static BIND: Primitive = Primitive::function("bind", Pure, |mut call, _| {
    async move {
        call.bind_global("x", Value::num(8.))?;
        Ok(Value::sym("x"))
    }
    .boxed()
});

// r[verify host.native]
struct LocalHost;
// r[verify host.native]
impl Host for LocalHost {
    // r[verify host.native]
    fn pure_native(&self, name: &str) -> bool {
        name != "denied"
    }
    // r[verify host.native]
    fn call(&self, _: &Value, _: Vec<Value>) -> Result<Value, Error> {
        Err(Error::NoHost)
    }
}

// r[verify host.native]
// r[verify eval.macro-scope]
#[test]
fn registered_primitives_share_the_evaluator_and_keep_their_operand_conventions() {
    let mut scope = Scope {
        host: Some(Arc::new(LocalHost)),
        ..Scope::default()
    };
    for primitive in [&EAGER, &SKIP, &EXPAND] {
        scope.install(primitive).unwrap();
    }
    let (scope, result) = block_on(evaluate(scope, &read(
        "(do (let alias expand) ((fn () (let x 3) (eager (skip missing x) (alias missing (if true x missing))))))"
    ).unwrap())).unwrap();
    assert_eq!(result, read("(3 3)").unwrap());
    assert_eq!(
        block_on(evaluate_read_only(
            &scope,
            &read("(alias missing 7)").unwrap()
        ))
        .unwrap(),
        Value::num(7.)
    );
    assert!(matches!(
        block_on(evaluate_read_only(
            &scope,
            &read("(alias missing (let x missing))").unwrap()
        )),
        Err(Error::ReadOnly(_))
    ));
    for form in ["(clave/is-pure alias)", "(clave/is-unwindable (alias 0 1))"] {
        assert_eq!(
            block_on(evaluate_read_only(&scope, &read(form).unwrap())).unwrap(),
            Value::sym("false")
        );
    }
}

// r[verify host.native]
// r[verify query.read-only]
#[test]
fn reads_require_declared_purity_and_host_approval_before_evaluating_arguments() {
    let mut scope = Scope::default();
    for primitive in [&EAGER, &IMPURE, &DENIED, &BIND] {
        scope.install(primitive).unwrap();
    }
    assert!(matches!(
        block_on(evaluate_read_only(
            &scope,
            &read("(eager missing)").unwrap()
        )),
        Err(Error::ReadOnly(_))
    ));
    scope.host = Some(Arc::new(LocalHost));
    for form in [
        "(denied missing)",
        "(impure missing)",
        "(apply denied missing)",
        "(bind)",
    ] {
        assert!(
            matches!(
                block_on(evaluate_read_only(&scope, &read(form).unwrap())),
                Err(Error::ReadOnly(_))
            ),
            "{form}"
        );
    }
    assert_eq!(scope.lookup("x"), None);
    let (scope, _) = block_on(evaluate(scope, &read("(bind)").unwrap())).unwrap();
    assert_eq!(scope.lookup("x"), Some(&Value::num(8.)));
}

// r[verify eval.namespace]
#[test]
fn malformed_reserved_calls_fault_despite_an_accepting_local_binding() {
    let (scope, _) = block_on(evaluate(
        Scope::default(),
        &read("(let if (fn (& xs) 6))").unwrap(),
    ))
    .unwrap();
    let result = block_on(evaluate(
        scope,
        &read("((fn () (let if (fn () 7)) (if)))").unwrap(),
    ));
    assert!(matches!(
        result,
        Err(Error::PrimitiveOperands {
            name: "if",
            count: 0,
            ..
        })
    ));
}

// r[verify inspect.effects]
#[test]
fn malformed_reserved_forms_do_not_inherit_an_accepting_bindings_purity() {
    for form in [
        "(do (let quote (fn () 1)) (clave/is-pure (quote)))",
        "(do (let fn (fn () 1)) (clave/is-pure (fn)))",
    ] {
        assert_eq!(
            block_on(evaluate(Scope::default(), &read(form).unwrap()))
                .unwrap()
                .1,
            Value::sym("false")
        );
    }
}
