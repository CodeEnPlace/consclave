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
