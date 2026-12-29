use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use clave_tui_lib::lisp;
use iroh::{Endpoint, endpoint::presets};

// r[verify tui.inline-context]
#[test]
fn context_is_editable_and_expands_only_free_references_in_caller_scope() {
    std::thread::Builder::new()
        .stack_size(Kernel::STACK_BYTES)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            tokio::task::LocalSet::new().block_on(&runtime, async {
                let dir = tempfile::tempdir().unwrap();
                let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                    .await
                    .unwrap();
                let peer = Endpoint::bind(presets::N0).await.unwrap();
                let conn = wire::connect(&peer, kernel.addr()).await.unwrap();
                wire::once(&conn, Op::Eval, include_bytes!("../src/previous.cl"))
                    .await
                    .unwrap();
                lisp::install(&conn).await.unwrap();
                assert_eq!(
                    wire::once(
                        &conn,
                        Op::Query,
                        b"(tui/context-binds '(do (let tui/current-mind 8)))"
                    )
                    .await
                    .unwrap(),
                    b"(let tui/current-mind 8)"
                );
                for (expr, expected) in [
                    (
                        "(list tui/current-mind 'tui/current-mind)",
                        r#"("A" tui/current-mind)"#,
                    ),
                    ("((fn (tui/current-mind) tui/current-mind) 2)", "2"),
                    ("((fn ((x tui/current-mind)) x))", r#""A""#),
                    (
                        "((fn ((tui/current-mind 2) (later tui/current-mind)) later))",
                        "2",
                    ),
                    (
                        "((fn () (list (let tui/current-mind 9) tui/current-mind)))",
                        "({tui/current-mind 9} 9)",
                    ),
                    ("(quasiquote {x (unquote tui/current-mind)})", r#"{x "A"}"#),
                    ("((fn () (let tui/current-mind 8) tui/current-mind))", "8"),
                    ("(do (let kept tui/current-mind) kept)", r#""A""#),
                    (
                        "(quasiquote (tui/current-mind (unquote tui/current-mind)))",
                        r#"(tui/current-mind "A")"#,
                    ),
                ] {
                    let form = format!("(tui/with-context {{mind \"A\"}} {expr})");
                    assert_eq!(
                        wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap(),
                        expected.as_bytes(),
                        "{expr}"
                    );
                }
                assert_eq!(
                    wire::once(&conn, Op::Query, b"kept").await.unwrap(),
                    br#""A""#
                );
                wire::once(
                    &conn,
                    Op::Eval,
                    b"(do (let tui/with-context (macro (context form) 42)) true)",
                )
                .await
                .unwrap();
                lisp::install(&conn).await.unwrap();
                assert_eq!(
                    wire::once(&conn, Op::Query, b"(tui/with-context {} missing)")
                        .await
                        .unwrap(),
                    b"42"
                );
                kernel.shutdown().await.unwrap();
            });
        })
        .unwrap()
        .join()
        .unwrap();
}
