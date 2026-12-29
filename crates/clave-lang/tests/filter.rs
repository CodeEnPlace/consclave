use clave_lang::{Scope, Value, evaluate, read};
use futures::executor::block_on;

// r[verify eval.list-traversal]
// r[verify kernel.initial]
#[test]
fn stock_filter_is_an_ordinary_rebindable_lisp_callable() {
    let scope = Scope {
        globals: clave_lang::initial(),
        ..Default::default()
    };
    assert!(matches!(
        scope.lookup("filter"),
        Some(Value::Function { .. })
    ));
    let (scope, _) = block_on(evaluate(
        scope,
        &read("(let filter (fn (a b) 'replaced))").unwrap(),
    ))
    .unwrap();
    let (_, value) = block_on(evaluate(scope, &read("(filter 1 2)").unwrap())).unwrap();
    assert_eq!(value, Value::sym("replaced"));
    let mut isolated = Scope::default();
    isolated
        .bind_global(
            "select",
            clave_lang::initial().entries[&Value::sym("filter")].clone(),
        )
        .unwrap();
    let (_, value) = block_on(evaluate(
        isolated,
        &read("(select (fn (x) x) '(false kept))").unwrap(),
    ))
    .unwrap();
    assert_eq!(value, read("(kept)").unwrap());
}

// r[verify eval.list-traversal]
#[test]
fn filter_preserves_original_items_truthiness_and_order() {
    let scope = Scope {
        globals: clave_lang::initial(),
        ..Default::default()
    };
    for (source, expected) in [
        (
            "(filter (fn (item) (if (= item 'b) false ())) '(a b (c) false a))",
            "(a (c) false a)",
        ),
        ("(apply filter (list (fn (x) x) '(a false b)))", "(a b)"),
        ("(filter (macro (item) item) '(false a (b)))", "(a (b))"),
        (
            "(do (let p (fn (x) false)) (filter (do (let p (fn (x) true)) p) (if (p 1) '(1) ())))",
            "(1)",
        ),
        ("(filter 42 ())", "()"),
        (
            "(do (let saved filter filter 0) (saved (fn (x) true) '(1 2)))",
            "(1 2)",
        ),
    ] {
        let (_, value) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(value, read(expected).unwrap(), "{source}");
    }
    let error = block_on(evaluate(
        scope,
        &read("(filter (fn (x) (if (= x 2) first-fault (if (= x 3) second-fault true))) '(1 2 3))")
            .unwrap(),
    ))
    .err()
    .unwrap();
    assert!(matches!(error, clave_lang::Error::UnboundSymbol(name) if name == "first-fault"));
}
