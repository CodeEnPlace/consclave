use clave_core::{Scope, Session, Value, print};
use futures::executor::block_on;
use std::{cell::Cell, rc::Rc};

// r[verify error.abort] r[verify host.binding] r[verify host.dereference]
#[test]
fn host_restores_root_on_abort_but_never_caches_external_reads() {
    let reads = Rc::new(Cell::new(0));
    let resolver = {
        let reads = Rc::clone(&reads);
        Rc::new(move |_: Scope| {
            let next = reads.get() + 1;
            reads.set(next);
            Box::pin(async move { Ok(Value::num(f64::from(next))) })
                as futures::future::LocalBoxFuture<'static, Result<Value, String>>
        })
    };
    block_on(async {
        let scope = Scope::initial()
            .with_binding("sample", Value::External("sample".into(), resolver))
            .unwrap();
        let mut session = Session::new(scope);
        session.submit("(let x 1)").await.unwrap();
        let old = session.root().clone();
        let fault = session
            .submit("(list (let x 2) sample (nand true 99))")
            .await
            .unwrap_err();
        assert!(print(&fault).starts_with("(error "));
        assert!(session.root().same_root(&old));
        assert_eq!(print(&session.submit("x").await.unwrap()), "1");
        assert_eq!(
            print(&session.submit("(list sample sample)").await.unwrap()),
            "(2 3)"
        );
        assert_eq!(reads.get(), 3);
    });
}

// r[verify error.chain] r[verify prelude.chain-syntax] r[verify cli.output]
#[test]
fn chaining_reads_an_external_once_and_an_error_pair_is_a_successful_value() {
    let reads = Rc::new(Cell::new(0));
    let counter = reads.clone();
    let input = Value::External(
        "input".into(),
        Rc::new(move |_| {
            counter.set(counter.get() + 1);
            Box::pin(async { Ok(Value::list([Value::sym("ok"), Value::num(21.0)])) })
        }),
    );
    block_on(async {
        let mut session = Session::new(Scope::initial().with_binding("input", input).unwrap());
        session.submit(clave_core::PRELUDE).await.unwrap();
        let result = session
            .submit("(? input (fn (n) (ok (* n 2))))")
            .await
            .unwrap();
        assert_eq!(print(&result), "(ok 42)");
        assert_eq!(reads.get(), 1);
        let result = session
            .submit("(first (rest (list (let persisted 7) (error \"domain\"))))")
            .await
            .unwrap();
        assert_eq!(print(&result), r#"(error "domain")"#);
        assert_eq!(print(&session.submit("persisted").await.unwrap()), "7");
    });
}

// r[verify form.bindings] r[verify error.control] r[verify error.abort]
#[test]
fn programs_bind_functions_with_let_and_have_no_exception_forms() {
    block_on(async {
        let mut session = Session::default();
        session.submit("(let id (fn (x) x))").await.unwrap();
        assert_eq!(print(&session.submit("(id 4)").await.unwrap()), "4");
        for name in ["def", "defun", "try", "throw"] {
            let fault = session.submit(&format!("({name})")).await.unwrap_err();
            assert!(print(&fault).contains(&format!("unbound symbol {name}")));
        }
    });
}
