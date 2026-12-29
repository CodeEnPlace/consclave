use clave_lang::{
    Error, Host, NativeEffect, Primitive, Scope, Value, evaluate, evaluate_read_only, initial, read,
};
use futures::{FutureExt, executor::block_on};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

// r[verify host.native]
struct Approved;

// r[verify host.native]
impl Host for Approved {
    // r[verify query.read-only]
    fn pure_native(&self, _: &str) -> bool {
        true
    }
    // r[verify external.invocation]
    fn call(&self, _: &Value, _: Vec<Value>) -> Result<Value, Error> {
        Err(Error::NoHost)
    }
}

// r[verify kernel.initial]
fn stock_scope() -> Scope {
    Scope {
        globals: initial(),
        host: Some(Arc::new(Approved)),
        ..Scope::default()
    }
}

// r[verify function.operands]
// r[verify query.read-only]
#[test]
fn malformed_calls_skip_operand_effects_and_report_the_selected_primitives_name() {
    // r[verify function.operands]
    static EFFECTS: AtomicUsize = AtomicUsize::new(0);
    // r[verify host.native]
    static MARK: Primitive = Primitive::function("mark", NativeEffect::Impure, |_, _| {
        async {
            EFFECTS.fetch_add(1, Ordering::Relaxed);
            Ok(Value::num(5.))
        }
        .boxed()
    });
    let mut scope = stock_scope();
    scope.install(&MARK).unwrap();
    let (scope, _) = block_on(evaluate(scope, &read("(let same =)").unwrap())).unwrap();
    for source in ["(same (mark))", "(= (mark))", "(peek (same (mark)))"] {
        let form = read(source).unwrap();
        for result in [
            block_on(evaluate(scope.clone(), &form)).map(|(_, v)| v),
            block_on(evaluate_read_only(&scope, &form)),
        ] {
            assert!(
                matches!(
                    result,
                    Err(Error::PrimitiveOperands {
                        name: "=",
                        count: 1,
                        ..
                    })
                ),
                "{source}: {result:?}"
            );
        }
    }
    for source in ["(let a (mark) a 2)", "(let a (mark) 42 2)"] {
        let result = block_on(evaluate(scope.clone(), &read(source).unwrap())).map(|(_, v)| v);
        assert!(
            matches!(
                result,
                Err(Error::DuplicateBinding(_) | Error::TypeMismatch(_))
            ),
            "{source}: {result:?}"
        );
        let inspect = read(&format!("(clave/is-unwindable {source})")).unwrap();
        let (_, answer) = block_on(evaluate(scope.clone(), &inspect)).unwrap();
        assert_eq!(answer, Value::sym("false"), "{inspect:?}");
    }
    assert_eq!(EFFECTS.load(Ordering::Relaxed), 0);
    let (_, value) = block_on(evaluate(scope, &read("(same (mark) (mark))").unwrap())).unwrap();
    assert_eq!(value, Value::sym("true"));
    assert_eq!(EFFECTS.load(Ordering::Relaxed), 2);
}

// r[verify eval.apply]
// r[verify inspect.effects]
// r[verify eval.list-traversal]
#[test]
fn indirect_calls_check_the_materialized_width_and_analysis_recognizes_known_spreads() {
    let (scope, _) = block_on(evaluate(
        stock_scope(),
        &read("(let select get invoke apply)").unwrap(),
    ))
    .unwrap();
    for (source, name, count) in [
        ("(apply get '())", "get", 0),
        ("(invoke select '(()))", "get", 1),
        ("(apply select 0 '(0 0 0))", "get", 4),
        ("(map select '(1))", "get", 1),
    ] {
        let result = block_on(evaluate(scope.clone(), &read(source).unwrap())).map(|(_, v)| v);
        assert!(
            matches!(result, Err(Error::PrimitiveOperands {name: n, count: c, ..}) if n == name && c == count),
            "{source}: {result:?}"
        );
        for predicate in ["clave/is-pure", "clave/is-unwindable"] {
            let form = read(&format!("({predicate} {source})")).unwrap();
            let (_, answer) = block_on(evaluate(scope.clone(), &form)).unwrap();
            assert_eq!(answer, Value::sym("false"), "{form:?}");
        }
    }
    for (source, want) in [
        ("(map select '())", "()"),
        ("(apply select '(1 2) '(0))", "1"),
        ("(apply select '((7) 9 42))", "42"),
    ] {
        let (_, answer) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(answer, read(want).unwrap(), "{source}");
    }
}

