use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

#[tokio::test(flavor = "current_thread")]
async fn control_request_and_response_use_lf_delimited_sexpressions_before_fin() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel =
                Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path(), None)
                    .await
                    .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            let (mut tx, mut rx) = conn.open_bi().await.unwrap();
            tx.write_all(&[Op::Query as u8]).await.unwrap();
            tx.write_all(b"(+ 1 2)\n").await.unwrap();
            assert_eq!(
                tokio::time::timeout(std::time::Duration::from_secs(2), rx.read_to_end(64))
                    .await
                    .unwrap()
                    .unwrap(),
                b"(final 3)\n"
            );
            let (mut tx, mut rx) = conn.open_bi().await.unwrap();
            tx.write_all(&[Op::Query as u8]).await.unwrap();
            tx.write_all(b"missing\n").await.unwrap();
            assert_eq!(
                rx.read_to_end(256).await.unwrap(),
                b"(error \"unbound symbol missing\")\n"
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn reverse_stream_accepts_ping_and_faults_on_fin_before_terminal() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel =
                Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path(), None)
                    .await
                    .unwrap();
            let external = Endpoint::bind(presets::N0).await.unwrap();
            let link = wire::connect(&external, kernel.addr()).await.unwrap();
            let (queue, mut calls) = tokio::sync::mpsc::channel(4);
            tokio::spawn(wire::accept_streams(link.clone(), queue));
            let bind = format!(
                r#"(begin (let job (clave/external-mutation "{}" '("test"))) true)"#,
                external.id()
            );
            wire::once(&link, Op::Eval, bind.as_bytes()).await.unwrap();
            let same_key = wire::connect(&external, kernel.addr()).await.unwrap();
            wire::once(&same_key, Op::Eval, b"(let ordinary 1)")
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(&conn, Op::Eval, b"(begin (let x (job 1)) true)")
                .await
                .unwrap();
            let mut first = calls.recv().await.unwrap();
            assert_eq!(first.body, br#"(("test") (1))"#);
            let mut peek = wire::request(&conn, Op::Query, b"(peek x)").await.unwrap();
            assert!(
                tokio::time::timeout(
                    std::time::Duration::from_secs(3),
                    wire::ping_control(first.control.as_mut().unwrap())
                )
                .await
                .unwrap()
                .unwrap()
            );
            wire::sample(&mut first.reply, b"7").await.unwrap();
            assert!(
                matches!(wire::frame(&mut peek).await.unwrap(),wire::Frame::Done(v) if v==b"7")
            );
            first.reply.finish().unwrap();
            let err = wire::once(&conn, Op::Eval, b"x").await.unwrap_err();
            assert!(err.contains("before a terminal reply"), "{err}");
            let mut next = wire::request(&conn, Op::Eval, b"(job 2)").await.unwrap();
            let mut second = calls.recv().await.unwrap();
            assert_eq!(second.op, Op::Eval);
            assert_eq!(second.body, br#"(("test") (2))"#);
            wire::finish(&mut second.reply, Ok(b"8".to_vec()))
                .await
                .unwrap();
            assert!(
                matches!(wire::frame(&mut next).await.unwrap(),wire::Frame::Done(v) if v==b"8")
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn fallback_dials_a_second_kernel_for_external_calls_and_binary_blobs() {
    use iroh::address_lookup::memory::MemoryLookup;
    LocalSet::new()
        .run_until(async {
            let dirs = tempfile::tempdir().unwrap();
            let secondary = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                &dirs.path().join("secondary"),
                None,
            )
            .await
            .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let binary = client
                .connect(secondary.addr(), wire::BLOB_ALPN)
                .await
                .unwrap();
            let id = wire::once(&binary, Op::BlobPut, b"remote blob")
                .await
                .unwrap();
            let literal = format!(
                "#blob:{:016x}",
                u64::from_be_bytes(id.clone().try_into().unwrap())
            );
            let setup = format!("(begin (let remote (fn (a b) (list a b {literal}))) true)");
            let remote = wire::connect(&client, secondary.addr()).await.unwrap();
            wire::once(&remote, Op::Eval, setup.as_bytes())
                .await
                .unwrap();
            let lookup = MemoryLookup::from_endpoint_info([secondary.addr()]);
            let endpoint = Endpoint::builder(presets::N0)
                .address_lookup(lookup)
                .bind()
                .await
                .unwrap();
            let primary = Kernel::start(endpoint, &dirs.path().join("primary"), None)
                .await
                .unwrap();
            let local = wire::connect(&client, primary.addr()).await.unwrap();
            let expr = format!(
                r#"((clave/external-query "{}" '("remote")) 'unbound "message")"#,
                secondary.addr().id
            );
            assert_eq!(
                wire::once(&local, Op::Eval, expr.as_bytes()).await.unwrap(),
                format!(r#"(unbound "message" {literal})"#).as_bytes()
            );
            assert_eq!(
                wire::once(&local, Op::BlobGet, &id).await.unwrap(),
                b"remote blob"
            );
            primary.shutdown().await.unwrap();
            secondary.shutdown().await.unwrap();
        })
        .await;
}
