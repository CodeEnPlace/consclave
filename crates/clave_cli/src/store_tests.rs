use super::*;
use futures::executor::block_on;
use tempfile::tempdir;

// r[verify server.session] r[verify server.durability]
#[test]
fn failed_backup_aborts_before_publishing_and_retry_can_commit() {
    block_on(async {
        let dir = tempdir().unwrap();
        let primary = dir.path().join("state");
        let mut store = Store::open(&primary).await.unwrap();
        let before = fs::read(&primary).unwrap();
        let archive = primary.with_added_extension("snapshots");
        fs::write(&archive, "blocked").unwrap();
        let err = store.eval("(let changed true)").await.unwrap_err();
        assert!(err.starts_with("(error "), "{err}");
        assert_eq!(fs::read(&primary).unwrap(), before);
        assert!(store.health.check().is_ok());
        assert!(store.eval("changed").await.is_err());
        fs::remove_file(archive).unwrap();
        store.eval("(let changed true)").await.unwrap();
        drop(store);
        assert_eq!(probe(&primary, "changed").await.unwrap(), "true");
    });
}

// r[verify server.session]
#[test]
fn read_only_and_aborted_forms_leave_the_original_inode_and_archives_untouched() {
    block_on(async {
        let dir = tempdir().unwrap();
        let primary = dir.path().join("state");
        let mut store = Store::open(&primary).await.unwrap();
        let old = dir.path().join("old");
        fs::hard_link(&primary, &old).unwrap();
        assert_eq!(store.eval("(+ 40 2)").await.unwrap(), "42");
        assert!(store.eval("(let partial true bad missing)").await.is_err());
        assert!(store.eval("partial").await.is_err());
        assert!(snapshots::candidates(&primary).unwrap().is_empty());
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            assert_eq!(
                fs::metadata(primary).unwrap().ino(),
                fs::metadata(old).unwrap().ino()
            );
        }
    });
}

// r[verify server.recovery]
#[test]
fn corrupt_or_missing_primary_names_the_newest_valid_backup_without_restoring() {
    block_on(async {
        let dir = tempdir().unwrap();
        let primary = dir.path().join("state");
        fs::write(
            &primary,
            crate::inference::host().unwrap().write_state().unwrap(),
        )
        .unwrap();
        File::open(&primary)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        let mut store = Store::open(&primary).await.unwrap();
        store.eval("(let x 2)").await.unwrap();
        store.eval("(let x 3)").await.unwrap();
        drop(store);
        let backups = snapshots::candidates(&primary).unwrap();
        assert!(backups.len() >= 2);
        fs::write(&backups[0], "corrupt latest backup").unwrap();
        let expected = backups
            .get(1)
            .expect("previous state")
            .display()
            .to_string();
        for corrupt in [true, false] {
            if corrupt {
                fs::write(&primary, "garbage").unwrap();
            } else {
                fs::remove_file(&primary).unwrap();
            }
            let err = Store::open(&primary).await.err().expect("refuse recovery");
            assert!(err.contains(&expected), "{err}");
            assert_eq!(primary.exists(), corrupt);
        }
    });
}

// r[verify minds.history-authority] r[verify minds.history-edit]
#[tokio::test]
async fn tool_revises_own_history_then_continues_without_touching_another_mind() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state")).await.unwrap();
    store
        .eval("(let id (mind/new \"tool\") other (mind/new))")
        .await
        .unwrap();
    let untouched = store.eval("(get minds other)").await.unwrap();
    let source = r#"(cond ((let original minds) (cond ((let history (get-or original id ())) (cond ((let prior (get-or history 2 ())) (cond ((let body (get-or prior 3 {})) (cond ((let minds (set original id (set history 2 (set prior 3 (set body 'text "revised"))))) 'done))))))))))"#;
    store
        .eval(&format!(
            "(mind/send id {})",
            print(&Value::String(source.into()))
        ))
        .await
        .unwrap();
    store.infer_until_idle().await.unwrap();
    let history = store.eval("(get minds id)").await.unwrap();
    assert!(
        history.contains("role user text \"revised\"") && history.contains("reason end_turn"),
        "{history}"
    );
    assert_eq!(history.matches(" tool_call ").count(), 1);
    store
        .eval(r#"(mind/send id "(mind/send other \"foreign\")")"#)
        .await
        .unwrap();
    store.infer_until_idle().await.unwrap();
    assert!(
        store
            .eval("(get minds id)")
            .await
            .unwrap()
            .contains("only edit its own history")
    );
    assert_eq!(store.eval("(get minds other)").await.unwrap(), untouched);
}

// r[verify minds.history-authority]
#[tokio::test]
async fn detached_tool_initializer_retains_owner_after_call_result() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state")).await.unwrap();
    let (open, gate) = tokio::sync::watch::channel(false);
    store
        .save(
            store
                .root()
                .clone()
                .with_binding("gate", Value::Settling("gate".into(), Rc::new(Gate(gate))))
                .unwrap(),
        )
        .unwrap();
    store
        .eval("(let id (mind/new \"tool\") other (mind/new))")
        .await
        .unwrap();
    let source = r#"(cond ((let deferred (cond (gate (mind/send other "foreign")))) 42))"#;
    store
        .eval(&format!(
            "(mind/send id {})",
            print(&Value::String(source.into()))
        ))
        .await
        .unwrap();
    let (shared, mut jobs) = store.driven();
    loop {
        let root = shared.borrow().root().clone();
        let next = crate::inference::next(&root, |root| shared.borrow_mut().save(root))
            .await
            .unwrap();
        let Some(next) = next else { break };
        shared.borrow_mut().save(next).unwrap();
    }
    assert!(print(&shared.borrow().root().global("minds").unwrap()).contains("reason end_turn"));
    open.send_replace(true);
    while let Ok(job) = jobs.try_recv() {
        job.await;
    }
    let err = Store::submit(&shared, "deferred").await;
    let err = match err {
        Ok(v) => eval::settle(v).await.unwrap_err(),
        Err(reason) => reason,
    };
    assert!(err.contains("only edit its own history"), "{err}");
    let history = Store::submit(&shared, "(get minds other)").await.unwrap();
    assert!(!print(&history).contains("foreign"));
}

