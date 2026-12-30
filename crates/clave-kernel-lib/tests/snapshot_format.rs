use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

use clave_lang::{Scope, Value, arbitrary::plain_value, evaluate, initial, print, read};
use proptest::prelude::*;

// r[verify archive.dump]
// r[verify writer.source]
// r[verify snapshot.values]
// r[verify writer.closures]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn reachable_state_round_trips_through_executable_text(
        steps in prop::collection::vec((0usize..4, 0u8..7, plain_value()), 1..14),
    ) {
        let service = iroh::SecretKey::generate().public();
        let mut source = String::from("(do (let rate 2 scale (fn (x) (* x rate)) alias +)");
        for (slot, operation, data) in steps {
            let literal = print(&data);
            let rhs = match operation {
                0 => format!("'{literal}"),
                1 => format!("(set {{}} '{literal} rate)"),
                2 => format!("((fn (captured) (fn (ignored) captured)) '{literal})"),
                3 => format!("((fn (a b) (list a b)) '{literal})"),
                4 => format!(r#"(clave/external-query "{service}")"#),
                5 => format!(r#"(clave/external-mutation "{service}")"#),
                _ => "alias".to_string(),
            };
            use std::fmt::Write;
            write!(source, " (let x{slot} {rhs})").unwrap();
        }
        source.push_str(" (let + 9) true)");
        let initial_scope = Scope { globals: initial(), ..Scope::default() };
        let (expected, _) = futures::executor::block_on(evaluate(initial_scope.clone(), &read(&source).unwrap())).unwrap();
        let archive = clave_kernel_lib::snapshot::save(&expected.globals).unwrap();
        let program = read(&archive).unwrap();
        prop_assert!(matches!(&program, Value::List(xs) if xs.front() == Some(&Value::sym("do"))));
        let (actual, _) = futures::executor::block_on(evaluate(initial_scope, &program)).unwrap();
        prop_assert!(actual.globals == expected.globals);
        prop_assert!(clave_kernel_lib::snapshot::load(&archive).unwrap() == expected.globals);
        let (_, scaled) = futures::executor::block_on(evaluate(actual, &read("(do (let rate 7) (scale 6))").unwrap())).unwrap();
        prop_assert_eq!(scaled, Value::num(42.0));
    }
}

// r[verify archive.dump]
// r[verify locks.for]
proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn nested_lock_owners_round_trip(steps in prop::collection::vec((0usize..5, any::<bool>()), 1..12)) {
        use std::fmt::Write;
        let alice = iroh::SecretKey::generate().public();
        let bob = iroh::SecretKey::generate().public();
        let mut source = format!(r#"(do (let clave/admin-keys '("{alice}") vault {{slots {{a 0 b 1 c 2 d 3 e 4}}}})"#);
        for (index, use_alice) in steps {
            let key = ["a", "b", "c", "d", "e"][index];
            let owner = if use_alice { alice } else { bob };
            write!(source, r#" (lock-for "{owner}" vault slots {key})"#).unwrap();
        }
        write!(source, r#" (lock-for "{alice}" vault slots a) (lock-for "{bob}" vault slots e) (let copied (list vault) keyed (set {{}} vault copied)) (let clave/admin-keys ()) true)"#).unwrap();
        let mut ordinary = Scope { globals: initial(), ..Scope::default() };
        ordinary.authority.caller = Some(alice);
        let (scope, _) = futures::executor::block_on(evaluate(ordinary, &read(&source).unwrap())).unwrap();
        let archive = clave_kernel_lib::snapshot::save(&scope.globals).unwrap();
        let restored = clave_kernel_lib::snapshot::load(&archive).unwrap();
        prop_assert!(restored == scope.globals);
    }
}

// r[verify archive.dump]
// r[verify writer.source]
#[test]
fn multiline_strings_keep_literal_newlines_and_contents() {
    let text = "one\n  two\n\n\\n\n";
    let mut root = initial();
    root.entries
        .insert(Value::sym("poem"), Value::String(text.into()));
    let archive = clave_kernel_lib::snapshot::save(&root).unwrap();
    assert!(archive.starts_with("(do\n"));
    assert!(archive.contains("one\n  two\n\n"));
    assert!(clave_kernel_lib::snapshot::load(&archive).unwrap() == root);
}

// r[verify eval.namespace]
// r[verify writer.host-symbol]
#[tokio::test(flavor = "current_thread")]
async fn reserved_alias_restores_as_the_same_callable_after_restart() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&conn, Op::Eval, b"(do (let if (fn () 0) choose if select filter index get) true)")
                    .await
                    .unwrap(),
                b"true"
            );
            let key = client.id();
            let handles = format!(r#"(do (let q (clave/external-query "{key}") m (clave/external-mutation "{key}")) true)"#);
            wire::once(&conn, Op::Eval, handles.as_bytes()).await.unwrap();
            kernel.shutdown().await.unwrap();

            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(choose false missing 7)")
                    .await
                    .unwrap(),
                b"7"
            );
            assert_eq!(wire::once(&conn, Op::Query, b"(list (= select filter) (= index get) (select (fn (x) x) '(false keep)) (index '(9) -1))").await.unwrap(), b"(true true (keep) 9)");
            let source = format!(r#"((clave/external-query "{key}") (clave/external-mutation "{key}"))"#);
            assert_eq!(wire::once(&conn, Op::Query, b"(list (uneval q) (uneval m))").await.unwrap(), source.as_bytes());
            for source in ["(choose)", "(apply choose '())", "(if)"] {
                assert_eq!(
                    wire::once(&conn, Op::Query, source.as_bytes())
                        .await
                        .unwrap_err(),
                    "if expects 3 operands, got 0"
                );
            }
            assert_eq!(
                wire::once(&conn, Op::Query, b"(apply choose '(true 9 missing))")
                    .await
                    .unwrap(),
                b"9"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}
