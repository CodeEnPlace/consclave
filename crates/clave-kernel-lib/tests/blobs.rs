use clave_kernel_lib::BlobStore;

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
                None,
            )
            .await
            .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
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
