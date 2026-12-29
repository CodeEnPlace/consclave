use clave_lang::{Error, Scope, evaluate, read};
use futures::executor::block_on;

// r[verify peek.dependencies]
#[test]
fn peek_returns_the_reached_impure_call_with_original_operands() {
    let (scope, _) = block_on(evaluate(
        Scope::default(),
        &read("(let f (fn (x) (if true x (let y x))))").unwrap(),
    ))
    .unwrap();
    for (source, expected) in [
        ("(peek (if false (f missing) 7))", "7"),
        ("(peek (begin (f missing) unreachable))", "(f missing)"),
        ("(peek (apply f missing))", "(apply f missing)"),
        ("(peek (let y missing))", "(let y missing)"),
        ("(peek (lock missing key))", "(lock missing key)"),
        ("(peek (begin (peek (f missing)) 8))", "8"),
        ("(begin (peek (let y missing)) 9)", "9"),
    ] {
        let (_, v) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(v, read(expected).unwrap(), "{source}");
    }
    assert!(matches!(
        block_on(evaluate(scope, &read("(peek missing)").unwrap())),
        Err(Error::UnboundSymbol(_))
    ));
}

// r[verify inspect.effects]
#[test]
fn unary_peek_is_pure_even_when_its_operand_is_impure() {
    let (scope, _) = block_on(evaluate(
        Scope::default(),
        &read("(let wrapper (fn () (peek (let x missing))))").unwrap(),
    ))
    .unwrap();
    for (source, expected) in [
        ("(clave/is-pure (peek (let x missing)))", "true"),
        ("(clave/is-unwindable (peek (unknown)))", "true"),
        ("(clave/is-pure wrapper)", "true"),
        ("(peek (wrapper))", "(let x missing)"),
        ("(clave/is-pure (peek))", "false"),
        ("(clave/is-unwindable (peek 1 2))", "false"),
        (
            "(begin (let peek (fn () 1)) (clave/is-pure (peek)))",
            "false",
        ),
    ] {
        let (_, v) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(v, read(expected).unwrap(), "{source}");
    }
}
