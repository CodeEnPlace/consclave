use clave_kernel_lib::{
    Kernel, key,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use std::{process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    task::LocalSet,
    time::timeout,
};

#[tokio::test(flavor = "current_thread")]
async fn hand_registers_one_callable_and_serves_metadata() {
    LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let directory = tempfile::tempdir().unwrap();
            let identity = directory.path().join("hand.key");
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path())
                .await
                .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, addr).await.unwrap();
            let mut hand = Command::new(env!("CARGO_BIN_EXE_clave-hand"))
                .env("CLAVE_PEER", peer)
                .env("CLAVE_IDENTITY", &identity)
                .env("CLAVE_RELAY_URL", "file:///invalid-environment-relay")
                .args(["--relay-url", "http://127.0.0.1:9"])
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(hand.stdout.take().unwrap()).lines();
            let name = timeout(Duration::from_secs(15), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let suffix = name.strip_prefix("hand/").unwrap();
            assert_eq!(suffix.len(), 8);
            assert!(suffix.bytes().all(|b| b.is_ascii_alphanumeric()));
            assert_eq!(
                wire::once(
                    &conn,
                    Op::Query,
                    format!("(clave/is-external {name})").as_bytes()
                )
                .await
                .unwrap(),
                b"true"
            );
            assert_eq!(
                wire::once(&conn, Op::Eval, format!("({name} 'version)").as_bytes())
                    .await
                    .unwrap(),
                b"1"
            );
            let expected = format!("\"{}\"", key(&identity).unwrap().public());
            assert_eq!(
                wire::once(&conn, Op::Eval, format!("({name} 'public-key)").as_bytes())
                    .await
                    .unwrap(),
                expected.as_bytes()
            );
            assert!(
                wire::once(&conn, Op::Eval, format!("({name} 'unknown)").as_bytes())
                    .await
                    .is_err()
            );
            hand.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn commands_stream_cumulative_output_and_report_exit_status() {
    use clave_lang::{Value, print, read};
    LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let work = tempfile::tempdir().unwrap();
            std::fs::write(work.path().join("quoted file"), "file data").unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path())
                .await
                .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, addr).await.unwrap();
            let mut hand = Command::new(env!("CARGO_BIN_EXE_clave-hand"))
                .env("CLAVE_PEER", peer)
                .env_remove("CLAVE_IDENTITY")
                .current_dir(work.path())
                .stdout(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .unwrap();
            let mut lines = BufReader::new(hand.stdout.take().unwrap()).lines();
            let name = timeout(Duration::from_secs(15), lines.next_line())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            for (command, output, status) in [
                ("echo 'one;two' '$HOME'", "one;two $HOME\n", 0.),
                ("cat \"quoted file\"", "file data", 0.),
                ("ls", "quoted file\n", 0.),
            ] {
                let args = Value::list([Value::num(3.), Value::String(command.into())]);
                let source = format!("({name} 'bash '{})", print(&args));
                let data = wire::once(&conn, Op::Eval, source.as_bytes())
                    .await
                    .unwrap();
                let Value::Map(result) = read(std::str::from_utf8(&data).unwrap()).unwrap() else {
                    panic!("expected a map")
                };
                assert_eq!(
                    result.entries[&Value::sym("output")],
                    Value::String(output.into())
                );
                assert_eq!(result.entries[&Value::sym("exit-code")], Value::num(status));
            }
            let fifo = work.path().join("gate");
            assert!(
                Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .await
                    .unwrap()
                    .success()
            );
            wire::once(
                &conn,
                Op::Eval,
                format!("(begin (let waiting ({name} 'bash '(3 \"cat gate\"))) true)").as_bytes(),
            )
            .await
            .unwrap();
            let mut output = wire::request(&conn, Op::Watch, b"waiting").await.unwrap();
            let wire::Frame::Sample(first) = wire::frame(&mut output).await.unwrap() else {
                panic!("expected running output")
            };
            assert_eq!(
                read(std::str::from_utf8(&first).unwrap()).unwrap(),
                read("{output \"\" exit-code ()}").unwrap()
            );
            let mut writer = timeout(
                Duration::from_secs(2),
                tokio::fs::OpenOptions::new().write(true).open(fifo),
            )
            .await
            .unwrap()
            .unwrap();
            use tokio::io::AsyncWriteExt;
            writer.write_all(b"one").await.unwrap();
            writer.flush().await.unwrap();
            let wire::Frame::Sample(first) = wire::frame(&mut output).await.unwrap() else {
                panic!("expected first bytes")
            };
            assert_eq!(
                read(std::str::from_utf8(&first).unwrap()).unwrap(),
                read("{output \"one\" exit-code ()}").unwrap()
            );
            writer.write_all(b"two").await.unwrap();
            writer.flush().await.unwrap();
            let wire::Frame::Sample(second) = wire::frame(&mut output).await.unwrap() else {
                panic!("expected more bytes")
            };
            assert_eq!(
                read(std::str::from_utf8(&second).unwrap()).unwrap(),
                read("{output \"onetwo\" exit-code ()}").unwrap()
            );
            let terminal = timeout(
                Duration::from_secs(6),
                wire::once(&conn, Op::Eval, b"waiting"),
            )
            .await
            .unwrap()
            .unwrap();
            assert_eq!(
                read(std::str::from_utf8(&terminal).unwrap()).unwrap(),
                read("{output \"onetwo\" exit-code 124}").unwrap()
            );
            let write = async {
                writer.write_all(b"closed").await?;
                writer.flush().await
            }
            .await;
            assert_eq!(write.unwrap_err().kind(), std::io::ErrorKind::BrokenPipe);
            let source = format!("({name} 'bash '(3 \"cat 'quoted file' absent\"))");
            let both = wire::once(&conn, Op::Eval, source.as_bytes())
                .await
                .unwrap();
            let Value::Map(both) = read(std::str::from_utf8(&both).unwrap()).unwrap() else {
                panic!("expected map")
            };
            let Value::String(text) = &both.entries[&Value::sym("output")] else {
                panic!("expected output string")
            };
            assert!(
                text.starts_with("file data") && text.contains("absent"),
                "{text}"
            );
            assert_eq!(both.entries[&Value::sym("exit-code")], Value::num(1.));
            hand.kill().await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

#[tokio::test(flavor = "current_thread")]
async fn bash_blob_publishes_only_terminal_stdout_and_bounds_failure_diagnostics() {
    use clave_kernel_lib::BlobStore;
    use clave_lang::{Value, print, read};

    let session = async {
        let state = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let payload = b"binary\0\xff\x80\n";
        std::fs::write(work.path().join("payload"), payload).unwrap();
        std::fs::write(work.path().join("diagnostic"), vec![b'x'; 100_000]).unwrap();
        let reference = BlobStore::open(&work.path().join("expected")).unwrap();
        let expected = reference.put(payload).unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path())
            .await
            .unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
        let client = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&client, addr).await.unwrap();
        let mut hand = Command::new(env!("CARGO_BIN_EXE_clave-hand"))
            .env("CLAVE_PEER", peer)
            .env_remove("CLAVE_IDENTITY")
            .current_dir(work.path())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let name = timeout(
            Duration::from_secs(15),
            BufReader::new(hand.stdout.take().unwrap())
                .lines()
                .next_line(),
        )
        .await
        .unwrap()
        .unwrap()
        .unwrap();

        let command = "cat payload; echo ignored >&2; touch started; while [ ! -e release ]; do sleep 0.05; done";
        let form = format!("(begin (let job ({name} 'bash-blob '(15 \"{command}\"))) true)");
        wire::once(&conn, Op::Eval, form.as_bytes()).await.unwrap();
        let mut peek = wire::request(&conn, Op::Query, b"(peek job)")
            .await
            .unwrap();
        let mut first = Box::pin(wire::frame(&mut peek));
        tokio::select! {
            result = &mut first => panic!("command replied before release: {:?}", result.err()),
            () = async {
                while !work.path().join("started").exists() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            } => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("hand failed to start command"),
        }
        assert!(
            timeout(Duration::from_millis(200), &mut first)
                .await
                .is_err(),
            "unexpected preview"
        );
        std::fs::write(work.path().join("release"), []).unwrap();
        let wire::Frame::Done(bytes) = timeout(Duration::from_secs(5), first)
            .await
            .unwrap()
            .unwrap()
        else {
            panic!("expected terminal blob handle");
        };
        assert_eq!(
            read(std::str::from_utf8(&bytes).unwrap()).unwrap(),
            Value::Blob(expected)
        );
        assert_eq!(
            wire::once(&conn, Op::BlobGet, &expected).await.unwrap(),
            payload
        );

        for (command, code) in [
            ("printf private-stdout; cat diagnostic >&2; exit 23", "23"),
            (
                "printf private-stdout; printf held >&2; sleep 10 & exit 0",
                "124",
            ),
        ] {
            let arguments = Value::list([Value::num(1.), Value::String(command.into())]);
            let source = format!("({name} 'bash-blob '{})", print(&arguments));
            let reason = timeout(
                Duration::from_secs(4),
                wire::once(&conn, Op::Eval, source.as_bytes()),
            )
            .await
            .expect("command exceeded deadline with inherited pipes open")
            .unwrap_err();
            assert!(reason.contains(code), "{reason}");
            assert!(
                reason.contains(if code == "23" { "xxxxxxxx" } else { "held" }),
                "{reason}"
            );
            assert!(!reason.contains("private-stdout"));
            assert!(
                reason.len() < 5000,
                "unbounded diagnostic of {} bytes",
                reason.len()
            );
        }
        let discarded = reference.put(b"private-stdout").unwrap();
        assert!(wire::once(&conn, Op::BlobGet, &discarded).await.is_err());
        hand.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    };
    LocalSet::new().run_until(session).await;
}
