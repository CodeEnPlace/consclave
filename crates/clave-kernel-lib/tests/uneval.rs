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

use clave_lang::arbitrary::plain_value;

// r[verify eval.uneval]
fn function() -> impl Strategy<Value = Value> {
    (
        any::<bool>(),
        0..5usize,
        prop::option::of(plain_value()),
        any::<bool>(),
        prop::collection::vec(plain_value(), 1..5),
    )
        .prop_map(|(mac, arity, default, rest, body)| {
            let mut params: Vec<_> = (0..arity).map(|i| Value::sym(format!("p{i}"))).collect();
            if let Some(default) = default {
                params.push(Value::list([
                    Value::sym("opt"),
                    clave_lang::source::quoted(default),
                ]));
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
                .chain(body.into_iter().map(clave_lang::source::quoted)),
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
                let Value::List(mut parts) = definition else {
                    unreachable!()
                };
                let mut expected = parts.clone();
                expected[0] = Value::sym(if parts[0] == Value::sym("fn") {
                    "proc"
                } else {
                    "macro-proc"
                });
                let original = match capture {
                    None => Value::List(parts),
                    Some(n) => {
                        parts.push_back(Value::sym("captured"));
                        expected.push_back(Value::num(n.into()));
                        Value::list([
                            Value::list([
                                Value::sym("fn"),
                                Value::list([Value::sym("captured")]),
                                Value::List(parts),
                            ]),
                            Value::num(n.into()),
                        ])
                    }
                };
                let request = format!("(uneval {})", clave_lang::print(&original));
                let reply = local
                    .block_on(
                        &runtime,
                        wire::once(&connection, Op::Query, request.as_bytes()),
                    )
                    .map_err(TestCaseError::fail)?;
                prop_assert_eq!(read(std::str::from_utf8(&reply)?)?, Value::List(expected));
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
                "((eval (get (eval (uneval (set {} 'f (fn (x) x)))) 'f)) 7)",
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
