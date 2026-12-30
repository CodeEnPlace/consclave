use clave_lang::{NativeEffect, Primitive, Scope, Value, evaluate, read};
use futures::{FutureExt, executor::block_on};

// r[verify value.predicate-inspection]
// r[verify eval.namespace]
#[test]
fn analysis_uses_the_selected_primitive_through_aliases() {
    // r[verify eval.namespace]
    static IMPOSTOR: Primitive = Primitive::form("quote", NativeEffect::Pure, |_, _| {
        async { panic!("inspecting an operand ran a handler") }.boxed()
    });
    let mut scope = Scope::default();
    scope
        .bind_global("impostor", Value::Native(&IMPOSTOR))
        .unwrap();
    let (scope, _) = block_on(evaluate(
        scope,
        &read("(let literal quote make-fn fn)").unwrap(),
    ))
    .unwrap();
    for (source, expected) in [
        ("(clave/is-plain (literal (not-called)))", true),
        ("(clave/is-plain (impostor (not-called)))", false),
        ("(clave/is-pure (literal))", false),
        ("(clave/is-plain (literal))", false),
        ("(clave/is-unwindable (make-fn () (let changed 1)))", true),
        ("(clave/is-pure (make-fn () (let changed 1)))", false),
        ("(clave/is-pure (make-fn bad-params 7))", false),
    ] {
        let value = block_on(evaluate(scope.clone(), &read(source).unwrap()))
            .unwrap()
            .1;
        assert_eq!(
            value,
            Value::sym(if expected { "true" } else { "false" }),
            "{source}"
        );
    }
}

// r[verify inspect.effects]
// r[verify peek.dependencies]
// r[verify function.capture]
#[test]
fn captured_callables_remain_inspectable_in_operator_position() {
    for (source, expected) in [
        (
            "(do (let f ((fn (p) (fn () (p ok))) quote)) (clave/is-pure f))",
            "true",
        ),
        (
            "(do (let f ((fn (p) (fn () (p ok))) quote)) (peek (f)))",
            "ok",
        ),
        (
            "(do (let f ((fn (p) (fn () (p))) (fn () 9))) (clave/is-pure f))",
            "true",
        ),
        (
            "(do (let f ((fn (p) (fn () (p))) (fn () 9))) (peek (f)))",
            "9",
        ),
        ("(clave/is-pure ('(proc () 9)))", "true"),
        ("(do (let proc (fn () 4)) (clave/is-pure (proc)))", "false"),
        ("(clave/is-pure ('(macro-proc () 9)))", "false"),
        (
            "(do (let f ((fn (p) (fn () (p))) if)) (clave/is-pure f))",
            "false",
        ),
    ] {
        let (_, value) = block_on(evaluate(Scope::default(), &read(source).unwrap())).unwrap();
        assert_eq!(value, read(expected).unwrap(), "{source}");
    }
}
