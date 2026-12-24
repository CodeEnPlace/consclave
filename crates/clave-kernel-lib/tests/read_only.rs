use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

#[tokio::test(flavor = "current_thread")]
async fn read_paths_cancel_local_let_before_its_initializer() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, dir.path(), None).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(
                &conn,
                Op::Eval,
                b"(begin (let f (fn () (let x missing))) true)",
            )
            .await
            .unwrap();
            for (op, request) in [
                (Op::Eval, "(peek (f))"),
                (Op::Watch, "(f)"),
                (Op::CallQuery, "((\"f\") ())"),
            ] {
                let err = wire::once(&conn, op, request.as_bytes()).await.unwrap_err();
                assert!(err.contains("read-only"), "{op:?}: {err}");
            }
            kernel.shutdown().await.unwrap();
        })
        .await;
}
