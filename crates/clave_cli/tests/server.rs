use std::{
    fs::{self, File},
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

const CLAVE: &str = env!("CARGO_BIN_EXE_clave");

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn start(state: &Path) -> (Server, String) {
    let mut server = Server(
        Command::new(CLAVE)
            .arg("serve")
            .arg(state)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let stdout = server.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let mut peer = String::new();
        BufReader::new(stdout).read_line(&mut peer).unwrap();
        let _ = tx.send(peer);
    });
    let peer = rx
        .recv_timeout(Duration::from_secs(30))
        .expect("server startup");
    assert!(
        !peer.trim().is_empty(),
        "server exited before publishing its ID"
    );
    (server, peer.trim().to_owned())
}

fn run(peer: &str, source: &str) -> Output {
    Command::new(CLAVE)
        .env("CLAVE_PEER", peer)
        .arg("run")
        .arg(source)
        .output()
        .unwrap()
}

fn success(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

// r[verify server.transport] r[verify server.session] r[verify server.durability] r[verify server.identity]
#[test]
fn real_clients_share_a_durable_session_and_reconnect_after_server_loss() {
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("prices.clave");
    let (server, id) = start(&state);
    let lock = File::options()
        .write(true)
        .open(state.with_added_extension("lock"))
        .unwrap();
    assert!(matches!(
        lock.try_lock(),
        Err(std::fs::TryLockError::WouldBlock)
    ));
    success(run(&id, "(let double (fn (x) (* 2 x)))"));
    thread::scope(|threads| {
        let updates: Vec<_> = (0..4)
            .map(|i| {
                let peer = &id;
                threads.spawn(move || success(run(peer, &format!("(let client{i} {i})"))))
            })
            .collect();
        for update in updates {
            update.join().unwrap();
        }
    });
    assert_eq!(
        success(run(&id, "(list client0 client1 client2 client3)")),
        "(0 1 2 3)\n"
    );
    let primary = fs::read(&state).unwrap();
    let mtime = state.metadata().unwrap().modified().unwrap();
    let query = Command::new(CLAVE)
        .env("CLAVE_PEER", "invalid-overridden-id")
        .args(["run", "--peer", &id, "(double 21)"])
        .output()
        .unwrap();
    assert_eq!(success(query), "42\n");
    assert_eq!(
        success(run(&id, "(error \"ordinary\")")),
        "(error \"ordinary\")\n"
    );
    let fault = run(&id, "missing");
    assert!(!fault.status.success());
    assert!(String::from_utf8_lossy(&fault.stderr).contains("(error "));
    assert_eq!(fs::read(&state).unwrap(), primary);
    assert_eq!(state.metadata().unwrap().modified().unwrap(), mtime);
    drop(server);

    let (server, same_id) = start(&state);
    assert_eq!(id, same_id);
    assert_eq!(success(run(&id, "(double 23)")), "46\n");
    drop(server);
    let local = Command::new(CLAVE)
        .arg("probe")
        .arg(&state)
        .arg("(double 25)")
        .output()
        .unwrap();
    assert_eq!(success(local), "50\n");
}

// r[verify server.transport] r[verify server.session]
#[tokio::test]
async fn an_unfinished_request_does_not_hold_the_evaluator() {
    use directories::BaseDirs;
    use iroh::{Endpoint, EndpointAddr, endpoint::presets};

    let dir = tempfile::tempdir().unwrap();
    let (server, peer) = start(&dir.path().join("state"));
    let dirs = BaseDirs::new().unwrap();
    let route_file = dirs
        .runtime_dir()
        .unwrap_or(dirs.cache_dir())
        .join("clave/endpoints")
        .join(&peer);
    let address = fs::read_to_string(route_file)
        .unwrap()
        .lines()
        .map(|line| line.parse().unwrap())
        .fold(
            EndpointAddr::new(peer.parse().unwrap()),
            EndpointAddr::with_ip_addr,
        );
    let client = Endpoint::bind(presets::Minimal).await.unwrap();
    let connection = client.connect(address, b"clave/1").await.unwrap();
    let (mut unfinished, _) = connection.open_bi().await.unwrap();
    unfinished.write_all(b"(let unfinished").await.unwrap();

    let other = peer.clone();
    let result = tokio::time::timeout(
        Duration::from_secs(8),
        tokio::task::spawn_blocking(move || run(&other, "(* 6 7)")),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(success(result), "42\n");

    drop(unfinished);
    client.close().await;
    drop(server);
}
