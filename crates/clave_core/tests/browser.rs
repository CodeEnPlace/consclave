use clave_core::{Scope, Value, eval, print, read};
use futures::executor::block_on;

// r[verify tui.edit-format] r[verify tui.state-browser]
#[test]
fn raw_string_edits_merge_into_current_nested_containers_and_reject_stale_values() {
    block_on(async {
        let root = eval::run(
            Scope::initial(),
            r#"(let example '{"message" ("original") "keep" 1})"#,
        )
        .await
        .unwrap()
        .0;
        let path = r#"((symbol "example") "message")"#;
        let answer = eval::query(
            root.clone(),
            read(&format!("(clave/inspect-path {path} 0)")).unwrap(),
        )
        .await
        .unwrap();
        let Value::List(answer) = answer else {
            panic!()
        };
        let Value::List(detail) = &answer[1] else {
            panic!()
        };
        assert_eq!(detail[2], Value::String("original".into()));
        let token = print(&detail[3]);
        let script = format!(
            r#"(clave/replace-path ((symbol "example") "message" 0) {token} "(let leaked true)\n")"#
        );
        assert!(
            eval::query(root.clone(), read(&script).unwrap())
                .await
                .is_err()
        );
        let root = eval::run(root, r#"(let example '{"message" ("original") "keep" 2})"#)
            .await
            .unwrap()
            .0;
        let (next, saved) = eval::run(root.clone(), &script).await.unwrap();
        assert_eq!(saved, Value::sym("saved"));
        assert!(next.global_written_since(&root, "example"));
        assert!(next.global("leaked").is_none());
        assert_eq!(
            next.global("example").unwrap(),
            read(r#"{"keep" 2 "message" ("(let leaked true)\n")}"#).unwrap()
        );
        assert!(
            eval::run(next.clone(), &script)
                .await
                .err()
                .unwrap()
                .contains("conflict")
        );
        assert!(
            eval::query(next, read("(keys (clave/bindings))").unwrap())
                .await
                .is_ok()
        );
    });
}

// r[verify tui.editor] r[verify tui.state-browser]
#[test]
fn executable_looking_input_is_rejected_and_identical_lambda_sources_do_not_mask_conflicts() {
    block_on(async {
        let root = eval::run(Scope::initial(), "(let f (fn () 42))")
            .await
            .unwrap()
            .0;
        let result = eval::query(
            root.clone(),
            read(r#"(clave/inspect-path () (symbol "f"))"#).unwrap(),
        )
        .await
        .unwrap();
        let Value::List(parts) = result else { panic!() };
        let Value::List(detail) = &parts[1] else {
            panic!()
        };
        let args = format!(r#"((symbol "f")) {}"#, print(&detail[3]));
        let bad = format!(r#"(clave/replace-path {args} "(let dangerous true)")"#);
        assert!(eval::run(root.clone(), &bad).await.is_err());
        assert!(root.global("dangerous").is_none());
        let good = format!(r#"(clave/replace-path {args} "(fn () 7)")"#);
        let (edited, _) = eval::run(root.clone(), &good).await.unwrap();
        assert_eq!(eval::run(edited, "(f)").await.unwrap().1, Value::num(7.));
        let replacement = eval::run(root, "(let f (fn () 42))").await.unwrap().0;
        assert!(
            eval::run(replacement, &good)
                .await
                .err()
                .unwrap()
                .contains("conflict")
        );
    });
}

// r[verify tui.state-browser]
#[test]
fn state_browser_forms_work_on_a_legacy_scope_without_host_bindings() {
    block_on(async {
        let root =
            Scope::load_state(&Scope::initial(), r#"'{bindings {old "before"} locks ()}"#).unwrap();
        let form = read(r#"(clave/inspect-path () (symbol "old"))"#).unwrap();
        let Value::List(parts) = eval::query(root.clone(), form).await.unwrap() else {
            panic!()
        };
        let Value::List(detail) = &parts[1] else {
            panic!()
        };
        assert_eq!(detail[2], Value::String("before".into()));
        let commit = format!(
            r#"(clave/replace-path ((symbol "old")) {} "after")"#,
            print(&detail[3])
        );
        let (saved, _) = eval::run(root, &commit).await.unwrap();
        assert_eq!(saved.global("old"), Some(Value::String("after".into())));
    });
}
