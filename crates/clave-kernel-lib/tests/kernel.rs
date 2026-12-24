use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

#[tokio::test(flavor = "current_thread")]
async fn network_bindings_survive_restart_and_locks_follow_copies() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let alice = Endpoint::bind(presets::N0).await.unwrap();
            let bob = Endpoint::bind(presets::N0).await.unwrap();
            let server = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(server, dir.path(), None).await.unwrap();
            let a = wire::connect(&alice, kernel.addr()).await.unwrap();
            let b = wire::connect(&bob, kernel.addr()).await.unwrap();
            wire::once(&a, Op::Eval, b"(begin (let m {a 1 b 2}) (lock m a))")
                .await
                .unwrap();
            wire::once(&b, Op::Eval, b"(let n (assoc m 'b 3))")
                .await
                .unwrap();
            assert!(
                wire::once(&b, Op::Eval, b"(let n (assoc n 'a 4))")
                    .await
                    .is_err()
            );
            assert_eq!(wire::once(&a, Op::Eval, b"(get n 'b)").await.unwrap(), b"3");
            kernel.shutdown().await.unwrap();
            let kernel =
                Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path(), None)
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

#[tokio::test(flavor = "current_thread")]
async fn forward_references_load_and_new_snapshots_restore_wrappers_and_authority() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(
                dir.path().join("state.clave"),
                "(restore-value ((map '+ + 'answer (ref 1)) (list 42)) (ref 0))",
            )
            .unwrap();
            let admin = Endpoint::bind(presets::N0).await.unwrap();
            let owner = Endpoint::bind(presets::N0).await.unwrap();
            let stranger = Endpoint::bind(presets::N0).await.unwrap();
            let kernel = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                dir.path(),
                Some(admin.id()),
            )
            .await
            .unwrap();
            let a = wire::connect(&owner, kernel.addr()).await.unwrap();
            let b = wire::connect(&stranger, kernel.addr()).await.unwrap();
            assert_eq!(wire::once(&a, Op::Eval, b"answer").await.unwrap(), b"(42)");
            wire::once(
                &a,
                Op::Eval,
                b"(begin (let f (fn (x y (z 5)) (+ x y z)) g (f 2) m {a 1}) (lock m a))",
            )
            .await
            .unwrap();
            assert!(wire::once(&b, Op::Eval, b"(let m {a 7})").await.is_err());
            assert!(wire::once(&b, Op::Eval, b"(let leaked f)").await.is_err());
            assert!(wire::once(&a, Op::Eval, b"leaked").await.is_err());
            wire::once(&a, Op::Eval, b"(let m {a 7})").await.unwrap();
            assert!(wire::once(&b, Op::Eval, b"(let m {a 9})").await.is_err());
            kernel.shutdown().await.unwrap();
            let kernel = Kernel::start(
                Endpoint::bind(presets::N0).await.unwrap(),
                dir.path(),
                Some(admin.id()),
            )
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
