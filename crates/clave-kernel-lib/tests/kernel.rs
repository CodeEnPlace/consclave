use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

// r[verify server.session]
// r[verify locks.entries]
// r[verify locks.owner]
#[tokio::test(flavor = "current_thread")]
async fn network_bindings_survive_restart_and_locks_follow_copies() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let alice = Endpoint::bind(presets::N0).await.unwrap();
            let bob = Endpoint::bind(presets::N0).await.unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, dir.path()).await.unwrap();
            let a = wire::connect(&alice, kernel.addr()).await.unwrap();
            let b = wire::connect(&bob, kernel.addr()).await.unwrap();
            wire::once(&a, Op::Eval, b"(do (let m {a 1 b 2}) (lock m a))")
                .await
                .unwrap();
            wire::once(&b, Op::Eval, b"(let n (set m 'b 3))")
                .await
                .unwrap();
            assert!(
                wire::once(&b, Op::Eval, b"(let n (set n 'a 4))")
                    .await
                    .is_err()
            );
            for source in [
                "(set-deep m '(a) 9)",
                "(set-deep m '() {})",
                "(set-deep (list m) '() '())",
                "(set (list m) 0 {})",
            ] {
                assert!(
                    wire::once(&b, Op::Query, source.as_bytes()).await.is_err(),
                    "{source}"
                );
            }
            assert_eq!(
                wire::once(&a, Op::Query, b"(get (set-deep m '(a) 9) 'a)")
                    .await
                    .unwrap(),
                b"9"
            );
            assert_eq!(
                wire::once(&a, Op::Query, b"(set-deep m '() {})")
                    .await
                    .unwrap(),
                b"{}"
            );
            assert_eq!(wire::once(&a, Op::Eval, b"(get n 'b)").await.unwrap(), b"3");
            assert_eq!(
                wire::once(&b, Op::Query, b"(clave/locked-by n b)")
                    .await
                    .unwrap(),
                b"false"
            );
            assert_eq!(
                wire::once(&b, Op::Query, b"(clave/locked-by m a deeper)")
                    .await
                    .unwrap(),
                format!(r#""{}""#, alice.id()).as_bytes()
            );
            assert!(
                wire::once(&b, Op::Query, b"(clave/locked-by n b deeper)")
                    .await
                    .is_err()
            );
            kernel.shutdown().await.unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let b = wire::connect(&bob, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&b, Op::Eval, b"(clave/locked-by n a)")
                    .await
                    .unwrap(),
                format!("\"{}\"", alice.id()).as_bytes()
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify writer.closures]
// r[verify writer.source]
// r[verify snapshot.values]
// r[verify wire.plain]
#[tokio::test(flavor = "current_thread")]
async fn ordinary_do_archives_restore_wrappers_and_authority() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("state.clave"),
                "(do (let answer (list 42)))",
            )
            .unwrap();
            let admin = Endpoint::bind(presets::N0).await.unwrap();
            let owner = Endpoint::bind(presets::N0).await.unwrap();
            let stranger = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let a = wire::connect(&owner, kernel.addr()).await.unwrap();
            let b = wire::connect(&stranger, kernel.addr()).await.unwrap();
            let registry = format!(r#"(let clave/admin-keys '("{}"))"#, admin.id());
            wire::once(&a, Op::Eval, registry.as_bytes()).await.unwrap();
            assert_eq!(wire::once(&a, Op::Eval, b"answer").await.unwrap(), b"(42)");
            wire::once(
                &a,
                Op::Eval,
                b"(do (let f (fn (x y (z 5)) (+ x y z)) g (f 2) m {a 1}) (lock m a))",
            )
            .await
            .unwrap();
            assert!(wire::once(&b, Op::Eval, b"(let m {a 7})").await.is_err());
            assert_eq!(
                wire::once(&b, Op::Eval, b"(do (let shared f) shared)")
                    .await
                    .unwrap(),
                b"(proc (x y (z 5)) (+ x y z))"
            );
            assert!(wire::once(&b, Op::Eval, b"(let leaked +)").await.is_err());
            assert!(wire::once(&a, Op::Eval, b"leaked").await.is_err());
            wire::once(&a, Op::Eval, b"(let m {a 7})").await.unwrap();
            assert!(wire::once(&b, Op::Eval, b"(let m {a 9})").await.is_err());
            kernel.shutdown().await.unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let a = wire::connect(&admin, kernel.addr()).await.unwrap();
            assert_eq!(wire::once(&a, Op::Eval, b"(g 3)").await.unwrap(), b"10");
            assert_eq!(wire::once(&a, Op::Eval, b"(g 3 0)").await.unwrap(), b"5");
            wire::once(&a, Op::Eval, b"(unlock m a)").await.unwrap();
            let b = wire::connect(&stranger, kernel.addr()).await.unwrap();
            wire::once(&b, Op::Eval, b"(let m {a 9})").await.unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify locks.admin]