// r[verify minds.tool]
#[test]
fn interrupted_batch_resumes_at_first_uncommitted_call() {
    block_on(async {
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let mut store = Store::open(&state).await.unwrap();
        store
            .eval("(let x 0 id (mind/new \"tool\") other (mind/new))")
            .await
            .unwrap();
        let batch = r#"(calls "(cond ((let old x) (cond ((let x (+ old 1)) x))))"
                "(cond ((let y 8) y))" "(let partial 77 fault missing)" "(let minds {})" "missing-tool-binding" "x")"#;
        let message = print(&Value::String(batch.into()));
        store
            .eval(&format!("(mind/send id {message})"))
            .await
            .unwrap();
        // Persist the provider response. All six calls now exist, with zero results.
        let queued = crate::inference::next(&store.root().clone(), |root| store.save(root))
            .await
            .unwrap()
            .unwrap();
        store.save(queued).unwrap();
        let history = store.eval("(get minds id)").await.unwrap();
        assert_eq!(history.matches(" tool_call ").count(), 6);
        assert_eq!(history.matches("status queued").count(), 6);

        let first = crate::inference::next(&store.root().clone(), |root| store.save(root))
            .await
            .unwrap()
            .unwrap();
        store.save(first).unwrap();
        assert_eq!(store.eval("x").await.unwrap(), "1");
        drop(store);

        let mut store = Store::open(&state).await.unwrap();
        let archive = state.with_added_extension("snapshots");
        let saved_archive = dir.path().join("previous");
        fs::rename(&archive, &saved_archive).unwrap();
        fs::write(&archive, "blocked").unwrap();
        let primary = fs::read(&state).unwrap();
        assert!(store.infer_until_idle().await.is_err());
        assert_eq!(fs::read(&state).unwrap(), primary);
        assert_eq!(
            store
                .eval("(get minds id)")
                .await
                .unwrap()
                .matches("status ok")
                .count(),
            1
        );
        assert!(store.eval("y").await.is_err());
        fs::remove_file(&archive).unwrap();
        fs::rename(saved_archive, archive).unwrap();
        store.infer_until_idle().await.unwrap();
        assert_eq!(store.eval("x").await.unwrap(), "1");
        assert_eq!(store.eval("y").await.unwrap(), "8");
        assert!(store.eval("partial").await.is_err());
        let history = store.eval("(get minds id)").await.unwrap();
        assert_eq!(history.matches(" tool_call ").count(), 6);
        assert_eq!(history.matches("status error").count(), 3);
        assert!(history.contains("reason end_turn"));
        assert!(
            crate::inference::next(&store.root().clone(), |root| store.save(root))
                .await
                .unwrap()
                .is_none()
        );
    });
}

