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

            // The invocation bit suits mutation and query alone, and a form needs its terminating LF.
            for (prologue, expected) in [
                (vec![9, b'1', b'\n'], "unknown operation"),
                (
                    vec![0x80 | 1, b'1', b'\n'],
                    "invalid external invocation mode",
                ),
                (vec![0x80 | 5], "invalid external invocation mode"),
                (vec![0, b'1'], "control stream closed mid-form"),
            ] {
                let (mut tx, mut rx) = control.open_bi().await.unwrap();
                tx.write_all(&prologue).await.unwrap();
                tx.finish().unwrap();
                let reply = timeout(Duration::from_secs(2), rx.read_to_end(256))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    String::from_utf8(reply).unwrap(),
                    format!("(error \"{expected}\")\n"),
                    "{prologue:?}"
                );
            }

            // The control ALPN also carries binary transfers, so a short identifier faults there.
            assert_eq!(
                wire::once(&control, Op::BlobGet, &[1, 2, 3, 4])
                    .await
                    .unwrap_err(),
                "expected 8-byte blob id"
            );

            // The binary ALPN carries nothing else, and answers in binary frames: tag 2 is a diagnostic.
            let binary = client
                .connect(kernel.addr(), wire::BLOB_ALPN)
                .await
                .unwrap();
            for prologue in [
                vec![Op::Eval as u8, b'1', b'\n'],
                vec![0x80 | 8, b'1', b'\n'],
            ] {
                let (mut tx, mut rx) = binary.open_bi().await.unwrap();
                tx.write_all(&prologue).await.unwrap();
                tx.finish().unwrap();
                let mut head = [0; 5];
                rx.read_exact(&mut head).await.unwrap();
                assert_eq!(head[0], 2, "{prologue:?}");
                let mut data = vec![0; u32::from_be_bytes(head[1..].try_into().unwrap()) as usize];
                rx.read_exact(&mut data).await.unwrap();
                assert_eq!(
                    String::from_utf8(data).unwrap(),
                    "control operations require clave-kernel/3",
                    "{prologue:?}"
                );
            }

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
            tx.write_all(&[Op::Query as u8]).await.unwrap();
            // One unterminated symbol longer than the limit. The kernel never sees a complete form.
            let chunk = vec![b'x'; 1024 * 1024];
            let send = async {
                for _ in 0..=64 {
                    tx.write_all(&chunk).await?;
                }
                tx.write_all(b"\n").await
            };
            let reply = timeout(Duration::from_secs(60), async {
                let _ = send.await;
                rx.read_to_end(256).await.unwrap()
            })
            .await
            .unwrap();
            assert_eq!(
                String::from_utf8(reply).unwrap(),
                "(error \"control form exceeds 64 MiB\")\n"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}
