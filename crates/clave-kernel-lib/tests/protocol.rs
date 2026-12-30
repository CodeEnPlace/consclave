use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::time::Duration;
use tokio::{task::LocalSet, time::timeout};

// r[verify wire.reply]
// r[verify server.transport]
// r[verify server.query]
#[tokio::test(flavor = "current_thread")]
async fn control_envelopes_finish_before_fin_and_deliver_error_shaped_samples_immediately() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            // Write each byte separately, including UTF-8, delimiters inside strings, and quoted symbols.
            for (mode, form, result) in [
                ("mutation", "(do (let count 1) count)", "1"),
                ("query", "(+ count 2)", "3"),
                (
                    "query",
                    r#"'(ok (sample (error "data")))"#,
                    r#"(ok (sample (error "data")))"#,
                ),
                ("query", r#""雪 (){} \"x\"""#, r#""雪 (){} \"x\"""#),
                ("query", r#"'|a)b|"#, r#"|a)b|"#),
            ] {
                let (mut tx, mut rx) = conn.open_bi().await.unwrap();
                for byte in format!("({mode} {form})").bytes() {
                    tx.write_all(&[byte]).await.unwrap();
                }
                let bytes = timeout(Duration::from_secs(2), rx.read_to_end(512))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(bytes, format!("(ok (final {result}))").as_bytes(), "{form}");
            }
            wire::once(&conn, Op::Eval, br#"(do (let count '(error "data")) true)"#)
                .await
                .unwrap();
            let (mut tx, mut rx) = conn.open_bi().await.unwrap();
            tx.write_all(b"(subscription (if count count missing))")
                .await
                .unwrap();
            let first = br#"(ok (sample (error "data")))"#;
            let mut raw = vec![0; first.len()];
            timeout(Duration::from_secs(2), rx.read_exact(&mut raw))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(&raw, first);
            let mut subscription = wire::request(&conn, Op::Watch, b"(if count count missing)")
                .await
                .unwrap();
            let sample = timeout(Duration::from_secs(2), wire::frame(&mut subscription))
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(sample, wire::Frame::Sample(bytes) if bytes == br#"(error "data")"#));
            wire::once(&conn, Op::Eval, b"(do (let count false) true)")
                .await
                .unwrap();
            let fault = timeout(Duration::from_secs(2), wire::frame(&mut subscription))
                .await
                .unwrap();
            assert!(matches!(fault, Err(reason) if reason == "unbound symbol missing"));
            assert_eq!(
                rx.read_to_end(256).await.unwrap(),
                br#"(error "unbound symbol missing")"#
            );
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
            let service = Endpoint::bind(presets::N0).await.unwrap();
            let link = wire::register_provider(&service, kernel.addr()).await.unwrap();
            assert_eq!(link.remote_id(), kernel.addr().id);
            assert_eq!(link.alpn(), wire::EXTERNAL_ALPN);
            let caller = Endpoint::bind(presets::N0).await.unwrap();
            let registration = wire::connect(&caller, kernel.addr()).await.unwrap();
            let bind = format!(r#"(do (let job (clave/external-mutation "{}")) true)"#, service.id());
            wire::once(&registration, Op::Eval, bind.as_bytes()).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(&conn, Op::Eval, b"(do (let x (job 1)) true)")
                .await
                .unwrap();
            let (mut first_reply, mut first_call) = link.accept_bi().await.unwrap();
            let mut caller_key = [0; 32];
            first_call.read_exact(&mut caller_key).await.unwrap();
            assert_eq!(caller_key, *client.id().as_bytes());
            let mut body = [0; b"(mutation (1))".len()];
            first_call.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"(mutation (1))");
            let mut peek = wire::request(&conn, Op::Query, b"(peek x)").await.unwrap();
            let projection = b"(list (get (append '(1) x) 0) (get (append (list x) 2) -1) (get (set (list x x) 1 3) -1) (len (list x)) (get-deep (list x (list x 7)) '(-1 -1)) (get-deep (set-deep (list x (list x)) '(1 0) 9) '(1 0)))";
            assert_eq!(
                timeout(Duration::from_secs(2), wire::once(&conn, Op::Query, projection))
                    .await
                    .expect("list access waited on an unrelated pending value")
                    .unwrap(), b"(1 2 3 1 7 9)"
            );
            let mut ping = [0; 6];
            timeout(Duration::from_secs(3), first_call.read_exact(&mut ping)).await.unwrap().unwrap();
            assert_eq!(&ping, b"(ping)");
            first_reply.write_all(b"(ok (sample 7))").await.unwrap();
            assert!(
                matches!(wire::frame(&mut peek).await.unwrap(),wire::Frame::Done(v) if v==b"7")
            );
            first_reply.finish().unwrap();
            let err = wire::once(&conn, Op::Eval, b"x").await.unwrap_err();
            assert!(err.contains("before a terminal reply"), "{err}");
            let mut next = wire::request(&conn, Op::Eval, b"(job 2)").await.unwrap();
            let (mut second_reply, mut second_call) = link.accept_bi().await.unwrap();
            second_call.read_exact(&mut caller_key).await.unwrap();
            assert_eq!(caller_key, *client.id().as_bytes());
            second_call.read_exact(&mut body).await.unwrap();
            assert_eq!(&body, b"(mutation (2))");
            second_reply.write_all(b"(ok (sample (error retry)))(ok (final 8))").await.unwrap();
            second_reply.finish().unwrap();
            assert!(
                matches!(wire::frame(&mut next).await.unwrap(),wire::Frame::Done(v) if v==b"8")
            );
            let mut stale = wire::request(&conn, Op::Eval, b"(let late (+ (job 3) 1))")
                .await
                .unwrap();
            let (mut interrupted_reply, mut interrupted_call) = link.accept_bi().await.unwrap();
            interrupted_call.read_exact(&mut caller_key).await.unwrap();
            assert_eq!(caller_key, *client.id().as_bytes());
            wire::once(&conn, Op::Eval, b"(let late 42)").await.unwrap();
            interrupted_reply.write_all(b"(ok (final 1))").await.unwrap();
            interrupted_reply.finish().unwrap();
            assert!(
                wire::frame(&mut stale)
                    .await
                    .err()
                    .unwrap()
                    .contains("root changed during evaluation")
            );
            assert_eq!(wire::once(&conn, Op::Query, b"late").await.unwrap(), b"42");
            let search = Endpoint::bind(presets::N0).await.unwrap();
            let search_link = wire::register_provider(&search, kernel.addr()).await.unwrap();
            let query = format!(r#"((clave/external-query "{}") 3)"#, search.id());
            let mut result = wire::request(&registration, Op::Query, query.as_bytes()).await.unwrap();
            let (mut third_reply, mut third_call) = search_link.accept_bi().await.unwrap();
            third_call.read_exact(&mut caller_key).await.unwrap();
            assert_eq!(caller_key, *caller.id().as_bytes());
            let mut query = [0; b"(query (3))".len()];
            third_call.read_exact(&mut query).await.unwrap();
            assert_eq!(&query, b"(query (3))");
            third_reply.write_all(b"(ok (final 9))").await.unwrap();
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
                r#"(do (let job (clave/external-mutation "{}")) true)"#,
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
// r[verify external.handle]
#[tokio::test(flavor = "current_thread")]
async fn kernel_dials_unregistered_service_with_original_caller_and_evaluated_arguments() {
    use iroh::address_lookup::memory::MemoryLookup;
    use tokio::sync::mpsc;
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let service = Endpoint::builder(presets::N0)
                .alpns(vec![wire::EXTERNAL_ALPN.to_vec()])
                .bind()
                .await
                .unwrap();
            let lookup = MemoryLookup::from_endpoint_info([service.addr()]);
            let endpoint = Endpoint::builder(presets::N0)
                .address_lookup(lookup)
                .bind()
                .await
                .unwrap();
            let kernel = Kernel::start(endpoint, dir.path()).await.unwrap();
            let kernel_key = kernel.addr().id;
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let client_key = client.id();
            let service_id = service.id();
            let listener = service.clone();
            let worker = tokio::task::spawn_local(async move {
                let connection = listener.accept().await.unwrap().await.unwrap();
                assert_eq!(connection.alpn(), wire::EXTERNAL_ALPN);
                assert_eq!(connection.remote_id(), kernel_key);
                let (tx, mut incoming) = mpsc::channel(1);
                let server = tokio::spawn(wire::accept_streams(connection, tx));
                let mut external = incoming.recv().await.unwrap();
                assert_eq!(external.caller, client_key);
                assert_eq!(external.body, br#"(unbound "message")"#);
                external.finish(Ok(external.body.clone())).await.unwrap();
                server.await.unwrap();
            });
            let local = wire::connect(&client, kernel.addr()).await.unwrap();
            let source = format!(r#"((clave/external-query "{service_id}") 'unbound "message")"#);
            assert_eq!(
                wire::once(&local, Op::Query, source.as_bytes())
                    .await
                    .unwrap(),
                br#"(unbound "message")"#
            );
            let self_call = format!(r#"((clave/external-query "{kernel_key}"))"#);
            assert!(
                wire::once(&local, Op::Query, self_call.as_bytes())
                    .await
                    .is_err()
            );
            service.close().await;
            worker.await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify external.handle]
// r[verify external.invocation]
#[tokio::test(flavor = "current_thread")]
async fn misaddressed_invocations_between_kernels_fault_without_registering_the_dialer() {
    use iroh::address_lookup::memory::MemoryLookup;
    LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let routes = MemoryLookup::new();
            let a = Endpoint::builder(presets::N0)
                .address_lookup(routes.clone())
                .bind()
                .await
                .unwrap();
            let b = Endpoint::builder(presets::N0)
                .address_lookup(routes.clone())
                .bind()
                .await
                .unwrap();
            routes.add_endpoint_info(a.addr());
            routes.add_endpoint_info(b.addr());
            let first = Kernel::start(a.clone(), &state.path().join("first"))
                .await
                .unwrap();
            let second = Kernel::start(b, &state.path().join("second"))
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();

            // Keep A's misdirected connection live so an erroneous reverse route would capture B's call back to A.
            let wrong = a.connect(second.addr(), wire::EXTERNAL_ALPN).await.unwrap();
            let (_tx, mut reply) = wire::invocation(&wrong, client.id(), true, b"()")
                .await
                .unwrap();
            let result = timeout(Duration::from_secs(3), wire::frame(&mut reply))
                .await
                .unwrap();
            assert!(matches!(result, Err(reason) if reason == "kernel is not an external service"));
            let link = wire::connect(&client, second.addr()).await.unwrap();
            let query = format!(r#"((clave/external-query "{}"))"#, first.addr().id);
            let response = timeout(
                Duration::from_secs(3),
                wire::once(&link, Op::Query, query.as_bytes()),
            )
            .await;
            assert_eq!(
                response
                    .expect("wrong caller registered as reverse route")
                    .unwrap_err(),
                "kernel is not an external service"
            );
            assert_eq!(
                wire::once(&link, Op::Query, b"(+ 1 1)").await.unwrap(),
                b"2"
            );
            first.shutdown().await.unwrap();
            second.shutdown().await.unwrap();
        })
        .await;
}

// r[verify wire.reply]
// r[verify external.samples]
#[tokio::test]
async fn terminal_envelopes_end_the_reply_immediately_even_with_further_bytes_on_the_stream() {
    let provider = Endpoint::builder(presets::N0)
        .alpns(vec![wire::EXTERNAL_ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let client = Endpoint::bind(presets::N0).await.unwrap();
    let (out, incoming) = tokio::join!(
        client.connect(provider.addr(), wire::EXTERNAL_ALPN),
        async { provider.accept().await.unwrap().await }
    );
    let out = out.unwrap();
    let incoming = incoming.unwrap();
    for success in [true, false] {
        let (_request, mut response) = wire::invocation(&out, client.id(), true, b"()")
            .await
            .unwrap();
        let (mut tx, _rx) = incoming.accept_bi().await.unwrap();
        if success {
            tx.write_all(b"(ok (final (error data)))(ok (sample late))")
                .await
                .unwrap();
            assert!(
                matches!(wire::frame(&mut response).await, Ok(wire::Frame::Done(bytes)) if bytes == b"(error data)")
            );
        } else {
            tx.write_all(b"(error \"failed\")(ok (final late))")
                .await
                .unwrap();
            assert!(matches!(wire::frame(&mut response).await, Err(reason) if reason == "failed"));
        }
        let next = timeout(Duration::from_secs(2), wire::frame(&mut response))
            .await
            .unwrap();
        assert!(matches!(next, Err(reason) if reason == "reply already ended"));
    }
}
