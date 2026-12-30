//! Captured values become operands in callable source before that source can be inspected or executed.
use clave_lang::{Scope, Value, evaluate, evaluate_read_only, initial, read};

// r[verify function.capture]
// r[verify eval.uneval]
#[test]
fn specialization_respects_binding_positions_quotes_and_caller_syntax() {
    for (source, expected) in [
        (
            "(do (let f ((fn (x) (fn (a (b x) (x b)) (list a b x))) 7)) (f 1))",
            "(1 7 7)",
        ),
        (
            "(do (let f ((fn (x) (fn () (let p x x 8 y x) (list p y))) 7)) (f))",
            "(7 8)",
        ),
        (
            "(do (let f ((fn (x) (fn () (list 'x {key x} `(x ,x `(,x ,,x))))) 7)) (f))",
            "(x {key x} (x 7 (quasiquote ((unquote x) (unquote 7)))))",
        ),
        (
            "(do (let f ((fn (x) (fn (flag) (if flag (let x 1) ()) x)) 7)) (list (f false) (f true)))",
            "(7 1)",
        ),
        (
            "(do (let f ((fn (x) (fn () (let y x) ((fn (x) (list x y)) 8))) 7)) (f))",
            "(8 7)",
        ),
        ("(do (let f ((fn (x q) (fn () (q x))) 7 quote)) (f))", "x"),
        (
            "(do (let x 'global f ((fn (x) (fn () (eval 'x))) 'ambient)) (f))",
            "global",
        ),
        (
            "(do (let p ((macro (a b) (list 'quote (list a b))) (+ 1 2))) (p never-bound))",
            "((+ 1 2) never-bound)",
        ),
        (
            "(do (let f ((fn (n) (fn () (n 5 2))) +) + (fn (a b) 42)) (f))",
            "7",
        ),
        (
            "(do (let original ((fn (x) (let y x) (fn () (= x y))) (fn () 1))) ((eval (uneval original))))",
            "true",
        ),
        (
            "(do (let f ((fn (x) (fn ((a (let x 8)) (b x)) (list x b))) 7))
               (list (f) (f 0)))",
            "((8 8) (7 7))",
        ),
        (
            "(do (let x 42 f ((fn (proc x) (fn () ((proc () x)))) 'decoy 7)) (f))",
            "42",
        ),
        (
            "(do (let f ((fn (x) (fn ((a (if true (let x 8) ())) (b x) (x 9)) (list a b x))) 7))
                (list (f) (f 0)))",
            "(({x 8} 8 9) (0 7 9))",
        ),
        (
            "(do (let x 13 f ((fn (x) (fn () (eval '((proc () x))))) 99)) (f))",
            "13",
        ),
        ("(do (let f ((fn (x) (fn ((a (if true (let x 8) ())) (b x) (x 9)) (list b x))) 7)
                  restored (eval (read (print f)))) (list (restored) (restored 0)))","((8 9) (7 9))"),
        ("(do (let x 'global f ((fn (x) (fn () (list (eval 'x) (fn (flag) (if flag (let x 8) ()) x)))) 7))
                (list (get (f) 0) ((get (f) 1) false)))","(global 7)"),
    ] {
        let scope = Scope {
            globals: initial(),
            ..Scope::default()
        };
        let (_, value) = futures::executor::block_on(evaluate(scope, &read(source).unwrap()))
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(value, read(expected).unwrap(), "{source}");
    }
}

// r[verify function.capture]
// r[verify query.read-only]
#[test]
fn a_conditional_let_faults_in_a_read_only_call_only_when_reached() {
    let scope = Scope {
        globals: initial(),
        ..Scope::default()
    };
    let (scope, _) = futures::executor::block_on(evaluate(
        scope,
        &read("(let f ((fn (x) (fn (flag) (if flag (let x 3) ()) x)) 7))").unwrap(),
    ))
    .unwrap();
    let skipped =
        futures::executor::block_on(evaluate_read_only(&scope, &read("(f false)").unwrap()))
            .unwrap();
    assert_eq!(skipped, Value::num(7.));
    let reached =
        futures::executor::block_on(evaluate_read_only(&scope, &read("(f true)").unwrap()))
            .unwrap_err();
    assert!(reached.to_string().contains("binding in read-only"));
}
