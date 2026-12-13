use clave_core::{PRELUDE, Scope, Session, Value, print};
use futures::executor::block_on;
use std::{cell::Cell, rc::Rc};

// r[verify prelude.string-append] r[verify prelude.get-or]
#[test]
fn settings_helpers_survive_gc_and_make_labels() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.expect("shipped prelude");
        session.submit("(gc)").await.expect("GC");

        let value = session
            .submit(
                r#"(do
                      (let settings {:theme "夜" :enabled false})
                      (list (string-append "Theme: " (get-or settings ':theme missing) "!")
                            (get-or settings ':nickname "Default")
                            (get-or settings ':enabled missing)
                            (get-or '(1 2) 10 "outside")
                            (get settings ':theme)
                            (string-append)
                            (string-append "")
                            (apply string-append '("a" "" "b"))))"#,
            )
            .await
            .expect("settings label");
        assert_eq!(
            print(&value),
            r#"("Theme: 夜!" "Default" false "outside" (ok "夜") "" "" "ab")"#
        );

        let fault = session
            .submit(r#"(string-append "Theme: " 7)"#)
            .await
            .expect_err("string operands");
        assert_eq!(
            print(&fault),
            r#"(error "string->list: expected a string")"#
        );
    });
}

// r[verify prelude.get-or]
#[test]
fn get_or_evaluates_inputs_once_and_fallback_in_the_caller() {
    let reads = Rc::new(Cell::new(0));
    let key = Value::External(
        "key".into(),
        Rc::new({
            let reads = reads.clone();
            move |_| {
                reads.set(reads.get() + 1);
                Box::pin(async { Ok(Value::sym("absent")) })
            }
        }),
    );
    block_on(async {
        let scope = Scope::initial().with_binding("key", key).unwrap();
        let mut session = Session::new(scope);
        session.submit(PRELUDE).await.expect("shipped prelude");
        let value = session
            .submit(
                r#"(do
                      (let get false first false rest false = false)
                      (let fallback "caller")
                      (get-or {} key fallback))"#,
            )
            .await
            .expect("hygienic fallback");
        assert_eq!(print(&value), r#""caller""#);
        assert_eq!(reads.get(), 1);
    });
}

// r[verify prelude.get-or]
#[test]
fn lookup_defaults_thread_caller_bindings_and_preserve_list_data() {
    block_on(async {
        let mut session = Session::default();
        session.submit(PRELUDE).await.unwrap();
        let value = session
            .submit("(do (get-or {} 'key (let x 7)) (list x (get-or {k (missing)} 'k missing)))")
            .await
            .unwrap();
        assert_eq!(print(&value), "(7 (missing))");
    });
}
