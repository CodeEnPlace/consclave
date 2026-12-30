use clave_kernel_lib::{
    BlobStore, Kernel,
    wire::{self, Frame, Op},
};
use iroh::{Endpoint, address_lookup::memory::MemoryLookup, endpoint::presets, protocol::Router};
use std::time::Duration;
use tokio::{
    sync::{mpsc, oneshot},
    task::LocalSet,
    time::timeout,
};

// r[verify volatile.publication]
// r[verify external.samples]
// r[verify external.handle]
// r[verify blob.sources]
// r[verify volatile.alias]
// r[verify peek.observation]
// r[verify volatile.binding]
// r[verify volatile.demand]
// r[verify value.volatile]
#[tokio::test(flavor = "current_thread")]
async fn remote_samples_aliases_read_only_calls_and_lazy_blob_cache() {
    LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let provider_dir = tempfile::tempdir().unwrap();
            let blobs = BlobStore::open(provider_dir.path()).unwrap();
            let image = b"binary\0image";
            let hash = blobs.put(image).unwrap();
            let handle = format!("#blob:{:016x}", u64::from_be_bytes(hash));
            let service_endpoint = Endpoint::bind(presets::N0).await.unwrap();
            let (tx, mut incoming) = mpsc::channel(4);
            let blob_router = Router::builder(service_endpoint.clone())
                .accept(wire::BLOB_ALPN, wire::BlobProtocol(tx.clone()))
                .spawn();
            let kernel_endpoint = Endpoint::builder(presets::N0)
                .address_lookup(MemoryLookup::from_endpoint_info([service_endpoint.addr()]))
                .bind()
                .await
                .unwrap();
            let kernel = Kernel::start(kernel_endpoint, state.path()).await.unwrap();
            let provider = wire::register_provider(&service_endpoint, kernel.addr())
                .await
                .unwrap();
            tokio::spawn(wire::accept_streams(provider, tx));
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            let binary = client
                .connect(kernel.addr(), wire::BLOB_ALPN)
                .await
                .unwrap();
            let bind = format!(
                r#"(do (let image (clave/external-mutation "{}")) true)"#,
                service_endpoint.id()
            );
            wire::once(&conn, Op::Eval, bind.as_bytes()).await.unwrap();
            let mut watch = wire::request(&conn, Op::Watch, b"(image)").await.unwrap();
            assert!(
                wire::frame(&mut watch)
                    .await
                    .err()
                    .unwrap()
                    .contains("mutation")
            );
            assert_eq!(
                wire::once(&conn, Op::Eval, b"(peek (image))")
                    .await
                    .unwrap(),
                b"(image)"
            );
            let (go, wait) = oneshot::channel();
            let handle2 = handle.clone();
            let service = tokio::task::spawn_local(async move {
                let mut req = incoming.recv().await.unwrap();
                assert_eq!(req.op, Op::Eval);
                assert_eq!(req.body, b"()");
                wire::sample(&mut req.reply, b"1").await.unwrap();
                wait.await.unwrap();
                wire::finish(&mut req.reply, Ok(handle2.into_bytes()))
                    .await
                    .unwrap();
                let mut fetch = incoming.recv().await.unwrap();
                assert_eq!(fetch.op, Op::BlobGet);
                assert_eq!(fetch.body, hash);
                fetch.finish(Ok(blobs.get(hash).unwrap())).await.unwrap();
            });
            wire::once(&conn, Op::Eval, b"(do (let x (image) y x) 'ok)")
                .await
                .unwrap();
            let mut watch = wire::request(&conn, Op::Watch, b"y").await.unwrap();
            let Frame::Sample(v) = wire::frame(&mut watch).await.unwrap() else {
                panic!("expected preview")
            };
            assert_eq!(v, b"1");
            assert_eq!(
                wire::once(&conn, Op::Eval, b"(peek x)").await.unwrap(),
                b"1"
            );
            go.send(()).unwrap();
            let Frame::Sample(v) = wire::frame(&mut watch).await.unwrap() else {
                panic!("expected final sample")
            };
            assert_eq!(v, handle.as_bytes());
            assert_eq!(
                wire::once(&conn, Op::Eval, b"(peek x)").await.unwrap(),
                handle.as_bytes()
            );
            assert_eq!(
                wire::once(&conn, Op::Eval, b"(clave/is-volatile y)")
                    .await
                    .unwrap(),
                b"false"
            );
            assert_eq!(
                wire::once(&binary, Op::BlobGet, &hash).await.unwrap(),
                image
            );
            timeout(Duration::from_secs(3), service)
                .await
                .unwrap()
                .unwrap();
            blob_router.shutdown().await.unwrap();
            assert_eq!(
                wire::once(&binary, Op::BlobGet, &hash).await.unwrap(),
                image
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}
