use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};

// r[verify eval.list-traversal]
// r[verify primitive.text]
// r[verify primitive.string-lines]
// r[verify primitive.binding-names]
#[tokio::test(flavor = "current_thread")]
async fn plain_queries_can_select_and_format_long_collections() {
    tokio::task::LocalSet::new().run_until(async {
        let dir = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, kernel.addr()).await.unwrap();
        let values = (0..512).map(|n| n.to_string()).collect::<Vec<_>>().join(" ");
        let form = format!("(let xs '({values}) sample/name true)");
        wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap();
        for (form, expected) in [
            ("(last (map (fn (x) (+ x 1)) xs))", "512"),
            ("(filter (fn (x) (< 508 x)) xs)", "(509 510 511)"),
            ("(find (fn (x) (if (= x 3) (get {} 'error) (= x 2))) xs false)", "2"),
            ("(find (fn (x) false) xs 'absent)", "absent"),
            ("(filter (fn (x) (string-prefix? \"sample/\" (symbol->string x))) (clave/binding-names))", "(sample/name)"),
            ("(string-append (symbol->string (type-of '{})) \" / \" (symbol->string 'λ))", "\"map / λ\""),
            ("(concat '(one) '() '(two three))", "(one two three)"),
            ("(get '(one two) 8 'missing)", "missing"),
            (r#"(string-lines "a\r\n\n猫\n")"#, r#"("a" "" "猫")"#),
            (r#"(string-lines "")"#, "()"),
            ("(string-append)", "\"\""),
        ] {
            assert_eq!(wire::once(&conn, Op::Query, form.as_bytes()).await.unwrap(), expected.as_bytes(), "{form}");
        }
        assert!(wire::once(&conn, Op::Query, b"(map (fn (x) (let change x)) xs)").await.is_err());
        kernel.shutdown().await.unwrap();
    }).await;
}
