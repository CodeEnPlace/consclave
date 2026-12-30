use clave_lang::{Error, Scope, evaluate, initial, read};
use futures::executor::block_on;

// r[verify eval.uneval]
// r[verify eval.fresh]
// r[verify value.callable-order]
// r[verify function.partial]
// r[verify form.macro]
#[test]
fn procedures_macros_and_partials_are_ordinary_list_values() {
    let scope = Scope {
        globals: initial(),
        ..Scope::default()
    };
    for (source, expected) in [
        ("(uneval (fn (x) (+ x 1)))", "(proc (x) (+ x 1))"),
        ("(uneval (macro (form) form))", "(macro-proc (form) form)"),
        ("((fn (x y) (+ x y)) 7)", "(proc (y) (+ 7 y))"),
        ("(type-of (fn () 1))", "list"),
        ("(get (fn () 1) 0)", "proc"),
        ("(len (set (set {} (fn (x) x) 1) '(proc (x) x) 2))", "1"),
        ("(= (fn (x) x) (fn (y) y))", "false"),
        ("(= (macro (x) x) (fn (x) x))", "false"),
        ("((eval (uneval ((fn (x y) (+ x y)) 7))) 8)", "15"),
        ("((macro (a b) a) 3 missing)", "3"),
    ] {
        let (_, result) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(result, read(expected).unwrap(), "{source}");
    }
}

// r[verify function.capture]
// r[verify function.late]
// r[verify scope.shadow]
// r[verify eval.eval]
#[test]
fn lexical_references_close_over_values_and_dynamic_eval_reads_the_call_frame() {
    let scope = Scope {
        globals: initial(),
        ..Scope::default()
    };
    let setup = read(
        "(do (let global 1
          build (fn (x) (fn (v) (list x v global)))
          f (build 2) g (build 3)
          shadow ((fn (x) (fn (x) x)) 5)
          dynamic ((fn (hidden) (fn (name) (eval name))) 7))
        (let global 9)
        (list (= f g) (f 4) (g 4) (shadow 6) (dynamic 'global)))",
    )
    .unwrap();
    let (scope, result) = block_on(evaluate(scope, &setup)).unwrap();
    assert_eq!(result, read("(false (2 4 9) (3 4 9) 6 9)").unwrap());
    let error = block_on(evaluate(scope, &read("(dynamic 'hidden)").unwrap()))
        .err()
        .unwrap();
    assert!(matches!(error, Error::UnboundSymbol(name) if name == "hidden"));
}