// r[verify observation.history] r[verify peek.observation] r[verify minds.tool-entry] r[verify minds.tool-lifecycle]
#[tokio::test]
async fn network_peek_reads_suspended_tool_before_settlement() {
    use clave_core::{Sample, SettlingSource};
    use futures::{FutureExt, future::LocalBoxFuture};
    use iroh::{Endpoint, SecretKey, endpoint::presets};
    use std::rc::Rc;
    use tokio::sync::{Notify, watch};

    struct Output(Rc<Notify>, watch::Receiver<bool>);
    impl SettlingSource for Output {
        fn sample(&self) -> Result<Sample, String> {
            let done = *self.1.borrow();
            Ok(Sample {
                value: Value::num(if done { 12. } else { 7. }),
                volatile: !done,
            })
        }

        fn settled(&self) -> LocalBoxFuture<'static, Result<Value, String>> {
            self.0.notify_one();
            let mut done = self.1.clone();
            async move {
                done.wait_for(|done| *done)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(Value::num(12.))
            }
            .boxed_local()
        }
    }

    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    let started = Rc::new(Notify::new());
    let (finish, receiver) = watch::channel(false);
    let host = Value::Settling("output".into(), Rc::new(Output(started.clone(), receiver)));
    store
        .save(store.root.clone().with_binding("output", host).unwrap())
        .unwrap();
    store.eval("(let id (mind/new \"tool\"))").await.unwrap();
    store.eval(r#"(mind/send id "output")"#).await.unwrap();
    let published = store.published();
    let client = async {
        started.notified().await;
        let key = fs::read(path.with_added_extension("key")).unwrap();
        let peer = SecretKey::from_bytes(&key.try_into().unwrap()).public();
        let endpoint = Endpoint::bind(presets::N0).await.unwrap();
        let root = published.borrow().clone();
        let Value::Map(minds) = root.global("minds").unwrap() else {
            panic!("missing minds")
        };
        let Value::List(history) = &minds[&root.global("id").unwrap()] else {
            panic!("missing history")
        };
        let index = history.iter().position(|event| matches!(event, Value::List(fields) if fields.get(2) == Some(&Value::sym("tool_call")))).unwrap();
        let preview = format!(
            "(peek (get-or (get-or (get-or (get-or minds id ()) {index} ()) 3 {{}}) 'source ()))"
        );
        assert_eq!(
            crate::network::exchange(&endpoint, peer, &preview)
                .await
                .unwrap(),
            "7"
        );
        let crash_snapshot = read_snapshot(&path, None, &root).unwrap();
        let result = format!(
            "(get (first (rest (get (first (rest (get (first (rest (get minds id))) {index}))) 3))) 'result)"
        );
        assert_eq!(
            crate::network::exchange(&endpoint, peer, &format!("(peek {result})"))
                .await
                .unwrap(),
            "(ok 7)"
        );
        let volatile = format!("(clave/is-volatile (first (rest {result})))");
        assert_eq!(
            crate::network::exchange(&endpoint, peer, &volatile)
                .await
                .unwrap(),
            "true"
        );
        let read = crate::network::exchange(&endpoint, peer, &result);
        tokio::pin!(read);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), &mut read)
                .await
                .is_err()
        );
        finish.send(true).unwrap();
        assert_eq!(read.await.unwrap(), "(ok 12)");
        assert_eq!(
            crate::network::exchange(&endpoint, peer, &volatile)
                .await
                .unwrap(),
            "false"
        );
        let history = crate::network::exchange(&endpoint, peer, "(get minds id)")
            .await
            .unwrap();
        assert!(history.contains("result 12"), "{history}");
        assert_eq!(
            crate::network::exchange(&endpoint, peer, &preview)
                .await
                .unwrap(),
            "12"
        );
        let snapshot = crash_snapshot;
        let mut recovery = Store::open(&dir.path().join("recovered")).await.unwrap();
        recovery.save(snapshot).unwrap();
        recovery.infer_until_idle().await.unwrap();
        let history = recovery.eval("(get minds id)").await.unwrap();
        assert_eq!(history.matches(" tool_call ").count(), 1);
        assert!(
            history.contains("tool evaluation interrupted by restart"),
            "{history}"
        );
    };
    tokio::select! {
        result = crate::network::serve(store) => panic!("server exited: {result:?}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(20), client) => result.unwrap(),
    }
}

