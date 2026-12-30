use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::time::Duration;
use tokio::{task::LocalSet, time::timeout};

// r[verify server.transport]
// r[verify blob.transfer]
#[tokio::test(flavor = "current_thread")]
async fn unknown_modes_wrong_alpns_and_short_blob_ids_fault_before_evaluation() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let control = wire::connect(&client, kernel.addr()).await.unwrap();

            for request in [
                b"(unknown 1)".as_slice(), b"(query 1 2)", b"(query (+ 1 2)", b"(query \"unfinished)",
                b"(query (list 1})", &[6, 0xff], b"(blob-get #blob:0000000000000000)",
            ] {
                let (mut tx, mut rx) = control.open_bi().await.unwrap();
                tx.write_all(request).await.unwrap();
                tx.finish().unwrap();
                let reply = timeout(Duration::from_secs(2), rx.read_to_end(256)).await.unwrap().unwrap();
                let reply = clave_lang::read(std::str::from_utf8(&reply).unwrap()).unwrap();
                assert!(matches!(reply, clave_lang::Value::List(xs) if xs.len() == 2 && xs.front() == Some(&clave_lang::Value::sym("error"))), "{request:?}");
            }
            let binary = client.connect(kernel.addr(), wire::BLOB_ALPN).await.unwrap();
            assert_eq!(wire::once(&binary, Op::BlobGet, &[1, 2, 3, 4]).await.unwrap_err(), "expected 8-byte blob id");
            let (mut tx, mut rx) = binary.open_bi().await.unwrap();
            tx.write_all(b"(query 1)").await.unwrap();
            tx.finish().unwrap();
            let reply = rx.read_to_end(256).await.unwrap();
            assert_eq!(reply[0], 2);
            assert_eq!(u32::from_be_bytes(reply[1..5].try_into().unwrap()) as usize, reply.len() - 5);
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify server.transport]
#[tokio::test(flavor = "current_thread")]
async fn a_control_form_past_sixty_four_mebibytes_faults_without_buffering_more() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            let (mut tx, mut rx) = conn.open_bi().await.unwrap();
            tx.write_all(b"(query ").await.unwrap();
            // One unterminated symbol longer than the limit. The kernel never sees a complete form.
            let chunk = vec![b'x'; 1024 * 1024];
            let send = async {
                for _ in 0..=64 {
                    tx.write_all(&chunk).await?;
                }
                tx.write_all(b")").await
            };
            let reply = timeout(Duration::from_secs(60), async {
                let _ = send.await;
                rx.read_to_end(256).await.unwrap()
            })
            .await
            .unwrap();
            assert_eq!(
                String::from_utf8(reply).unwrap(),
                "(error \"control form exceeds 64 MiB\")"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}
