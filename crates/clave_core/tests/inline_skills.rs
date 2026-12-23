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
