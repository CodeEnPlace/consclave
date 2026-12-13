use clave_core::{Session, print};
use futures::executor::block_on;
use std::fmt::Write;

const DEPTH_FAULT: &str = r#"(error "evaluation nesting limit exceeded")"#;

// r[verify limits.evaluation-depth]
#[test]
fn a_non_tail_fault_preserves_the_committed_root() {
    block_on(async {
        let mut session = Session::default();
        session
            .submit("(let loop (fn (n) (cond ((<= n 0) 0) (true (- 1 (loop (- n 1)))))))")
            .await
            .unwrap();
        assert_eq!(print(&session.submit("(loop 16)").await.unwrap()), "0");
        let committed = session.root().clone();

        let fault = session.submit("(loop 10000)").await.unwrap_err();
        assert_eq!(print(&fault), DEPTH_FAULT);
        assert!(session.root().same_root(&committed));
        assert_eq!(print(&session.submit("(- 4 3)").await.unwrap()), "1");
    });
}

// r[verify limits.evaluation-depth]
#[test]
fn nested_user_calls_and_macro_transformers_fault() {
    block_on(async {
        for definition in [
            "(let loop (fn () (loop) 1))",
            "(let loop (fn () (let next (loop)) next))",
            "(let id (fn (x) x) loop (fn () (id (loop))))",
            "(let loop (macro () (loop)))",
        ] {
            let mut session = Session::default();
            session.submit(definition).await.unwrap();
            let fault = session.submit("(loop)").await.unwrap_err();
            assert_eq!(print(&fault), DEPTH_FAULT, "{definition}");
        }
    });
}

// r[verify limits.evaluation-depth]
#[test]
fn deep_binding_dependencies_fault() {
    let mut source = "(let".to_owned();
    for index in 0..200 {
        write!(&mut source, " b{index} b{}", index + 1).unwrap();
    }
    source.push_str(" b200 7)");
    let fault = block_on(Session::default().submit(&source)).unwrap_err();
    assert_eq!(print(&fault), DEPTH_FAULT);
}

// r[verify limits.evaluation-depth]
#[test]
fn deep_quasiquoted_templates_fault() {
    let source = format!("`{}x{}", "(".repeat(200), ")".repeat(200));
    let fault = block_on(Session::default().submit(&source)).unwrap_err();
    assert_eq!(print(&fault), DEPTH_FAULT);
}

// r[verify limits.evaluation-depth] r[verify function.tail]
#[test]
fn shallow_tail_calls_reuse_their_depth_budget() {
    block_on(async {
        let mut session = Session::default();
        session
            .submit("(let loop (fn (n) (cond ((<= n 0) n) (true (loop (- n 1))))))")
            .await
            .unwrap();
        let value = session.submit("(loop 10000)").await.unwrap();
        assert_eq!(print(&value), "0");
    });
}