// r[verify volatile.publication] r[verify volatile.demand] r[verify volatile.alias] r[verify volatile.snapshot]
#[tokio::test]
async fn direct_binding_publishes_before_two_settlements_and_preserves_rebinding() {
    use clave_core::{Sample, SettlingSource};
    use futures::{FutureExt, future::LocalBoxFuture};
    use iroh::{Endpoint, SecretKey, endpoint::presets};
    use std::rc::Rc;
    use tokio::sync::watch;

    struct Output(watch::Receiver<Option<Result<&'static str, &'static str>>>);
    impl SettlingSource for Output {
        fn sample(&self) -> Result<Sample, String> {
            match *self.0.borrow() {
                None => Ok(Sample {
                    value: Value::String("part".into()),
                    volatile: true,
                }),
                Some(Ok(s)) => Ok(Sample {
                    value: Value::String(s.into()),
                    volatile: false,
                }),
                Some(Err(s)) => Err(s.into()),
            }
        }
        fn settled(&self) -> LocalBoxFuture<'static, Result<Value, String>> {
            let mut rx = self.0.clone();
            async move {
                rx.wait_for(Option::is_some)
                    .await
                    .map_err(|e| e.to_string())?
                    .unwrap()
                    .map(|s| Value::String(s.into()))
                    .map_err(str::to_owned)
            }
            .boxed_local()
        }
    }

    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    store.eval("(let id (mind/new \"tool\"))").await.unwrap();
    store.eval(r#"(mind/send id "(+ 2 3)")"#).await.unwrap();
    let queued = store.root().global("minds").unwrap();
    let (first, a) = watch::channel(None);
    let (second, b) = watch::channel(None);
    let (third, c) = watch::channel(None);
    let root = store
        .root()
        .clone()
        .with_binding("queued-minds", queued)
        .unwrap()
        .with_binding("minds", Value::Map(Default::default()))
        .unwrap()
        .with_binding(
            "piece-a",
            Value::Settling("piece-a".into(), Rc::new(Output(a))),
        )
        .unwrap()
        .with_binding(
            "piece-c",
            Value::Settling("piece-c".into(), Rc::new(Output(c))),
        )
        .unwrap()
        .with_binding(
            "piece-b",
            Value::Settling("piece-b".into(), Rc::new(Output(b))),
        )
        .unwrap();
    store.save(root.clone()).unwrap();
    let mut published = store.published();
    let client = async {
        while !path.with_added_extension("key").exists() {
            tokio::task::yield_now().await;
        }
        let key = fs::read(path.with_added_extension("key")).unwrap();
        let peer = SecretKey::from_bytes(&key.try_into().unwrap()).public();
        let endpoint = Endpoint::bind(presets::N0).await.unwrap();
        let original =
            crate::network::exchange(&endpoint, peer, "(let x (string-append piece-a piece-b))");
        let client = async {
            published
                .wait_for(|s| s.global("x").is_some())
                .await
                .unwrap();
            assert_eq!(
                crate::network::exchange(&endpoint, peer, "(peek x)")
                    .await
                    .unwrap(),
                r#""partpart""#
            );
            let alias = crate::network::exchange(&endpoint, peer, "(let alias x)");
            let client = async {
                published
                    .wait_for(|s| s.global("alias").is_some())
                    .await
                    .unwrap();
                first.send_replace(Some(Ok("first")));
                assert_eq!(
                    crate::network::exchange(&endpoint, peer, "(peek alias)")
                        .await
                        .unwrap(),
                    r#""firstpart""#
                );
                assert_eq!(
                    crate::network::exchange(&endpoint, peer, "(cond ((let x 99) x))")
                        .await
                        .unwrap(),
                    "99"
                );
                assert_eq!(
                    crate::network::exchange(&endpoint, peer, "(peek x)")
                        .await
                        .unwrap(),
                    "99"
                );
                second.send_replace(Some(Err("later fault")));
            };
            let (reply, ()) = tokio::join!(alias, client);
            assert!(reply.unwrap_err().contains("later fault"));
        };
        let (reply, ()) = tokio::join!(original, client);
        assert!(reply.unwrap_err().contains("later fault"));
        assert!(
            crate::network::exchange(&endpoint, peer, "alias")
                .await
                .unwrap_err()
                .contains("later fault")
        );
        assert_eq!(
            crate::network::exchange(&endpoint, peer, "x")
                .await
                .unwrap(),
            "99"
        );
        let blocked_write = crate::network::exchange(
            &endpoint,
            peer,
            "(cond ((let entered true) (list x piece-c x (cond ((let after-wait 3) after-wait)))))",
        );
        let concurrent = async {
            published
                .wait_for(|s| s.global("entered").is_some())
                .await
                .unwrap();
            assert_eq!(
                crate::network::exchange(
                    &endpoint,
                    peer,
                    "(cond ((let x 23 unrelated 11 after-wait 8 minds (cond (piece-c queued-minds))) unrelated))"
                )
                .await
                .unwrap(),
                "11"
            );
            third.send_replace(Some(Ok("go")));
        };
        let (completed, ()) = tokio::join!(blocked_write, concurrent);
        assert_eq!(completed.unwrap(), r#"(99 "go" 23 3)"#);
        assert_eq!(
            crate::network::exchange(&endpoint, peer, "(list unrelated after-wait)")
                .await
                .unwrap(),
            "(11 3)"
        );
        published
            .wait_for(|scope| {
                crate::inference::ready_minds(scope).is_some_and(|minds| {
                    minds
                        .get(&scope.global("id").unwrap())
                        .is_some_and(|history| print(history).contains("reason end_turn"))
                })
            })
            .await
            .unwrap();
        let restored = read_snapshot(&path, None, &root).unwrap();
        assert_eq!(
            eval::run(restored.clone(), "x").await.unwrap().1,
            Value::num(23.)
        );
        assert!(
            eval::run(restored, "alias")
                .await
                .err()
                .unwrap()
                .contains("later fault")
        );
    };
    tokio::select! {
        result = crate::network::serve(store) => panic!("server exited: {result:?}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(20), client) => result.unwrap(),
    }
}

// r[verify minds.tool] r[verify volatile.snapshot]
#[tokio::test]
async fn claimed_tool_does_not_start_again_after_process_loss() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    store.eval("(let id (mind/new \"tool\"))").await.unwrap();
    store
        .eval(r#"(mind/send id "(calls \"(cond ((let first-call true) 1))\" \"(cond ((let second-call true) 2))\")")"#)
        .await
        .unwrap();
    let queued = crate::inference::next(&store.root().clone(), |r| store.save(r))
        .await
        .unwrap()
        .unwrap();
    store.save(queued).unwrap();
    let interrupted = crate::inference::next(&store.root().clone(), |claimed| {
        store.save(claimed)?;
        Err("stopped after claim".into())
    })
    .await;
    assert_eq!(interrupted.err().as_deref(), Some("stopped after claim"));
    assert!(
        store
            .eval(r#"(mind/send id "(+ 40 2)")"#)
            .await
            .unwrap()
            .starts_with("(ok ")
    );
    drop(store);

    let mut store = Store::open(&path).await.unwrap();
    store.infer_until_idle().await.unwrap();
    assert!(store.root().global("first-call").is_none());
    assert_eq!(store.eval("second-call").await.unwrap(), "true");
    let history = store.eval("(get minds id)").await.unwrap();
    assert!(!history.contains(" tool_start ") && !history.contains(" tool_result "));
    assert_eq!(history.matches("status ok").count(), 2);
    assert_eq!(history.matches(" tool_completion ").count(), 2, "{history}");
    assert!(history.contains("tool evaluation interrupted by restart"));
    assert!(history.contains("role assistant text \"42\""), "{history}");
}

// r[verify server.poison]
#[tokio::test]
async fn review_poisoned_store_refuses_new_submissions() {
    let dir = tempdir().unwrap();
    let state = dir.path().join("state");
    let (store, _jobs) = Store::open(&state).await.unwrap().driven();
    let previous = fs::read(&state).unwrap();
    store.borrow().health.0.set(true);
    let result = Store::submit(&store, "(cond ((let forbidden true) 42))").await;
    assert!(result.is_err(), "poisoned store accepted a new evaluation");
    assert!(store.borrow().root().global("forbidden").is_none());
    assert_eq!(fs::read(&state).unwrap(), previous);
}

struct Gate(tokio::sync::watch::Receiver<bool>);
impl clave_core::SettlingSource for Gate {
    fn sample(&self) -> Result<clave_core::Sample, String> {
        Ok(clave_core::Sample {
            value: Value::sym("true"),
            volatile: !*self.0.borrow(),
        })
    }
    fn settled(&self) -> futures::future::LocalBoxFuture<'static, Result<Value, String>> {
        use futures::FutureExt;
        let mut gate = self.0.clone();
        async move {
            gate.wait_for(|open| *open)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Value::sym("true"))
        }
        .boxed_local()
    }
}

// r[verify minds.checkpoint-isolation] r[verify minds.stream-volatile]
#[tokio::test]
async fn review_stream_preserves_a_mind_created_by_a_resumed_evaluation() {
    use iroh::{Endpoint, SecretKey, endpoint::presets};
    use tokio::sync::watch;

    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    let (open, gate) = watch::channel(false);
    store
        .save(
            store
                .root()
                .clone()
                .with_binding("gate", Value::Settling("gate".into(), Rc::new(Gate(gate))))
                .unwrap(),
        )
        .unwrap();
    store
        .eval("(let first-id (mind/new \"stream\"))")
        .await
        .unwrap();
    let mut published = store.published();
    let client = async {
        while !path.with_added_extension("key").exists() {
            tokio::task::yield_now().await;
        }
        let key = fs::read(path.with_added_extension("key")).unwrap();
        let peer = SecretKey::from_bytes(&key.try_into().unwrap()).public();
        let endpoint = Endpoint::bind(presets::N0).await.unwrap();
        crate::network::exchange(&endpoint, peer, r#"(cond ((let other-id (cond (gate (mind/new "echo"))) conflict (cond (gate (mind/send first-id "conflict")))) (mind/send first-id "one two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen sixteen seventeen eighteen nineteen twenty")))"#).await.unwrap();
        published
            .wait_for(|root| {
                root.global("minds")
                    .is_some_and(|v| print(&v).contains("(volatile)"))
            })
            .await
            .unwrap();
        let history = "(first (rest (get minds first-id)))";
        let count = crate::network::exchange(&endpoint, peer, &format!("(length {history})"))
            .await
            .unwrap();
        assert_eq!(count, "4");
        let event = format!("(first (rest (get {history} 3)))");
        let payload = format!("(first (rest (get {event} 3)))");
        let parts = format!("(first (rest (get {payload} 'parts)))");
        let read = format!("(get {parts} '(text 0))");
        let partial = crate::network::exchange(&endpoint, peer, &format!("(peek {read})"))
            .await
            .unwrap();
        assert!(
            partial.starts_with("(ok \"one ") && !partial.contains("twenty"),
            "{partial}"
        );
        let ordinary = crate::network::exchange(&endpoint, peer, &read);
        tokio::pin!(ordinary);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(30), &mut ordinary)
                .await
                .is_err()
        );
        assert_eq!(
            crate::network::exchange(&endpoint, peer, "(+ 20 22)")
                .await
                .unwrap(),
            "42"
        );
        open.send_replace(true);
        // Watch receivers may coalesce publications. Interrupted and completed history entries
        // persist even if the replacement stream finishes before this receiver polls again.
        published
            .wait_for(|root| {
                crate::inference::ready_minds(root).is_some_and(|minds| {
                    let history = print(&minds[&root.global("first-id").unwrap()]);
                    minds.len() == 2
                        && history.contains("status interrupted")
                        && history.contains("reason end_turn")
                })
            })
            .await
            .unwrap();
        let settled = ordinary.await.unwrap();
        assert!(
            settled.starts_with("(ok \"one ") && !settled.contains("twenty"),
            "{settled}"
        );
        let reply = crate::network::exchange(&endpoint, peer, "(get minds other-id)")
            .await
            .unwrap();
        assert!(
            reply.starts_with("(ok "),
            "concurrent mind disappeared: {reply}"
        );
        let accepted = crate::network::exchange(&endpoint, peer, "conflict")
            .await
            .unwrap();
        assert!(accepted.starts_with("(ok "), "{accepted}");
        let root = published.borrow().clone();
        let restored = read_snapshot(&path, None, &root).unwrap();
        let minds = crate::inference::ready_minds(&restored).unwrap();
        assert!(minds.contains_key(&restored.global("other-id").unwrap()));
        let history = print(&minds[&restored.global("first-id").unwrap()]);
        assert!(history.contains("reason end_turn"));
        assert!(history.contains("role assistant text \"conflict\""));
        assert!(history.contains("status interrupted"));
    };
    tokio::select! {
        r = crate::network::serve(store) => panic!("unexpected server exit: {r:?}"),
        r = tokio::time::timeout(std::time::Duration::from_secs(12), client) => r.unwrap(),
    }
}

