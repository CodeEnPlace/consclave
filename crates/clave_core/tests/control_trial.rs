use clave_core::{PRELUDE, Session, print};
use futures::executor::block_on;

// r[verify prelude.library]
// r[verify prelude.if]
#[test]
fn invoice_discount_uses_lazy_if_after_collection() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.expect("shipped prelude");
        session.submit("(gc)").await.expect("collect globals");
        let result = session
            .submit(
                "(do
                   (let discount (fn (cents reduction) (- cents reduction)))
                   (let invoice-total (fn (cents member)
                     (if (>= cents 10000)
                         (if member (discount cents 1500) (discount cents 500))
                         cents)))
                   (list (invoice-total 12000 true)
                         (invoice-total 12000 false)
                         (invoice-total 8000 true)
                         (if true 42 missing)
                         (do (let true false) (if false missing 43))))",
            )
            .await
            .map_err(|error| print(&error))
            .expect("invoice totals and selected branches");
        assert_eq!(print(&result), "(10500 11500 8000 42 43)");
    });
}