// r[verify eval.transaction]
#[tokio::test(flavor = "current_thread")]
async fn registry_membership_governs_lock_overrides_across_restart() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let bootstrap = Endpoint::bind(presets::N0).await.unwrap();
            let owner = Endpoint::bind(presets::N0).await.unwrap();
            let delegate = Endpoint::bind(presets::N0).await.unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, dir.path()).await.unwrap();
            let admin = wire::connect(&bootstrap, kernel.addr()).await.unwrap();
            let writer = wire::connect(&owner, kernel.addr()).await.unwrap();
            let candidate = wire::connect(&delegate, kernel.addr()).await.unwrap();

            wire::once(
                &writer,
                Op::Eval,
                b"(do (let box {count 1}) (lock box count))",
            )
            .await
            .unwrap();
            let replace = b"(let box {count 2})";
            let locked = format!("key locked by {}", owner.id());
            assert_eq!(
                wire::once(&candidate, Op::Eval, replace).await.unwrap_err(),
                locked
            );

            let duplicate = format!(r#"(let clave/admin-keys '("{0}" "{0}"))"#, bootstrap.id());
            let mixed_case = format!(
                r#"(let clave/admin-keys '("{}" "{}"))"#,
                bootstrap.id(),
                bootstrap.id().to_string().to_uppercase()
            );
            for invalid in [
                "(let clave/admin-keys 1)",
                r#"(let clave/admin-keys '("invalid"))"#,
                &duplicate,
                &mixed_case,
            ] {
                assert!(
                    wire::once(&admin, Op::Eval, invalid.as_bytes())
                        .await
                        .is_err(),
                    "{invalid}"
                );
            }
            let both = format!(
                r#"(let clave/admin-keys '("{}" "{}"))"#,
                bootstrap.id(),
                delegate.id()
            );
            let only_delegate = format!(r#"(let clave/admin-keys '("{}"))"#, delegate.id());
            wire::once(&admin, Op::Eval, both.as_bytes()).await.unwrap();
            wire::once(&candidate, Op::Eval, replace).await.unwrap();
            wire::once(&candidate, Op::Eval, only_delegate.as_bytes())
                .await
                .unwrap();
            assert_eq!(
                wire::once(&admin, Op::Query, b"(clave/locked-by clave/admin-keys)")
                    .await
                    .unwrap(),
                format!(r#""{}""#, bootstrap.id()).as_bytes()
            );
            for conn in [&admin, &writer] {
                assert!(wire::once(conn, Op::Eval, both.as_bytes()).await.is_err());
            }
            assert_eq!(
                wire::once(&admin, Op::Eval, b"(let box {count 3})")
                    .await
                    .unwrap_err(),
                locked
            );
            assert!(
                wire::once(&candidate, Op::Eval, b"(unlock clave/admin-keys)")
                    .await
                    .is_err()
            );
            assert!(
                wire::once(&candidate, Op::Eval, duplicate.as_bytes())
                    .await
                    .is_err()
            );
            kernel.shutdown().await.unwrap();

            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let admin = wire::connect(&bootstrap, kernel.addr()).await.unwrap();
            let candidate = wire::connect(&delegate, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&candidate, Op::Query, b"clave/admin-keys")
                    .await
                    .unwrap(),
                format!(r#"("{}")"#, delegate.id()).into_bytes()
            );
            assert!(wire::once(&admin, Op::Eval, both.as_bytes()).await.is_err());
            wire::once(&candidate, Op::Eval, b"(let box {count 4})")
                .await
                .unwrap();
            assert_eq!(
                wire::once(
                    &candidate,
                    Op::Eval,
                    b"(do (let clave/admin-keys '()) (let box {count 5}))"
                )
                .await
                .unwrap_err(),
                locked
            );
            assert_eq!(
                wire::once(&candidate, Op::Query, b"(get box 'count)")
                    .await
                    .unwrap(),
                b"4"
            );
            wire::once(&candidate, Op::Eval, b"(let clave/admin-keys '())")
                .await
                .unwrap();
            assert!(
                wire::once(&candidate, Op::Eval, both.as_bytes())
                    .await
                    .is_err()
            );
            assert_eq!(
                wire::once(&candidate, Op::Eval, b"(unlock box count)")
                    .await
                    .unwrap_err(),
                locked
            );
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify server.recovery]
#[tokio::test(flavor = "current_thread")]
async fn invalid_admin_registry_in_archive_rejects_startup() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let old = format!(
                r#"(do (let clave/admin-keys '("{}" "broken")))"#,
                server.id()
            );
            let state = dir.path().join("state.clave");
            std::fs::write(&state, &old).unwrap();
            let error = Kernel::start(server, dir.path())
                .await
                .err()
                .expect("invalid registry must reject startup");
            assert!(error.contains("clave/admin-keys"), "{error}");
            assert_eq!(std::fs::read_to_string(state).unwrap(), old);
        })
        .await;
}

