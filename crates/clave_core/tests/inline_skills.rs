use clave_core::{
    PRELUDE, Scope, Value,
    eval::{query, run},
    read,
};
use futures::executor::block_on;

// r[verify prelude.skill] r[verify tui.inline-completion]
#[test]
fn literal_skill_names_and_contextual_candidates_survive_gc() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), PRELUDE).await.unwrap();
        let (scope, _) = run(
            scope,
            "(let skills '{alpha {description \"Alpha guide\" body \"first\"} alpine {body \"second\"} beta {body \"other\"}})",
        )
        .await
        .unwrap();
        let (scope, _) = run(scope, "(gc)").await.unwrap();
        assert_eq!(
            run(scope.clone(), "(skill alpha)").await.unwrap().1,
            Value::String("first".into())
        );
        for (source, expected) in [
            (
                "(list \"skip\" (skill al))",
                "((alpha \"Alpha guide\") (alpine))",
            ),
            (
                "(list 12 (skill ||))",
                "((alpha \"Alpha guide\") (alpine) (beta))",
            ),
        ] {
            let form = read(&format!(
                "(clave/human/inline-sexp-helper-completions '{source} 2)"
            ))
            .unwrap();
            assert_eq!(
                query(scope.clone(), form).await.unwrap(),
                read(expected).unwrap()
            );
        }
        for (form, index, expected) in [
            ("(string->)", 0, "((string->list) (string->symbol))"),
            (
                "(list {key string->})",
                2,
                "((string->list) (string->symbol))",
            ),
            ("(skill)", 7, "()"),
            ("(le)", 0, "((length) (let))"),
        ] {
            let source = format!("(clave/human/inline-sexp-helper-completions '{form} {index})");
            assert_eq!(
                query(scope.clone(), read(&source).unwrap()).await.unwrap(),
                read(expected).unwrap()
            );
        }
    });
}

// r[verify minds.set-model] r[verify tui.inline-completion]
#[test]
fn model_completions_follow_the_enclosing_call_and_selected_tuple() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), PRELUDE).await.unwrap();
        let (scope, _) = run(scope, "(gc)").await.unwrap();
        for (form, index, expected) in [
            ("(set-mod)", 0, "((set-model))"),
            ("(set-model an)", 1, "((anthropic))"),
            ("(list (set-model test st))", 3, "((stream))"),
            ("(set-model test stream me)", 3, "((medium))"),
            ("(set-model oai gpt-4.1-mini-2025-04-14 ||)", 3, "((none))"),
            (
                "(set-model anthropic claude-haiku-4-5-20251001 hi)",
                3,
                "((high))",
            ),
            ("(set-model moonshot kimi-k2.6 ||)", 3, "((none) (enabled))"),
            (
                "(set-model anthropic claude-opus-5 ||)",
                3,
                "((none) (low) (medium) (high) (xhigh) (max))",
            ),
            (
                "(set-model moonshot kimi-k3.1-pro ||)",
                3,
                "((low) (high) (max))",
            ),
            ("(set-model openai gpt-5.4 ||)", 3, "()"),
            ("(set-model missing ||)", 2, "()"),
            ("(set-model test missing ||)", 3, "()"),
        ] {
            let request = format!("(clave/human/inline-sexp-helper-completions '{form} {index})");
            assert_eq!(
                query(scope.clone(), read(&request).unwrap()).await.unwrap(),
                read(expected).unwrap(),
                "{form}"
            );
        }
    });
}

// r[verify minds.set-model]
#[test]
fn with_mind_supplies_a_first_class_setter_for_exactly_its_lexical_body() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), PRELUDE).await.unwrap();
        let (scope, _) = run(
            scope,
            "(let mind/record (fn (kind id p m level) (list id p m level)))",
        )
        .await
        .unwrap();
        let (scope, _) = run(
            scope,
            "(let use-setter (fn (setter) (setter 'test 'tool 'high)))",
        )
        .await
        .unwrap();
        let (scope, result) = run(
            scope,
            r#"(list
          (set-model 'test 'tool 'high)
          (with-mind "outer"
            (let old set-model)
            (list (with-mind "inner" (use-setter set-model)) (use-setter old)))
          (use-setter (with-mind "saved" set-model)))"#,
        )
        .await
        .unwrap();
        assert_eq!(
            result,
            read(
                r#"((error "no current mind")
           (("inner" test tool high) ("outer" test tool high)) ("saved" test tool high))"#
            )
            .unwrap()
        );
        assert_eq!(
            run(scope, "(use-setter set-model)").await.unwrap().1,
            read(r#"(error "no current mind")"#).unwrap()
        );
    });
}
