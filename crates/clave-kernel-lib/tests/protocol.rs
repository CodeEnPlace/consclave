use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    task::LocalSet,
    time::timeout,
};

// r[verify wire.reply]
// r[verify server.transport]
// r[verify server.query]
#[tokio::test(flavor = "current_thread")]
async fn control_request_and_response_use_lf_delimited_sexpressions_before_fin() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            for (mode, form, result) in [
                (Op::Eval, "(do (let count 1) count)", "1"),
                (Op::Query, "(+ count 2)", "3"),
                (Op::Query, "'(ok 3)", "(ok 3)"),
                (Op::Query, "'(final 3)", "(final 3)"),
                (Op::Query, "'(volatile x)", "(volatile x)"),
                (Op::Eval, "'(error \"data\")", "(error \"data\")"),
            ] {
                let (mut tx, mut rx) = conn.open_bi().await.unwrap();
                tx.write_all(&[mode as u8]).await.unwrap();
                tx.write_all(format!("{form}\n").as_bytes()).await.unwrap();
                assert_eq!(
                    timeout(Duration::from_secs(2), rx.read_to_end(256))
                        .await
                        .unwrap()
                        .unwrap(),
                    format!("(ok {result})\n").as_bytes(),
                    "{form}"
                );
                assert_eq!(
                    wire::once(&conn, mode, form.as_bytes()).await.unwrap(),
                    result.as_bytes()
                );
            }

            let (mut watch_tx, watch_rx) = conn.open_bi().await.unwrap();
            watch_tx.write_all(&[Op::Watch as u8]).await.unwrap();
            watch_tx.write_all(b"count\n").await.unwrap();
            let mut samples = BufReader::new(watch_rx).lines();
            let first = timeout(Duration::from_secs(2), samples.next_line())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(first.as_deref(), Some("1"));
            wire::once(&conn, Op::Eval, br#"(do (let count '(error "data")) true)"#)
                .await
                .unwrap();
            let second = timeout(Duration::from_secs(2), samples.next_line())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(second.as_deref(), Some(r#"(error "data")"#));

            let listener = wire::connect(&client, kernel.addr()).await.unwrap();
            let received = listener.stats().frame_rx.stream;
            let mut subscription = wire::request(&listener, Op::Watch, b"(if count count missing)")
                .await
                .unwrap();
            // An error-shaped sample needs lookahead. Wait for its bytes on this subscription's dedicated connection.
            timeout(Duration::from_secs(2), async {
                while listener.stats().frame_rx.stream == received {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            wire::once(&conn, Op::Eval, b"(do (let count 2) true)")
                .await
                .unwrap();
            for expected in [br#"(error "data")"#.as_slice(), b"2"] {
                let frame = timeout(Duration::from_secs(2), wire::frame(&mut subscription))
                    .await
                    .unwrap()
                    .unwrap();
                assert!(matches!(frame, wire::Frame::Sample(bytes) if bytes == expected));
            }
            wire::once(&conn, Op::Eval, b"(do (let count false) true)")
                .await
                .unwrap();
            let fault = timeout(Duration::from_secs(2), wire::frame(&mut subscription))
                .await
                .unwrap();
            assert!(matches!(fault, Err(reason) if reason == "unbound symbol missing"));

            for mode in [Op::Eval, Op::Query, Op::Watch] {
                let (mut tx, mut rx) = conn.open_bi().await.unwrap();
                tx.write_all(&[mode as u8]).await.unwrap();
                tx.write_all(b"missing\n").await.unwrap();
                assert_eq!(
                    timeout(Duration::from_secs(2), rx.read_to_end(256))
                        .await
                        .unwrap()
                        .unwrap(),
                    b"(error \"unbound symbol missing\")\n"
                );
            }
            for mode in [Op::Eval, Op::Query] {
                let reason = wire::once(&conn, mode, br#"(("+") (1 2))"#)
                    .await
                    .unwrap_err();
                assert!(reason.contains("expected a callable value"), "{reason}");
            }
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify external.invocation]
// r[verify external.samples]
// r[verify primitive.list-access]
// r[verify external.handle]
// r[verify volatile.publication]
#[tokio::test(flavor = "current_thread")]
async fn reverse_stream_accepts_ping_and_faults_on_fin_before_terminal() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let external = Endpoint::bind(presets::N0).await.unwrap();
            let link = wire::connect(&external, kernel.addr()).await.unwrap();
            let bind = format!(
                r#"(do (let job (clave/external-mutation "{}" '("test"))) true)"#,
                external.id()
            );
            wire::once(&link, Op::Eval, bind.as_bytes()).await.unwrap();
            let same_key = wire::connect(&external, kernel.addr()).await.unwrap();
            wire::once(&same_key, Op::Eval, b"(let ordinary 1)")
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(&conn, Op::Eval, b"(do (let x (job 1)) true)")
                .await
                .unwrap();
            let (mut first_reply, mut first_call) = link.accept_bi().await.unwrap();
            let mut mode = [0];
            first_call.read_exact(&mut mode).await.unwrap();
            assert_eq!(mode, [128]);
            let mut messages = BufReader::new(first_call).lines();
            assert_eq!(
                messages.next_line().await.unwrap().as_deref(),
                Some(r#"(("test") (1))"#)
            );
            let mut peek = wire::request(&conn, Op::Query, b"(peek x)").await.unwrap();
            let projection = b"(list (get (append '(1) x) 0) (get (append (list x) 2) -1) (get (set (list x x) 1 3) -1) (len (list x)) (get-deep (list x (list x 7)) '(-1 -1)) (get-deep (set-deep (list x (list x)) '(1 0) 9) '(1 0)))";
            assert_eq!(
                timeout(Duration::from_secs(2), wire::once(&conn, Op::Query, projection))
                    .await
                    .expect("list access waited on an unrelated pending value")
                    .unwrap(), b"(1 2 3 1 7 9)"
            );
            assert_eq!(
                timeout(Duration::from_secs(3), messages.next_line())
                    .await
                    .unwrap()
                    .unwrap()
                    .as_deref(),
                Some("ping")
            );
            first_reply.write_all(b"(volatile 7)\n").await.unwrap();
            assert!(
                matches!(wire::frame(&mut peek).await.unwrap(),wire::Frame::Done(v) if v==b"7")
            );
            first_reply.finish().unwrap();
            let err = wire::once(&conn, Op::Eval, b"x").await.unwrap_err();
            assert!(err.contains("before a terminal reply"), "{err}");
            let mut next = wire::request(&conn, Op::Eval, b"(job 2)").await.unwrap();
            let (mut second_reply, mut second_call) = link.accept_bi().await.unwrap();
            second_call.read_exact(&mut mode).await.unwrap();
            assert_eq!(mode, [128]);
            let mut messages = BufReader::new(second_call).lines();
            assert_eq!(
                messages.next_line().await.unwrap().as_deref(),
                Some(r#"(("test") (2))"#)
            );
            second_reply.write_all(b"(final 8)\n").await.unwrap();
            second_reply.finish().unwrap();
            assert!(
                matches!(wire::frame(&mut next).await.unwrap(),wire::Frame::Done(v) if v==b"8")
            );
            let mut stale = wire::request(&conn, Op::Eval, b"(let late (+ (job 3) 1))")
                .await
                .unwrap();
            let (mut interrupted_reply, mut interrupted_call) = link.accept_bi().await.unwrap();
            interrupted_call.read_exact(&mut mode).await.unwrap();
            assert_eq!(mode, [128]);
            wire::once(&conn, Op::Eval, b"(let late 42)").await.unwrap();
            interrupted_reply.write_all(b"(final 1)\n").await.unwrap();
            interrupted_reply.finish().unwrap();
            assert!(
                wire::frame(&mut stale)
                    .await
                    .err()
                    .unwrap()
                    .contains("root changed during evaluation")
            );
            assert_eq!(wire::once(&conn, Op::Query, b"late").await.unwrap(), b"42");
            let query = format!(
                r#"((clave/external-query "{}" '("test")) 3)"#,
                external.id()
            );
            let mut result = wire::request(&conn, Op::Query, query.as_bytes())
                .await
                .unwrap();
            let (mut third_reply, mut third_call) = link.accept_bi().await.unwrap();
            third_call.read_exact(&mut mode).await.unwrap();
            assert_eq!(mode, [136]);
            let mut messages = BufReader::new(third_call).lines();
            assert_eq!(
                messages.next_line().await.unwrap().as_deref(),
                Some(r#"(("test") (3))"#)
            );
            third_reply.write_all(b"(final 9)\n").await.unwrap();
            third_reply.finish().unwrap();
            assert!(
                matches!(wire::frame(&mut result).await.unwrap(), wire::Frame::Done(v) if v == b"9")
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify external.connect-timeout]
#[tokio::test(flavor = "current_thread")]
async fn fresh_call_to_disconnected_provider_times_out() {
    use iroh::{EndpointAddr, address_lookup::memory::MemoryLookup};
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let provider = Endpoint::bind(presets::N0).await.unwrap();
            // A silent UDP address keeps the reconnect pending independently of public discovery.
            let silent = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            let addr = EndpointAddr::new(provider.id()).with_ip_addr(silent.local_addr().unwrap());
            let endpoint = Endpoint::builder(presets::N0)
                .clear_address_lookup()
                .address_lookup(MemoryLookup::from_endpoint_info([addr]))
                .bind()
                .await
                .unwrap();
            let kernel = Kernel::start(endpoint, dir.path()).await.unwrap();
            let link = wire::connect(&provider, kernel.addr()).await.unwrap();
            let bind = format!(
                r#"(do (let job (clave/external-mutation "{}" '("test"))) true)"#,
                provider.id()
            );
            wire::once(&link, Op::Eval, bind.as_bytes()).await.unwrap();
            provider.close().await;
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            let start = tokio::time::Instant::now();
            let result = timeout(
                Duration::from_secs(7),
                wire::once(&conn, Op::Eval, b"(job)"),
            )
            .await
            .expect("client still waiting for the provider");
            assert_eq!(result.unwrap_err(), "provider connection timeout");
            assert!(start.elapsed() >= Duration::from_secs(5));
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify external.invocation]
// r[verify blob.sources]
// r[verify blob.transfer]
#[tokio::test(flavor = "current_thread")]
async fn fallback_dials_a_second_kernel_for_external_calls_and_binary_blobs() {
    use iroh::address_lookup::memory::MemoryLookup;
    LocalSet::new()
        .run_until(async {
            let dirs = tempfile::tempdir().unwrap();
            let secondary = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                &dirs.path().join("secondary"),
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
            let setup = format!("(do (let remote (fn (a b) (list a b {literal}))) true)");
            let remote = wire::connect(&client, secondary.addr()).await.unwrap();
            wire::once(&remote, Op::Eval, setup.as_bytes())
                .await
                .unwrap();
            wire::once(
                &remote,
                Op::Eval,
                b"(do (let box {a 1} modify (fn () (get (set box 'a 7) 'a))) (lock box a) true)",
            )
            .await
            .unwrap();
            let own_call = format!(
                r#"((clave/external-mutation "{}" '("modify")))"#,
                secondary.addr().id
            );
            assert_eq!(
                wire::once(&remote, Op::Eval, own_call.as_bytes())
                    .await
                    .unwrap(),
                b"7"
            );
            let stranger = Endpoint::bind(presets::N0).await.unwrap();
            let other = wire::connect(&stranger, secondary.addr()).await.unwrap();
            assert!(
                wire::once(&other, Op::Eval, own_call.as_bytes())
                    .await
                    .unwrap_err()
                    .contains("locked")
            );
            let lookup = MemoryLookup::from_endpoint_info([secondary.addr()]);
            let endpoint = Endpoint::builder(presets::N0)
                .address_lookup(lookup)
                .bind()
                .await
                .unwrap();
            let primary = Kernel::start(endpoint, &dirs.path().join("primary"))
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