// r[verify minds.history-authority] r[verify minds.checkpoint-isolation]
#[tokio::test]
async fn client_deletes_streaming_mind_and_new_work_completes() {
    use iroh::{Endpoint, SecretKey, endpoint::presets};
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    store
        .eval("(let target (mind/new \"stream\") survivor (mind/new))")
        .await
        .unwrap();
    let mut published = store.published();
    let client = async {
        while !path.with_added_extension("key").exists() {
            tokio::task::yield_now().await;
        }
        let key = fs::read(path.with_added_extension("key")).unwrap();
        let peer = SecretKey::from_bytes(&key.try_into().unwrap()).public();
        let endpoint = Endpoint::bind(presets::N0).await.unwrap();
        let long = "word ".repeat(200);
        crate::network::exchange(&endpoint, peer, &format!("(mind/send target \"{long}\")"))
            .await
            .unwrap();
        published
            .wait_for(|s| {
                s.global("minds")
                    .is_some_and(|m| print(&m).contains("(volatile)"))
            })
            .await
            .unwrap();
        crate::network::exchange(&endpoint, peer, "(cond ((let saved minds) (cond ((let minds (del saved target)) (mind/send survivor \"after edit\")))))").await.unwrap();
        published
            .wait_for(|s| {
                s.global("minds")
                    .is_some_and(|m| print(&m).contains("reason end_turn"))
            })
            .await
            .unwrap();
        assert_eq!(
            crate::network::exchange(&endpoint, peer, "(keys minds)")
                .await
                .unwrap(),
            format!(
                "({})",
                print(&published.borrow().global("survivor").unwrap())
            )
        );
        let history = crate::network::exchange(&endpoint, peer, "(get minds survivor)")
            .await
            .unwrap();
        assert!(history.contains("role assistant text \"after edit\""));
    };
    tokio::select! {
        r = crate::network::serve(store) => panic!("unexpected server exit: {r:?}"),
        r = tokio::time::timeout(std::time::Duration::from_secs(12), client) => r.unwrap(),
    }
}

