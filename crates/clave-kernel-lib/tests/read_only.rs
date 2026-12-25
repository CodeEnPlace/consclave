use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

// r[verify query.read-only]
#[tokio::test(flavor = "current_thread")]
async fn read_paths_cancel_local_let_before_its_initializer() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, dir.path()).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(
                &conn,
                Op::Eval,
                b"(begin (let f (fn () (let x missing))) true)",
            )
            .await
            .unwrap();
            assert_eq!(
                wire::once(&conn, Op::Eval, b"(peek (f))").await.unwrap(),
                b"(f)"
            );
            for op in [Op::Watch, Op::Query] {
                let err = wire::once(&conn, op, b"(f)").await.unwrap_err();
                assert!(err.contains("read-only"), "{op:?}: {err}");
            }
            let (mut request, mut reply) = conn.open_bi().await.unwrap();
            request.write_all(&[136]).await.unwrap();
            request.write_all(b"((\"f\") ())\n").await.unwrap();
            assert_eq!(
                reply.read_to_end(256).await.unwrap(),
                b"(error \"binding in read-only evaluation\")\n"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify server.query]
// r[verify query.read-only]
#[tokio::test(flavor = "current_thread")]
async fn query_returns_one_result_and_cannot_publish_bindings() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, dir.path()).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(&conn, Op::Eval, b"(let count 7)").await.unwrap();
            assert_eq!(Op::Query as u8, 8);
            let mut reply = wire::request(&conn, Op::Query, b"(+ count 1)")
                .await
                .unwrap();
            assert!(
                matches!(wire::frame(&mut reply).await.unwrap(),wire::Frame::Done(v) if v == b"8")
            );
            let err = wire::once(&conn, Op::Query, b"(let count 100)")
                .await
                .unwrap_err();
            assert!(err.contains("read-only"), "{err}");
            assert_eq!(wire::once(&conn, Op::Query, b"count").await.unwrap(), b"7");
            kernel.shutdown().await.unwrap();
        })
        .await;
}
