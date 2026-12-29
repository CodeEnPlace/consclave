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
                "(restore-value ((map 'list list 'last 17 'head first 'tail last 'write assoc)) (ref 0))",
            )
            .unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(append (list last) 23)")
                    .await
                    .unwrap(),
                b"(17 23)"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(type-of last)")
                    .await
                    .unwrap(),
                b"number"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(list (head '(5 3)) (tail '() 1) (get-deep (write {} 'a '(3)) '(a 0)) (len (set {} 'a 4)))")
                    .await.unwrap(),
                b"(5 1 3 1)"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(filter (fn (x) x) '(false 1 2))")
                    .await.unwrap(), b"(1 2)"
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
                "(restore-value ((map 'make external-query 'job external-mutation 'bytes #blob:000000000000001a 'sequence begin 'literal 'begin)) (ref 0))",
            )
            .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            for name in ["make", "job"] {
                let form = format!(r#"((fn () (let handle ({name} "{}" '("test"))) (clave/is-external handle)))"#, client.id());
                assert_eq!(wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap(), b"true");
            }
            assert_eq!(wire::once(&conn, Op::Query, b"(sequence 1 literal)").await.unwrap(), b"begin");
            kernel.shutdown().await.unwrap();
            let expected = "(restore-value ((map 'bytes #blob:000000000000001a 'job clave/external-mutation 'literal 'begin 'make clave/external-query 'sequence do)) (ref 0))";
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
                wire::once(&conn, Op::Eval, b"(do (let if (fn () 0) choose if) true)")
                    .await
                    .unwrap(),
                b"true"
            );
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
            for source in ["(choose)", "(apply choose '())", "(if)"] {
                assert_eq!(
                    wire::once(&conn, Op::Query, source.as_bytes())
                        .await
                        .unwrap_err(),
                    "if expects 3 operands, got 0"
                );
            }
            let select = format!(
                r#"((clave/external-query "{}" '("if")) true 6 7)"#,
                kernel.addr().id
            );
            assert_eq!(
                wire::once(&conn, Op::Query, select.as_bytes())
                    .await
                    .unwrap(),
                b"6"
            );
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
