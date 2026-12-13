use clave_core::{Outcome, Scope, Value, eval::run, print};
use futures::{executor::block_on, future::LocalBoxFuture};

fn identity(scope: Scope, _: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move { Ok((scope, Value::list([]))) })
}

// r[verify writer.host-symbol]
#[test]
fn host_installation_names_the_handle_and_a_clave_alias_preserves_that_name() {
    block_on(async {
        let scope = Scope::initial()
            .with_binding("host callback", Value::Native("internal".into(), identity))
            .unwrap();
        let (scope, _) = run(scope, "(let alias |host callback|)").await.unwrap();
        let (_, alias) = run(scope, "alias").await.unwrap();
        assert_eq!(print(&alias), r#"(native "host callback")"#);
    });
}
