use clave_kernel_lib::{
    Kernel,
    wire::{self, Op},
};
use iroh::{Endpoint, endpoint::presets};
use tokio::task::LocalSet;

// r[verify locks.for]
#[tokio::test(flavor = "current_thread")]
async fn admin_can_assign_an_entry_lock_without_delegating_admin_membership() {
    LocalSet::new()
        .run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                .await
                .unwrap();
            let admin = Endpoint::bind(presets::N0).await.unwrap();
            let writer = Endpoint::bind(presets::N0).await.unwrap();
            let a = wire::connect(&admin, kernel.addr()).await.unwrap();
            let w = wire::connect(&writer, kernel.addr()).await.unwrap();
            wire::once(&w, Op::Eval, b"(do (let m {x 1}) (lock m))")
                .await
                .unwrap();
            let assign = format!(r#"(lock-for "{}" m x)"#, admin.id());
            assert!(wire::once(&w, Op::Eval, assign.as_bytes()).await.is_err());
            let setup = format!(r#"(let clave/admin-keys '("{}"))"#, admin.id());
            wire::once(&a, Op::Eval, setup.as_bytes()).await.unwrap();
            assert!(wire::once(&a, Op::Query, assign.as_bytes()).await.is_err());
            assert!(
                wire::once(&a, Op::Eval, br#"(lock-for "bad" m x)"#)
                    .await
                    .is_err()
            );
            assert_eq!(
                wire::once(&a, Op::Eval, assign.as_bytes()).await.unwrap(),
                b"true"
            );
            wire::once(&w, Op::Eval, b"(unlock m)").await.unwrap();
            assert_eq!(
                wire::once(&w, Op::Query, b"(clave/locked-by m x)")
                    .await
                    .unwrap(),
                format!(r#""{}""#, admin.id()).as_bytes()
            );
            assert!(wire::once(&w, Op::Eval, b"(unlock m x)").await.is_err());
            let registry = format!(r#"(lock-for "{}" clave/admin-keys)"#, writer.id());
            wire::once(&a, Op::Eval, registry.as_bytes()).await.unwrap();
            assert!(
                wire::once(&w, Op::Eval, b"(let clave/admin-keys '())")
                    .await
                    .is_err()
            );
            assert!(
                wire::once(&w, Op::Eval, b"(unlock clave/admin-keys)")
                    .await
                    .is_err()
            );
            assert_eq!(
                wire::once(&w, Op::Query, b"(clave/locked-by clave/admin-keys)")
                    .await
                    .unwrap(),
                format!(r#""{}""#, writer.id()).as_bytes()
            );
            kernel.shutdown().await.unwrap();
        })
        .await
}
