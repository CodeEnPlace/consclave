use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};

// r[verify eval.list-traversal]
// r[verify primitive.text]
// r[verify peek.dependencies]
// r[verify eval.filter-preview]
#[tokio::test(flavor = "current_thread")]
async fn plain_queries_can_select_and_format_long_collections() {
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            let values = (0..512)
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            let form = format!("(let xs '({values}))");
            wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap();
            for (form, expected) in [
                ("(get (map (fn (x) (+ x 1)) xs) -1)", "512"),
                (
                    "(peek (filter (fn (x) x) '(false a false b)))",
                    "(filter (fn (x) x) (quote (false a false b)))",
                ),
                ("(filter-peek (fn (x) x) '(false a false b))", "(a b)"),
                (
                    "(peek (filter-peek (fn (x) x) '(false a false b)))",
                    "(a b)",
                ),
                (
                    "(filter-peek (fn (x) (lock mark)) missing)",
                    "(filter-peek (fn (x) (lock mark)) missing)",
                ),
                (
                    "(peek (filter-peek (fn (x) (lock mark)) missing))",
                    "(filter-peek (fn (x) (lock mark)) missing)",
                ),
                ("(filter-peek lock missing)", "(filter-peek lock missing)"),
                (
                    "(filter-peek (fn (x) x) (let effects 1))",
                    "(let effects 1)",
                ),
                (
                    "(clave/is-pure (filter-peek (fn (x) (lock mark)) missing))",
                    "true",
                ),
                ("(clave/is-pure (filter-peek))", "false"),
                (
                    "(peek (filter (fn (x) (let effect x)) missing))",
                    "(filter (fn (x) (let effect x)) missing)",
                ),
                ("(filter (fn (x) (< 508 x)) xs)", "(509 510 511)"),
                ("(filter-peek (fn (x) (< 508 x)) xs)", "(509 510 511)"),
                (
                    "(find (fn (x) (if (= x 3) (get () 'error) (= x 2))) xs false)",
                    "2",
                ),
                ("(find (fn (x) false) xs 'absent)", "absent"),
                (r#"(string->list "A猫😀")"#, "(65 29483 128512)"),
                (r#"(list->string '(65 29483 128512))"#, r#""A猫😀""#),
                (
                    r#"(string->list (list->string '(0 769 1114111)))"#,
                    "(0 769 1114111)",
                ),
                (r#"(list->string (string->list ""))"#, r#""""#),
                ("(type-of '{})", "map"),
                ("(concat '(one) '() '(two three))", "(one two three)"),
                ("(get '(one two) 8 'missing)", "missing"),
            ] {
                assert_eq!(
                    wire::once(&conn, Op::Query, form.as_bytes()).await.unwrap(),
                    expected.as_bytes(),
                    "{form}"
                );
            }
            assert!(
                wire::once(&conn, Op::Query, b"(map (fn (x) (let change x)) xs)")
                    .await
                    .is_err()
            );
            wire::once(&conn, Op::Eval, b"(let mark 0)").await.unwrap();
            assert_eq!(
                wire::once(
                    &conn,
                    Op::Eval,
                    b"(filter-peek (fn (x) (lock mark)) missing)"
                )
                .await
                .unwrap(),
                b"(filter-peek (fn (x) (lock mark)) missing)"
            );
            let locking_predicate = b"(filter (fn (item) (lock mark)) '(1 2))";
            assert!(
                wire::once(&conn, Op::Query, locking_predicate)
                    .await
                    .is_err()
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(clave/locked-by mark)")
                    .await
                    .unwrap(),
                b"false"
            );
            assert_eq!(
                wire::once(&conn, Op::Eval, locking_predicate)
                    .await
                    .unwrap(),
                b"(1 2)"
            );
            assert_eq!(
                wire::once(&conn, Op::Query, b"(clave/locked-by mark)")
                    .await
                    .unwrap(),
                format!("\"{}\"", client.id()).as_bytes()
            );
            for form in [
                "(list->string '(-1))",
                "(list->string '(0.5))",
                "(list->string '(55296))",
                "(list->string '(1114112))",
                "(list->string '(a))",
                "(list->string 0)",
                "(string->list 5)",
            ] {
                assert!(
                    wire::once(&conn, Op::Query, form.as_bytes()).await.is_err(),
                    "{form}"
                );
            }
            for name in [
                "string-append",
                "assoc",
                "first",
                "last",
                "string-lines",
                "string-prefix?",
                "symbol->string",
                "clave/binding-names",
            ] {
                assert!(
                    wire::once(&conn, Op::Query, name.as_bytes())
                        .await
                        .unwrap_err()
                        .contains("unbound symbol"),
                    "{name}"
                );
            }
            kernel.shutdown().await.unwrap();
        })
        .await;
}