// r[verify server.poison]
#[tokio::test]
async fn resumed_write_with_uncertain_directory_sync_stops_the_server() {
    use iroh::{Endpoint, SecretKey, endpoint::presets};
    use tokio::sync::watch;

    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    let (open, gate) = watch::channel(false);
    let root = store
        .root()
        .clone()
        .with_binding("gate", Value::Settling("gate".into(), Rc::new(Gate(gate))))
        .unwrap();
    store.save(root.clone()).unwrap();
    // Fail exactly the first directory sync after the detached continuation is allowed to resume.
    thread_local! { static FAIL_SYNC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
    store.sync_directory = |dir| {
        if FAIL_SYNC.replace(false) {
            Err(io::Error::other("injected directory sync failure"))
        } else {
            dir.sync_all()
        }
    };
    let client = async {
        while !path.with_added_extension("key").exists() {
            tokio::task::yield_now().await;
        }
        let key = fs::read(path.with_added_extension("key")).unwrap();
        let peer = SecretKey::from_bytes(&key.try_into().unwrap()).public();
        let endpoint = Endpoint::bind(presets::N0).await.unwrap();
        let r = crate::network::exchange(
            &endpoint,
            peer,
            "(cond ((let pending (cond (gate (cond ((let resumed 1) resumed))))) 42))",
        )
        .await
        .unwrap();
        assert_eq!(r, "42");
        FAIL_SYNC.set(true);
        open.send_replace(true);
    };
    let (_, result) = tokio::join!(
        client,
        tokio::time::timeout(
            std::time::Duration::from_secs(4),
            crate::network::serve(store)
        )
    );
    assert!(
        result
            .expect("poisoned server continued serving")
            .unwrap_err()
            .contains("durability uncertain")
    );
    let saved = read_snapshot(&path, None, &root)
        .unwrap()
        .write_state()
        .unwrap();
    assert!(
        saved.contains("'resumed"),
        "failed sync follows successful primary replacement"
    );
}

// r[verify minds.tool-lifecycle]
#[tokio::test]
async fn legacy_wait_claim_is_interrupted_and_next_split_call_runs() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    store.eval(r#"(let minds '{"legacy01" (
        ("config01" "2026-01-01T00:00:00Z" configure {model "tool" provider "test" thinking_level none})
        ("user0001" "2026-01-01T00:00:01Z" statement {role user text "run"})
        ("call0001" "2026-01-01T00:00:02Z" tool_call {request_id "request1" tool "clave" source "(cond ((let replayed true) 1))"})
        ("call0002" "2026-01-01T00:00:02Z" tool_call {request_id "request1" tool "clave" source "(cond ((let resumed true) 2))"})
        ("finish01" "2026-01-01T00:00:03Z" finish {request_id "request1" reason tool_use})
        ("claimed1" "2026-01-01T00:00:04Z" tool_wait {call_id "call0001"})
        ("follow01" "2026-01-01T00:00:05Z" statement {role user text "(+ 60 3)"}))})"#).await.unwrap();
    drop(store);
    let mut store = Store::open(&path).await.unwrap();
    store.infer_until_idle().await.unwrap();
    assert!(store.root().global("replayed").is_none());
    assert_eq!(store.eval("resumed").await.unwrap(), "true");
    let history = store.eval(r#"(get minds "legacy01")"#).await.unwrap();
    assert!(history.contains("tool evaluation interrupted by restart"));
    assert!(history.contains("reason end_turn"));
    assert!(history.contains("role assistant text \"63\""));
}

