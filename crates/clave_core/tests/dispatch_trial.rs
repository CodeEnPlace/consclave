use clave_core::{PRELUDE, Session, print};
use futures::executor::block_on;

// r[verify prelude.append] r[verify prelude.list-aliases]
#[test]
fn append_builds_dispatch_queue_after_gc() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.expect("shipped prelude");
        session.submit("(gc)").await.expect("GC");

        let dispatch = session
            .submit(
                "(do (let queue (append '(build test) '() '(package deploy)))
                     (list (car queue) (cdr queue) (append) (append '(solo))))",
            )
            .await
            .expect("dispatch report");
        assert_eq!(print(&dispatch), "(build (test package deploy) () (solo))");

        session
            .submit("(append '(build) 42)")
            .await
            .expect_err("non-list operand");
    });
}
