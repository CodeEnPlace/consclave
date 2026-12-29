use clave_lang::{Error, Scope, Value, evaluate, evaluate_read_only, read};
use futures::executor::block_on;

// r[verify query.read-only]
#[test]
fn read_only_cancels_reached_writes_before_any_initializer_or_operand() {
    let (scope, _) = block_on(evaluate(
        Scope::default(),
        &read("(let n 9 f (fn () (let n missing)))").unwrap(),
    ))
    .unwrap();
    for source in [
        "(let n missing)",
        "((fn () (let n missing)))",
        "(f)",
        "(eval '(let n missing))",
    ] {
        let error = block_on(evaluate_read_only(&scope, &read(source).unwrap())).unwrap_err();
        assert!(matches!(error, Error::ReadOnly(_)), "{source}: {error}");
    }
    let result = block_on(evaluate_read_only(
        &scope,
        &read("(if true n (let n missing))").unwrap(),
    ))
    .unwrap();
    assert_eq!(result, Value::num(9.));
}

// r[verify query.read-only]
#[test]
fn blocked_call_skips_all_arguments_including_apply_tail() {
    let mut scope = Scope::default();
    let key = "3cdc9878de08c355da26249bc1461dd4160d248acc39b309b24087983af49783"
        .parse()
        .unwrap();
    scope
        .bind_global("write", Value::ExternalMutation(key, Default::default()))
        .unwrap();
    for source in ["(write missing)", "(apply write missing)"] {
        let error = block_on(evaluate_read_only(&scope, &read(source).unwrap())).unwrap_err();
        assert!(matches!(error, Error::ReadOnly(_)), "{source}: {error}");
    }
}
