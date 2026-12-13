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
