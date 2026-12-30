//! Result bounds across real tool execution, durable lookups and provider replay.
use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use clave_lang::{Value, print, read};
use iroh::{Endpoint, endpoint::presets};
use std::time::Duration;
use tokio::{process::Command, task::LocalSet, time::timeout};

// r[verify minds.result-budget]
#[tokio::test(flavor = "current_thread")]
async fn oversized_registry_and_blocked_string_remain_recoverable_after_new_turns() {
    LocalSet::new().run_until(timeout(Duration::from_secs(50),async {
        let dir = tempfile::tempdir().unwrap();
        let keys = tempfile::tempdir().unwrap();
        let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(),dir.path()).await.unwrap();
        let addr = kernel.addr();
        let peer = format!("{}@{}",addr.id,addr.ip_addrs().next().unwrap());
        let admin = Endpoint::bind(presets::N0).await.unwrap();
        let conn = wire::connect(&admin,addr).await.unwrap();
        let setup = format!(r#"(do (let clave/admin-keys '("{}") minds/max-lisp-chars 180
            minds/default-model '(test tool none) minds/AGENTS.md (fn (id) "42")
            minds {{"mind000a" {{}} "mind000b" {{}}}}) true)"#,admin.id());
        wire::once(&conn,Op::Eval,setup.as_bytes()).await.unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_clave-inference")).args(["--peer",&peer,"--state"])
            .arg(keys.path()).kill_on_drop(true).spawn().unwrap();
        // The watches project only the fields needed by this test so a streaming entry can finish.
        let a = r#"(get-deep minds '("mind000a" transcript))"#;
        let b = r#"(get-deep minds '("mind000b" transcript))"#;
        let done = format!("(list (get-deep {a} '(-1 3 reason)) (get-deep {b} '(-1 3 reason)))");
        let mut watcher = wire::request(&conn,Op::Watch,done.as_bytes()).await.unwrap();
        loop {
            match wire::frame(&mut watcher).await.unwrap() {
                wire::Frame::Sample(v) if v == b"(end_turn end_turn)" => break,
                wire::Frame::Sample(_) => (),
                wire::Frame::Done(_) => panic!("startup watch closed"),
            }
        }
        let payload = print(&Value::String("x".repeat(1600)));
        let mark = format!(r#"(do (let minds (set-deep minds '("mind000b" transcript)
          (append {b} '("before0b" 1 sidebar {{value {payload}}}))))
          (let minds (set-deep minds '("mind000a" transcript)
           (append (append {a} '("before0a" 1 sidebar {{value {payload}}}))
               '("ask00001" 2 statement {{role user text "minds"}})))) true)"#);
        wire::once(&conn,Op::Eval,mark.as_bytes()).await.unwrap();
        let limited = format!("(find (fn (e) (get-deep e '(3 reference-depth) false)) {a} false)");
        let mut cuts = wire::request(&conn,Op::Watch,limited.as_bytes()).await.unwrap();
        let cut = loop {
            match wire::frame(&mut cuts).await.unwrap() {
                wire::Frame::Sample(v) if v!=b"false" => break read(std::str::from_utf8(&v).unwrap()).unwrap(),
                wire::Frame::Sample(_) => (),
                wire::Frame::Done(_) => panic!("no reduced tool result"),
            }
        };
        let Value::List(cut)=cut else{panic!()};
        let Value::Map(data)=&cut[3] else{panic!()};
        let output=data.entries.get(&Value::sym("output")).unwrap();
        assert!(print(output).chars().count() <=180);
        assert_eq!(data.entries.get(&Value::sym("reference-depth")),Some(&Value::num(1.)));
        let Value::Map(output)=output else{panic!()};
        let reference=print(output.entries.get(&Value::String("mind000b".into())).unwrap());
        let change=format!(r#"(do (let minds (set-deep minds '("mind000b" transcript)
            (append {b} '("after00b" 3 sidebar {{}})))) true)"#);
        wire::once(&conn,Op::Eval,change.as_bytes()).await.unwrap();
        let immutable=format!("(get-deep {reference} '(transcript -1 0))");
        assert_eq!(wire::once(&conn,Op::Query,immutable.as_bytes()).await.unwrap(),br#""before0b""#);
        let archive=format!("(get minds/mind000a/tool-results {})", print(data.entries.get(&Value::sym("archive-id")).unwrap()));
        assert_eq!(wire::once(&conn,Op::Query,format!("(keys {archive})").as_bytes()).await.unwrap(), br#"("mind000a" "mind000b")"#);
        let outsider=Endpoint::bind(presets::N0).await.unwrap();
        let external=wire::connect(&outsider,kernel.addr()).await.unwrap();
        assert!(wire::once(&external,Op::Eval,b"(let minds/mind000a/tool-results {})").await.unwrap_err().contains("locked"));

        let ask=format!(r#"(do (let minds (set-deep minds '("mind000a" transcript) (append {a}
             '("ask00002" 4 statement {{role user text "(get-deep minds '(\"mind000b\" transcript -2 3 value))"}})))) true)"#);
        wire::once(&conn,Op::Eval,ask.as_bytes()).await.unwrap();
        let blocked=format!("(find (fn (e) (= (get-deep e '(3 status)) 'blocked)) {a} false)");
        let mut blocked=wire::request(&conn,Op::Watch,blocked.as_bytes()).await.unwrap();
        let v = loop {
            match wire::frame(&mut blocked).await.unwrap() {
                wire::Frame::Sample(v) if v!=b"false" => break read(std::str::from_utf8(&v).unwrap()).unwrap(),
                wire::Frame::Sample(_) => (),
                wire::Frame::Done(_) => panic!("no blocked tool result"),
            }
        };
        let Value::List(row)=v else {panic!()};
        let Value::Map(data)=&row[3] else {panic!()};
        assert!(!data.entries.contains_key(&Value::sym("output")));
        let key=print(data.entries.get(&Value::sym("archive-id")).unwrap());
        let lookup=format!("(get-deep minds/mind000a/tool-results '({key}))");
        let Value::String(diagnostic)=data.entries.get(&Value::sym("diagnostic")).unwrap() else{panic!()};
        assert!(diagnostic.contains(&lookup));
        let small=print(&Value::String(format!("(len (string->list {lookup}))")));
        let ask=format!(r#"(do (let minds (set-deep minds '("mind000a" transcript) (append {a}
             '("ask00003" 5 statement {{role user text {small}}})))) true)"#);
        wire::once(&conn,Op::Eval,ask.as_bytes()).await.unwrap();
        let recovered=format!("(find (fn (e) (= (get-deep e '(3 output)) 1600)) {a} false)");
        let mut small=wire::request(&conn,Op::Watch,recovered.as_bytes()).await.unwrap();
        loop {
            match wire::frame(&mut small).await.unwrap() {
                wire::Frame::Sample(v) if v!=b"false" => break,
                wire::Frame::Sample(_) => (),
                wire::Frame::Done(_) => panic!("smaller query did not recover the original"),
            }
        }
        child.kill().await.unwrap();
        kernel.shutdown().await.unwrap();
    })).await.unwrap();
}