// r[verify minds.tool-deadline]
#[tokio::test]
async fn tool_deadline_ends_a_cpu_loop_and_dispatches_the_next_call() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state")).await.unwrap();
    store
        .eval("(let spin (fn () (spin)) id (mind/new \"tool\"))")
        .await
        .unwrap();
    let batch = r#"(calls "(cond ((let uncommitted 1) (spin)))" "(+ 1 2)")"#;
    store
        .eval(&format!(
            "(mind/send id {})",
            print(&Value::String(batch.into()))
        ))
        .await
        .unwrap();
    crate::inference::TEST_TOOL_BUDGET
        .scope(
            std::time::Duration::from_millis(75),
            store.infer_until_idle(),
        )
        .await
        .unwrap();
    let history = store.eval("(get minds id)").await.unwrap();
    assert!(history.contains("tool evaluation timed out"), "{history}");
    assert!(history.contains("result 3"), "{history}");
    assert!(store.eval("uncommitted").await.is_err());
}

// r[verify minds.tool-deadline]
#[tokio::test]
async fn tool_deadline_preserves_a_published_job_after_timing_out() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state")).await.unwrap();
    store.eval("(let id (mind/new \"tool\"))").await.unwrap();
    store
        .eval(r#"(mind/send id "(cond ((let saved job) saved))")"#)
        .await
        .unwrap();
    let publisher = eval::Publisher::new(Value::num(4.0));
    store
        .save(
            store
                .root()
                .clone()
                .with_binding("job", publisher.value())
                .unwrap(),
        )
        .unwrap();
    crate::inference::TEST_TOOL_BUDGET
        .scope(
            std::time::Duration::from_millis(75),
            store.infer_until_idle(),
        )
        .await
        .unwrap();
    let history = store.eval("(get minds id)").await.unwrap();
    assert!(history.contains("tool evaluation timed out"), "{history}");
    assert_eq!(store.eval("(peek saved)").await.unwrap(), "4");
    publisher.finish(Value::num(5.0));
    assert_eq!(store.eval("saved").await.unwrap(), "5");
    assert_eq!(store.eval("(get minds id)").await.unwrap(), history);
}

// r[verify minds.tool-deadline]
#[tokio::test]
async fn driven_timeout_stops_the_tool_body_but_keeps_bound_jobs() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("state")).await.unwrap();
    store.eval("(let id (mind/new \"tool\"))").await.unwrap();
    store.eval(r#"(mind/send id "(cond ((let saved (+ job 1)) (cond (job (cond ((let leaked 42) leaked))))))")"#).await.unwrap();
    let publisher = eval::Publisher::new(Value::num(4.0));
    store
        .save(
            store
                .root()
                .clone()
                .with_binding("job", publisher.value())
                .unwrap(),
        )
        .unwrap();
    let (store, mut jobs) = store.driven();
    crate::inference::TEST_TOOL_BUDGET
        .scope(std::time::Duration::from_millis(75), async {
            loop {
                let root = store.borrow().root().clone();
                let Some(next) =
                    crate::inference::next(&root, |root| store.borrow_mut().save(root))
                        .await
                        .unwrap()
                else {
                    break;
                };
                store.borrow_mut().save(next).unwrap();
            }
        })
        .await;
    publisher.finish(Value::num(5.0));
    while let Ok(job) = jobs.try_recv() {
        job.await;
    }
    let mut store = std::rc::Rc::try_unwrap(store).ok().unwrap().into_inner();
    assert_eq!(store.eval("saved").await.unwrap(), "6");
    assert!(store.eval("leaked").await.is_err());
    assert!(
        store
            .eval("(get minds id)")
            .await
            .unwrap()
            .contains("tool evaluation timed out")
    );
}

// r[verify server.revisions]
#[tokio::test]
async fn journal_reconstructs_each_scope_across_epoch_rollovers_and_rejected_writes() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    let host = store.root().clone();
    let mut expected = vec![host.write_state().unwrap()];
    for form in [
        "(let maker (fn (x) (fn () x)))",
        "(let f (maker 42) token (gensym \"test\"))",
        "(let alias f other (maker 42))",
        "(let key token)",
    ] {
        store.eval(form).await.unwrap();
        expected.push(store.root().write_state().unwrap());
    }
    for i in 0..130 {
        let next = store
            .root()
            .clone()
            .with_binding("text", Value::String(format!("{}-{i}", "中".repeat(600))))
            .unwrap();
        if i == 70 {
            let bad = next
                .clone()
                .with_binding("invalid", Value::sym("\0invalid"))
                .unwrap();
            assert!(
                store
                    .save(bad)
                    .unwrap_err()
                    .contains("invalid generated symbol")
            );
            assert_eq!(
                read_snapshot(&path, None, &host)
                    .unwrap()
                    .write_state()
                    .unwrap(),
                *expected.last().unwrap()
            );
        }
        store.save(next).unwrap();
        expected.push(store.root().write_state().unwrap());
    }
    drop(store);
    for (revision, text) in expected.iter().enumerate().rev() {
        let restored = read_snapshot(&path, Some(revision as u64), &host).unwrap();
        assert_eq!(
            &restored.write_state().unwrap(),
            text,
            "revision {revision}"
        );
    }
    let latest = read_snapshot(&path, None, &host).unwrap();
    assert_eq!(
        print(
            &eval::run(
                latest,
                "(list (alias) (= alias f) (= other f) (= key token))"
            )
            .await
            .unwrap()
            .1
        ),
        "(42 true false true)"
    );
}