// r[verify eval.parameter-validation]
// r[verify inspect.effects]
#[test]
fn validation_checks_lambda_syntax_through_aliases_before_running_any_body() {
    let (scope, _) = block_on(evaluate(
        stock_scope(),
        &read("(let function fn expander macro)").unwrap(),
    ))
    .unwrap();
    for name in ["fn", "macro", "function", "expander"] {
        for args in [
            "",
            "()",
            "42 missing",
            "(x x) missing",
            "(& xs more) missing",
        ] {
            let form = read(&format!("({name} {args})")).unwrap();
            let result = block_on(evaluate(scope.clone(), &form)).map(|(_, v)| v);
            assert!(
                result.is_err() && !matches!(result, Err(Error::UnboundSymbol(_))),
                "{form:?}: {result:?}"
            );
            for predicate in ["clave/is-pure", "clave/is-unwindable"] {
                let inspect = Value::list([Value::sym(predicate), form.clone()]);
                let (_, answer) = block_on(evaluate(scope.clone(), &inspect)).unwrap();
                assert_eq!(answer, Value::sym("false"), "{inspect:?}");
            }
        }
        let form = read(&format!("({name} (x (y 3) & tail) missing)")).unwrap();
        let (_, value) = block_on(evaluate(scope.clone(), &form)).unwrap();
        assert!(matches!(value, Value::Function { .. }));
    }
}

// r[verify host.native]
// r[verify eval.namespace]
fn valid_stock_count(name: &str, count: usize) -> bool {
    match name {
        "list" | "concat" | "+" | "*" | "begin" | "do" => true,
        "-" | "lock" | "unlock" | "clave/locked-by" => count >= 1,
        "apply" | "fn" | "macro" => count >= 2,
        "let" => count.is_multiple_of(2),
        "fresh-id" | "now-ms" => count == 0,
        "eval"
        | "quasiquote"
        | "quote"
        | "peek"
        | "clave/is-pure"
        | "clave/is-unwindable"
        | "clave/is-plain"
        | "clave/is-external"
        | "clave/is-volatile"
        | "first"
        | "rest"
        | "keys"
        | "string->list"
        | "list->string"
        | "type-of"
        | "read"
        | "print"
        | "uneval" => count == 1,
        "map"
        | "filter"
        | "="
        | "<"
        | "cons"
        | "append"
        | "clave/external-query"
        | "clave/external-mutation" => count == 2,
        "if" | "find" | "assoc" => count == 3,
        "last" => (1..=2).contains(&count),
        "get" => (2..=3).contains(&count),
        _ => panic!("record the operand contract for {name}"),
    }
}

proptest::proptest! {
    #![proptest_config(proptest::test_runner::Config { cases: 64, ..Default::default() })]

    // r[verify eval.namespace]
    // r[verify host.native]
    // r[verify eval.apply]
    #[test]
    fn every_stock_contract_rejects_invalid_widths_through_all_call_paths(
        extra in 6usize..32, symbol in "[a-z]{1,4}",
    ) {
        for primitive in clave_lang::stock_primitives() {
            let name = primitive.name;
            let mut scope = stock_scope();
            scope.bind_global("candidate", Value::Native(primitive)).unwrap();
            for count in (0..=5).chain([extra]) {
                let valid = valid_stock_count(name, count);
                proptest::prop_assert_eq!(primitive.arity.accepts(count), valid, "{} / {}", name, count);
                if valid { continue; }
                let args = vec![Value::sym(format!("unbound-{symbol}")); count];
                for head in [name, "candidate"] {
                    let direct = Value::list(std::iter::once(Value::sym(head)).chain(args.iter().cloned()));
                    let tail = Value::list([Value::sym("quote"), Value::list(args.clone())]);
                    let apply = Value::list([Value::sym("apply"), Value::sym(head), tail]);
                    for form in [direct, apply] {
                        let outcome = block_on(evaluate(scope.clone(), &form)).map(|(_, v)| v);
                        proptest::prop_assert!(matches!(outcome, Err(Error::PrimitiveOperands {name:n, count:c, ..}) if n == name && c == count), "{:?}: {:?}", form, outcome);
                    }
                }
            }
        }
    }
}

