use clave_lang::{Scope, Value, evaluate, read};

#[test]
fn partial_call_keeps_lexical_arguments_and_defers_optional_defaults() {
    let form = read("((((fn (x) (fn (a b (c x)) c)) 9) 1) 2)").unwrap();
    let (_, result) = futures::executor::block_on(evaluate(Scope::default(), &form)).unwrap();
    assert_eq!(result, Value::num(9.));
}

#[test]
fn inspection_follows_rebindings_and_never_runs_an_external() {
    let forms = [
        (
            "(begin (let f (fn () (let x 1) x)) (clave/is-pure f))",
            "false",
        ),
        (
            "(begin (let f (fn () (let x 1) x)) (clave/is-unwindable f))",
            "true",
        ),
        ("(clave/is-unwindable (do (let x 1) x))", "true"),
        ("(clave/is-pure unknown)", "false"),
        (
            "(begin (let ok (fn () 1) f (fn () (ok))) (let ok (fn () (let x 1))) (clave/is-pure f))",
            "false",
        ),
        (
            "(begin (let safe (fn () 1) f (fn (unknown) (let safe unknown) (safe))) (clave/is-unwindable f))",
            "false",
        ),
    ];
    for (source, want) in forms {
        let (_, v) =
            futures::executor::block_on(evaluate(Scope::default(), &read(source).unwrap()))
                .unwrap();
        assert_eq!(v, Value::sym(want), "{source}");
    }
}

#[test]
fn macro_wrappers_keep_operands_unevaluated_and_templates_splice_in_order() {
    let form = read(
        "(begin (let m (macro (a b) '42) p (m missing)) (let xs '(2 3)) `(,(p missing) ,@xs))",
    )
    .unwrap();
    let (_, v) = futures::executor::block_on(evaluate(Scope::default(), &form)).unwrap();
    assert_eq!(
        v,
        Value::list([Value::num(42.), Value::num(2.), Value::num(3.)])
    );
}
