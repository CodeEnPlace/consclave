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
