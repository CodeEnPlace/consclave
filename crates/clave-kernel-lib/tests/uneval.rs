use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use clave_lang::{Value, read};
use iroh::{Endpoint, endpoint::presets};
use proptest::{
    prelude::*,
    test_runner::{Config, TestRunner},
};

// r[verify eval.uneval]
fn form() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<i16>().prop_map(|n| Value::num(n.into())),
        "[abc]{1,8}".prop_map(Value::sym),
        "[λxy ]{0,12}".prop_map(Value::String),
        Just(read("{a (1 2)}").unwrap()),
    ]
    .prop_recursive(4, 32, 4, |inner| {
        prop::collection::vec(inner, 0..5).prop_map(Value::list)
    })
}

// r[verify eval.uneval]
fn function() -> impl Strategy<Value = Value> {
    (
        any::<bool>(),
        0..5usize,
        prop::option::of(form()),
        any::<bool>(),
        prop::collection::vec(form(), 1..5),
    )
        .prop_map(|(mac, arity, default, rest, body)| {
            let mut params: Vec<_> = (0..arity).map(|i| Value::sym(format!("p{i}"))).collect();
            if let Some(default) = default {
                params.push(Value::list([Value::sym("opt"), default]));
            }
            if rest {
                params.extend([Value::sym("&"), Value::sym("tail")]);
            }
            Value::list(
                [
                    Value::sym(if mac { "macro" } else { "fn" }),
                    Value::list(params),
                ]
                .into_iter()
                .chain(body),
            )
        })
}

// r[verify eval.uneval]
#[test]
fn uneval_recovers_function_syntax_over_the_query_protocol() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let local = tokio::task::LocalSet::new();
    let dir = tempfile::tempdir().unwrap();
    let (kernel, _client, connection) = local.block_on(&runtime, async {
        // A pre-upgrade store with the stock list binding and no uneval binding.
        std::fs::write(
            dir.path().join("state.clave"),
            "(restore-value ((map 'list list '+ + 'assoc assoc 'get get)) (ref 0))",
        )
        .unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
            .await
            .unwrap();
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let connection = wire::connect(&client, kernel.addr()).await.unwrap();
        (kernel, client, connection)
    });
    let mut runner = TestRunner::new(Config {
        cases: 256,
        failure_persistence: None,
        ..Config::default()
    });
    runner
        .run(
            &(function(), prop::option::of(any::<i16>())),
            |(definition, capture)| {
                let original = match capture {
                    None => definition,
                    Some(n) => Value::list([
                        Value::list([
                            Value::sym("fn"),
                            Value::list([Value::sym("captured")]),
                            definition,
                        ]),
                        Value::num(n.into()),
                    ]),
                };
                let request = format!("(uneval {})", clave_lang::print(&original));
                let reply = local
                    .block_on(
                        &runtime,
                        wire::once(&connection, Op::Query, request.as_bytes()),
                    )
                    .map_err(TestCaseError::fail)?;
                prop_assert_eq!(read(std::str::from_utf8(&reply)?)?, original);
                Ok(())
            },
        )
        .unwrap();
    local.block_on(&runtime, async {
        for (form, expected) in [
            ("((eval (uneval ((fn (x) (fn (y) (+ x y))) 40))) 2)", "42"),
            ("(eval (uneval '(a (b c))))", "(a (b c))"),
            ("(uneval (+ 1 2))", "3"),
            ("(uneval +)", "+"),
            (
                "((eval (get (eval (uneval (assoc {} 'f (fn (x) x)))) 'f)) 7)",
                "7",
            ),
        ] {
            assert_eq!(
                wire::once(&connection, Op::Query, form.as_bytes())
                    .await
                    .unwrap(),
                expected.as_bytes(),
                "{form}"
            );
        }
        kernel.shutdown().await.unwrap();
    });
}