// r[verify kernel.initial]
// r[verify primitive.fresh-id]
// r[verify primitive.number]
// r[verify primitive.list]
// r[verify primitive.list-access]
// r[verify primitive.collection]
// r[verify primitive.serialization]
// r[verify builtin.logic]
#[tokio::test(flavor = "current_thread")]
async fn new_root_supplies_arithmetic_collections_and_source_primitives() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            for (source, expected) in [
                (
                    "(list (= (+) 0) (*) (- 3) (- 9 2 1) (< 2 3) (= 2 3))",
                    "(true 1 -3 6 true false)",
                ),
                (
                    "(list (get (cons 7 '()) 0) (rest '(1 2)) (rest '()))",
                    "(7 (2) ())",
                ),
                (
                    "(list (keys (set {b 2} 'a 1)) (get {a 1} 'a))",
                    "((a b) 1)",
                ),
                ("(list (get {a false} 'a 17) (get {} 'a 17))", "(false 17)"),
                ("(list (get {} 'x) (get '(a b) -3) (get '(a b) 2))", "(() () ())"),
                ("(list (len '()) (len {a 1 b 2}) (len '(7 8)))", "(0 2 2)"),
                ("(get-deep '{(a b) (c d)} '((a b) -1))", "d"),
                ("(get-deep {} '(missing nested))", "()"),
                ("(list (get-deep {a ()} '(a) 9) (get-deep {a false} '(a) 9))", "(() false)"),
                ("(get-deep {} '(missing nested) 'fallback)", "fallback"),
                ("(get-deep 'x '())", "x"),
                ("(set-deep '{(a b) (c d)} '((a b) -1) 3)", "{(a b) (c 3)}"),
                ("(set-deep {a {}} '(a b) 2)", "{a {b 2}}"),
                ("(set-deep '(a) '() 3)", "3"),
                ("(read (print '(missing 1)))", "(missing 1)"),
                ("(list (get '(a b) 0) (get '(a b) -2) (get (append '(a) 'b) -1) (get '() -1 false) (set '(a b) -1 'c))", "(a a b false (a c))"),
            ] {
                assert_eq!(
                    wire::once(&conn, Op::Query, source.as_bytes())
                        .await
                        .unwrap(),
                    expected.as_bytes()
                );
            }
            let bytes = wire::once(&conn, Op::Eval, b"(fresh-id)").await.unwrap();
            let id = std::str::from_utf8(&bytes).unwrap().trim_matches('"');
            assert_eq!(id.len(), 8);
            assert!(id.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()));
            assert!(wire::once(&conn, Op::Query, b"(fresh-id)").await.is_err());
            for invalid in [
                "(+ 1 'a)",
                "(get {} 'a 'b 'extra)",
                "(get-deep {a ()} '(a b))",
                "(set-deep {} '(missing nested) 1)",
                "(get-deep {} 'not-a-path)",
                "(set '(a b) 2 'x)",
                "(get '(a b) 0.5)",
                "(= 1)",
                "(< 1)",
                "(read \"1 2\")",
            ] {
                assert!(
                    wire::once(&conn, Op::Query, invalid.as_bytes())
                        .await
                        .is_err(),
                    "{invalid}"
                );
            }
            kernel.shutdown().await.unwrap();
        })
        .await;
}

