use clave_lang::{Scope, Value, evaluate, initial, read};
use futures::executor::block_on;

// r[verify eval.list-traversal]
// r[verify eval.macro-scope]
#[test]
fn stock_find_is_a_lisp_macro_with_a_lazy_caller_scoped_fallback() {
    let scope = Scope {
        globals: initial(),
        ..Default::default()
    };
    assert!(matches!(
        scope.lookup("find"),
        Some(Value::List(xs)) if xs.front() == Some(&Value::sym("macro-proc"))
    ));
    for (source, expected) in [
        ("(find (fn (x) true) '(false unreachable) missing)", "false"),
        ("(find (fn (x) true) '((missing) 1) missing)", "(missing)"),
        (
            "(find (fn (x) (if (= x 2) later-fault true)) '(1 2) missing)",
            "1",
        ),
        (
            "(do (find (fn (x) false) '(1 2) (let answer 7)) answer)",
            "7",
        ),
        (
            "((fn (items predicate fallback) (find predicate items fallback)) '() (fn (x) true) 42)",
            "42",
        ),
        (
            "(do (let alias find find 5) (alias (fn (x) x) '(false yes) missing))",
            "yes",
        ),
        ("(find 0 () 17)", "17"),
        (
            "((fn (get list width) (find (fn (x) (= x get)) list width)) 'a '(b a c) 17)",
            "a",
        ),
        (
            "(do (let x false) (find (do (let x true) (fn (v) v)) (if x '(first) ()) missing))",
            "first",
        ),
    ] {
        let (_, value) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(value, read(expected).unwrap(), "{source}");
    }
}
