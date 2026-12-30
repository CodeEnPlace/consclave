use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::fs;
use tokio::task::LocalSet;

// r[verify writer.source]
// r[verify kernel.list-upgrade]
// r[verify primitive.clock]
#[tokio::test(flavor = "current_thread")]
async fn restored_list_root_acquires_missing_operations_and_preserves_overrides() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            fs::write(
                dir.path().join("state.clave"),
                "(restore-value ((map 'list list 'concat 17)) (ref 0))",
            )
            .unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(append (list concat) 23)")
                    .await
                    .unwrap(),
                b"(17 23)"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(type-of concat)")
                    .await
                    .unwrap(),
                b"number"
            );
            let before = clave_kernel_lib::now();
            let result = wire::once(&conn, Op::Eval, b"(now-ms)").await.unwrap();
            let timestamp: u128 = std::str::from_utf8(&result).unwrap().parse().unwrap();
            assert!((before..=clave_kernel_lib::now()).contains(&timestamp));
            assert!(wire::once(&conn, Op::Query, b"(now-ms)").await.is_err());
            assert!(wire::once(&conn, Op::Eval, b"(fresh-id)").await.is_ok());
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify snapshot.values]
// r[verify writer.host-symbol]
#[tokio::test(flavor = "current_thread")]
async fn legacy_native_references_save_in_the_current_portable_format() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("state.clave");
            fs::write(
                &path,
                "(restore-value ((map 'make external-query 'job external-mutation 'bytes #blob:000000000000001a)) (ref 0))",
            )
            .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            for name in ["make", "job"] {
                let form = format!(r#"((fn () (let handle ({name} "{}")) (clave/is-external handle)))"#, client.id());
                assert_eq!(wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap(), b"true");
            }
            kernel.shutdown().await.unwrap();
            let expected = "(restore-value ((map 'bytes #blob:000000000000001a 'job clave/external-mutation 'make clave/external-query)) (ref 0))";
            assert_eq!(
                clave_lang::read(&fs::read_to_string(path).unwrap()).unwrap(),
                clave_lang::read(expected).unwrap()
            );
        })
        .await;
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
