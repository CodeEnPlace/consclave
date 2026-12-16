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
        assert!(!store.is_poisoned());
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
        let mut store = Store::open(&primary).await.unwrap();
        File::open(&primary)
            .unwrap()
            .set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        store.eval("(let x 2)").await.unwrap();
        store.eval("(let x 3)").await.unwrap();
        drop(store);
        let backups = snapshots::candidates(&primary).unwrap();
        assert_eq!(backups.len(), 2);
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

// r[verify minds.tool]
#[test]
fn interrupted_batch_resumes_at_first_uncommitted_call() {
    block_on(async {
        let dir = tempdir().unwrap();
        let state = dir.path().join("state");
        let mut store = Store::open(&state).await.unwrap();
        store
            .eval("(let x 0 id (mind/new \"tool\"))")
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
        assert!(!history.contains(" tool_result "));
        assert!(store.eval("(let minds {})").await.is_err());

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
                .matches(" tool_result ")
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
        assert_eq!(history.matches(" tool_result ").count(), 6);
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

// r[verify observation.history] r[verify peek.observation]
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
        finish.send(true).unwrap();
        let history = crate::network::exchange(&endpoint, peer, "(get minds id)")
            .await
            .unwrap();
        assert!(history.contains("output \"12\""), "{history}");
        assert_eq!(
            crate::network::exchange(&endpoint, peer, &preview)
                .await
                .unwrap(),
            "12"
        );
    };
    tokio::select! {
        result = crate::network::serve(store) => panic!("server exited: {result:?}"),
        result = tokio::time::timeout(std::time::Duration::from_secs(20), client) => result.unwrap(),
    }
}
