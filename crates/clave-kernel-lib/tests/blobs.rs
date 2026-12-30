use clave_kernel_lib::BlobStore;

// r[verify blob.store]
#[test]
fn blobs_survive_reopen_and_reject_mismatched_transfers() {
    let dir = tempfile::tempdir().unwrap();
    let store = BlobStore::open(dir.path()).unwrap();
    let id = store.put(b"image").unwrap();
    assert_eq!(store.put(b"image").unwrap(), id);
    assert!(store.receive(id, b"different bytes").is_err());
    assert_eq!(
        BlobStore::open(dir.path()).unwrap().get(id).unwrap(),
        b"image"
    );
}

// r[verify blob.transfer]
#[tokio::test(flavor = "current_thread")]
async fn file_transfer_streams_past_the_expression_frame_limit() {
    use clave_kernel_lib::{Kernel, download, upload, wire};
    use iroh::{Endpoint, endpoint::presets};
    use std::{
        fs::File,
        io::{Seek, SeekFrom, Write},
    };
    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("image");
            let dst = dir.path().join("download");
            let mut file = File::create(&src).unwrap();
            file.seek(SeekFrom::Start(65 * 1024 * 1024)).unwrap();
            file.write_all(b"last bytes").unwrap();
            drop(file);
            let kernel = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                &dir.path().join("kernel"),
            )
            .await
            .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = client
                .connect(kernel.addr(), wire::BLOB_ALPN)
                .await
                .unwrap();
            let id = upload(&conn, &src).await.unwrap();
            download(&conn, id, &dst).await.unwrap();
            let digest = |p| {
                blake3::Hasher::new()
                    .update_reader(File::open(p).unwrap())
                    .unwrap()
                    .finalize()
            };
            assert_eq!(digest(&src), digest(&dst));
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify blob.frames]
// r[verify blob.transfer]
#[tokio::test(flavor = "current_thread")]
async fn binary_clients_exchange_length_prefixed_frames_on_the_blob_alpn() {
    use clave_kernel_lib::{Kernel, wire};
    use iroh::{Endpoint, endpoint::presets};

    tokio::task::LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            {
                let conn = client
                    .connect(kernel.addr(), wire::BLOB_ALPN)
                    .await
                    .unwrap();
                let (mut tx, mut rx) = conn.open_bi().await.unwrap();
                tx.write_all(&[6, 255]).await.unwrap();
                tx.finish().unwrap();
                let reply = rx.read_to_end(13).await.unwrap();
                assert_eq!(&reply[..5], &[1, 0, 0, 0, 8]);
                assert_eq!(&reply[5..], &blake3::hash(&[255]).as_bytes()[..8]);

                let (mut tx, mut rx) = conn.open_bi().await.unwrap();
                tx.write_all(&[5]).await.unwrap();
                tx.write_all(&reply[5..]).await.unwrap();
                tx.finish().unwrap();
                assert_eq!(
                    rx.read_to_end(11).await.unwrap(),
                    [0, 0, 0, 0, 1, 255, 1, 0, 0, 0, 0]
                );

                let (mut tx, mut rx) = conn.open_bi().await.unwrap();
                tx.write_all(&[5, 255]).await.unwrap();
                tx.finish().unwrap();
                let reply = rx.read_to_end(256).await.unwrap();
                assert_eq!(reply[0], 2);
                assert_eq!(
                    u32::from_be_bytes(reply[1..5].try_into().unwrap()) as usize,
                    reply.len() - 5
                );
                assert_eq!(&reply[5..], b"expected 8-byte blob id");
            }
            kernel.shutdown().await.unwrap();
        })
        .await;
}