// r[verify host.native]
fn expects_symbol(operands: &mut dyn Iterator<Item = &Value>) -> Result<(), Error> {
    if matches!(operands.next(), Some(Value::Symbol(_))) {
        Ok(())
    } else {
        Err(Error::InvalidArguments("operand must be a symbol"))
    }
}

// r[verify host.native]
// r[verify inspect.effects]
#[test]
fn extensions_can_declare_operand_contracts_or_keep_their_existing_unrestricted_constructors() {
    use clave_lang::{Arity, NativeEffect::Pure};
    // r[verify host.native]
    fn count<'a>(
        _: clave_lang::Call<'a>,
        args: Vec<Value>,
    ) -> futures::future::BoxFuture<'a, clave_lang::Step<Value>> {
        async move { Ok(Value::num(args.len() as f64)) }.boxed()
    }
    // r[verify host.native]
    static EXTENSIONS: &[Primitive] = &[
        Primitive::function("eager", Pure, count),
        Primitive::form("raw", Pure, count),
        Primitive::expander("expand", Pure, count),
        Primitive::function("two", Pure, count).with_arity(Arity::Exact(2)),
        Primitive::form("tagged", Pure, count)
            .with_arity(Arity::Range { min: 1, max: 2 })
            .with_syntax(expects_symbol),
        Primitive::expander("expand-tagged", Pure, count)
            .with_arity(Arity::AtLeast(1))
            .with_syntax(expects_symbol),
    ];
    let mut scope = stock_scope();
    for primitive in EXTENSIONS {
        scope.install(primitive).unwrap();
    }
    for name in ["eager", "raw", "expand"] {
        for (args, n) in [("", 0.), ("1", 1.), ("1 2 3 4 5", 5.)] {
            let form = read(&format!("({name} {args})")).unwrap();
            let (_, value) = block_on(evaluate(scope.clone(), &form)).unwrap();
            assert_eq!(value, Value::num(n), "{form:?}");
        }
    }
    for (source, want) in [
        ("(two 8 9)", "2"),
        ("(tagged absent)", "1"),
        ("(tagged absent also-absent)", "2"),
        ("(expand-tagged absent 0 0)", "3"),
        ("(clave/is-pure (tagged 42))", "false"),
        ("(clave/is-unwindable (two 1))", "false"),
    ] {
        let (_, v) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(v, read(want).unwrap(), "{source}");
    }
    for name in ["tagged", "expand-tagged"] {
        let (scope, _) = block_on(evaluate(
            scope.clone(),
            &read(&format!("(let alias {name})")).unwrap(),
        ))
        .unwrap();
        for source in [
            format!("({name} 42)"),
            "(alias 42)".into(),
            "(apply alias '(42))".into(),
        ] {
            let result = block_on(evaluate(scope.clone(), &read(&source).unwrap())).map(|(_, v)| v);
            assert!(
                matches!(
                    result,
                    Err(Error::InvalidArguments("operand must be a symbol"))
                ),
                "{source}: {result:?}"
            );
        }
        let result = block_on(evaluate(scope.clone(), &read("(alias)").unwrap())).map(|(_, v)| v);
        assert!(matches!(result, Err(Error::PrimitiveOperands {name:n, count:0, ..}) if n == name));
    }
}