// r[verify server.revisions] r[verify volatile.snapshot]
#[tokio::test]
async fn journal_keeps_pending_observations_across_failure_and_discards_detached_ones() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("state");
    let mut store = Store::open(&path).await.unwrap();
    let host = store.root().clone();
    let job = eval::Publisher::new(Value::num(1.));
    store
        .save(host.clone().with_binding("x", job.value()).unwrap())
        .unwrap();
    let bad = store
        .root()
        .clone()
        .with_binding("bad", Value::sym("\0invalid"))
        .unwrap();
    assert!(store.save(bad).is_err());
    job.finish(Value::num(5.));
    store.checkpoint().unwrap();
    assert_eq!(
        read_snapshot(&path, Some(2), &host).unwrap().global("x"),
        Some(Value::num(5.))
    );
    let detached = eval::Publisher::new(Value::num(0.));
    store
        .save(host.clone().with_binding("x", detached.value()).unwrap())
        .unwrap();
    store.save(host.clone()).unwrap();
    detached.finish(Value::num(10.));
    store.checkpoint().unwrap();
    assert!(
        read_snapshot(&path, Some(5), &host)
            .err()
            .unwrap()
            .contains("unknown")
    );
}

// r[verify minds.model-ratchet]
#[tokio::test]
async fn tool_and_halt_hook_cannot_restore_a_pre_downgrade_history_after_restart() {
    let dir = tempdir().unwrap();
    let path = dir.path().join("rank.redb");
    let mut store = Store::open(&path).await.unwrap();
    store
        .eval(r#"(let me (mind/new "gpt-4.1-mini-2025-04-14" "oai"))"#)
        .await
        .unwrap();
    store
        .eval("(let archived (get-or minds me ()))")
        .await
        .unwrap();
    assert_eq!(
        store
            .eval("(mind/set-model me 'test 'tool 'none)")
            .await
            .unwrap(),
        "(ok ())"
    );
    drop(store);

    let mut store = Store::open(&path).await.unwrap();
    store
        .eval("(let on-halt (fn (id) (mind/replace-history id archived)))")
        .await
        .unwrap();
    store
        .eval(r#"(mind/send me "(mind/replace-history me archived)")"#)
        .await
        .unwrap();
    store.infer_until_idle().await.unwrap();
    let history = store.eval("(get-or minds me ())").await.unwrap();
    assert!(
        history.contains("status error") && history.contains("halt_error"),
        "{history}"
    );
    assert_eq!(history.matches(" configure ").count(), 2);
    assert!(
        history.contains("model rank exceeds mind authority"),
        "{history}"
    );
    assert_eq!(
        store
            .eval("(mind/set-model me 'oai 'gpt-4.1-mini-2025-04-14 'none)")
            .await
            .unwrap(),
        "(ok ())"
    );
}

// r[verify minds.model-ratchet]
#[tokio::test]
async fn detached_history_edit_is_checked_before_publication() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("rank.redb")).await.unwrap();
    let (open, gate) = tokio::sync::watch::channel(false);
    store
        .save(
            store
                .root()
                .clone()
                .with_binding("gate", Value::Settling("gate".into(), Rc::new(Gate(gate))))
                .unwrap(),
        )
        .unwrap();
    store
        .eval(r#"(let me (mind/new "gpt-4.1-mini-2025-04-14" "oai"))"#)
        .await
        .unwrap();
    store
        .eval("(let archived (get-or minds me ()))")
        .await
        .unwrap();
    store
        .eval("(mind/set-model me 'test 'tool 'none)")
        .await
        .unwrap();
    store.eval(r#"(mind/send me "(cond ((let pending (cond (gate (mind/replace-history me archived)))) 42))")"#).await.unwrap();
    let (shared, mut jobs) = store.driven();
    loop {
        let root = shared.borrow().root().clone();
        let Some(next) = crate::inference::next(&root, |next| shared.borrow_mut().save(next))
            .await
            .unwrap()
        else {
            break;
        };
        shared.borrow_mut().save(next).unwrap();
    }
    let before = shared.borrow().root().global("minds").unwrap();
    open.send_replace(true);
    while let Ok(job) = jobs.try_recv() {
        job.await;
    }
    let result = match Store::submit(&shared, "pending").await {
        Ok(value) => eval::settle(value).await.unwrap_err(),
        Err(reason) => reason,
    };
    assert!(
        result.contains("model rank exceeds") || result.contains("history replaced"),
        "{result}"
    );
    assert_eq!(shared.borrow().root().global("minds").unwrap(), before);
}

// r[verify minds.model-ratchet]
#[tokio::test]
async fn automatic_hook_entrypoints_are_only_replaceable_by_the_human() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(&dir.path().join("hooks.redb")).await.unwrap();
    store.eval(r#"(let me (mind/new "tool"))"#).await.unwrap();
    let halt = store.root().global("on-halt").unwrap();
    let startup = store.root().global("mind/on-startup").unwrap();
    let commands = r#"(calls "(let on-halt (fn (id) id))" "(let mind/on-startup (fn (id) id))")"#;
    store
        .eval(&format!(
            "(mind/send me {})",
            print(&Value::String(commands.into()))
        ))
        .await
        .unwrap();
    store.infer_until_idle().await.unwrap();
    let history = store.eval("(get-or minds me ())").await.unwrap();
    assert_eq!(history.matches("status error").count(), 2, "{history}");
    assert_eq!(store.root().global("on-halt").as_ref(), Some(&halt));
    assert_eq!(
        store.root().global("mind/on-startup").as_ref(),
        Some(&startup)
    );
    store.eval("(let on-halt (fn (id) id))").await.unwrap();
    assert_ne!(store.root().global("on-halt").as_ref(), Some(&halt));
}
