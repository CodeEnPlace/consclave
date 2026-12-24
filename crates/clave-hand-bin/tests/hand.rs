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
            let kernel = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                state.path(),
                None,
            )
            .await
            .unwrap();
            let addr = kernel.addr();
            let peer = format!("{}@{}", addr.id, addr.ip_addrs().next().unwrap());
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, addr).await.unwrap();
            let mut hand = Command::new(env!("CARGO_BIN_EXE_clave-hand"))
                .env("CLAVE_PEER", peer)
                .env("CLAVE_IDENTITY", &identity)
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
async fn fixed_commands_stream_cumulative_output_and_report_exit_status() {
    use clave_lang::{Value, print, read};
    LocalSet::new()
        .run_until(async {
            let state = tempfile::tempdir().unwrap();
            let work = tempfile::tempdir().unwrap();
            std::fs::write(work.path().join("quoted file"), "file data").unwrap();
            let kernel = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                state.path(),
                None,
            )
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
            for command in [
                "sh -c ls",
                "/bin/echo nope",
                "echo hello;ls",
                "echo hi | cat",
                "echo \u{60}ls\u{60}",
                "echo $(ls)",
                "ls > file",
            ] {
                let args = Value::list([Value::num(3.), Value::String(command.into())]);
                let source = format!("({name} 'bash '{})", print(&args));
                assert!(
                    wire::once(&conn, Op::Eval, source.as_bytes())
                        .await
                        .is_err(),
                    "{command}"
                );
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
