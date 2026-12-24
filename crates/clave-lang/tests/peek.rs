use clave_lang::{Error, Scope, evaluate, read};
use futures::executor::block_on;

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