// r[verify server.session]
// r[verify server.durability]
// r[verify server.retention]
// r[verify writer.identity]
#[tokio::test(flavor = "current_thread")]
async fn exclusive_writer_preserves_structural_procedures_and_the_hourly_copy() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            assert!(
                Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                    .await
                    .is_err()
            );
            wire::once(
                &conn,
                Op::Eval,
                b"(do (let f (fn (x) x) a f g (fn (x) x) use-op ((fn (op) (fn (x) (op x 1))) +)) true)",
            )
            .await
            .unwrap();
            kernel.shutdown().await.unwrap();
            let backup = std::fs::read_dir(dir.path().join("hourly"))
                .unwrap()
                .next()
                .unwrap()
                .unwrap();
            assert!(backup.path().is_file());
            let saved = std::fs::read_to_string(backup.path()).unwrap();
            assert!(saved.starts_with("(do"));
            clave_kernel_lib::snapshot::load(&saved).unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            assert_eq!(
                wire::once(&conn, Op::Query, b"(list (= f a) (= f g) (< f g) (use-op 41))")
                    .await
                    .unwrap(),
                b"(true true false 42)"
            );
            kernel.shutdown().await.unwrap();
            assert_eq!(std::fs::read_to_string(backup.path()).unwrap(), saved);
        })
        .await;
}

// r[verify server.identity]
#[test]
fn endpoint_identity_survives_reopen_and_rejects_malformed_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("identity.key");
    let id = clave_kernel_lib::key(&path).unwrap().public();
    assert_eq!(clave_kernel_lib::key(&path).unwrap().public(), id);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            clave_kernel_lib::key(&path).unwrap_err().kind(),
            std::io::ErrorKind::PermissionDenied
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    std::fs::write(&path, [0; 31]).unwrap();
    assert!(clave_kernel_lib::key(&path).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), [0; 31]);
}

// r[verify server.durability]
// r[verify server.retention]
#[tokio::test(flavor = "current_thread")]
async fn a_failed_checkpoint_preserves_the_last_dump_and_retries() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let current = dir.path().join("state.clave");
            let backups = dir.path().join("hourly");
            let original = "(do (let prior 9))";
            std::fs::write(&current, original).unwrap();
            std::fs::write(&backups, "blocks directory creation").unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            wire::once(&conn, Op::Eval, b"(let later 10)")
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(2400)).await;
            assert_eq!(std::fs::read_to_string(&current).unwrap(), original);
            assert_eq!(wire::once(&conn, Op::Query, b"later").await.unwrap(), b"10");
            std::fs::remove_file(backups).unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(8), async {
                while !std::fs::read_to_string(&current).unwrap().contains("later") {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap();
            kernel.shutdown().await.unwrap();
        })
        .await;
}
