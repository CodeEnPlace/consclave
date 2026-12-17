use clave_core::{Scope, eval::run, print};
use futures::executor::block_on;

use clave_core::PRELUDE;

fn results(sources: &[&str]) -> Vec<String> {
    block_on(async {
        let (mut scope, _) = run(Scope::initial(), PRELUDE)
            .await
            .expect("shipped prelude");
        let mut outputs = Vec::new();
        for source in sources {
            let (next, value) = run(scope, source)
                .await
                .unwrap_or_else(|e| panic!("{source}: {e}"));
            scope = next;
            outputs.push(print(&value));
        }
        outputs
    })
}

// r[verify prelude.derived] r[verify prelude.library] r[verify form.do]
#[test]
fn do_shadows_locally_and_the_registry_keeps_the_library_alive() {
    let values = results(&[
        "(let x 123)",
        "(do (let x 4) (+ x x))",
        "x",
        "(gc)",
        "(list (not false) (and false unknown) (or true unknown) (< 1 2) (> 3 2) (>= 3 3) (= 9 9) (+ 2 3))",
    ]);
    assert_eq!(&values[1..3], ["8", "123"]);
    assert_eq!(values[4], "(true false true true true true true 5)");
}

// r[verify error.chain] r[verify prelude.chain-syntax]
#[test]
fn question_mark_evaluates_once_and_skips_the_failed_continuation() {
    let values = results(&[
        "(? (ok 3) (fn (x) (ok (+ x 2))))",
        "(? (error \"missing\") unbound-continuation)",
        "(do (let tmp 9 first 2 rest 4 = 8) (? (ok 3) (fn (x) (+ x tmp))))",
    ]);
    assert_eq!(values, ["(ok 5)", "(error \"missing\")", "12"]);
}

// r[verify prelude.comment]
#[test]
fn comments_are_forms_that_skip_their_operand() {
    let values = results(&[
        "(do (// \"conversion to cents\") (* 12 100))",
        "(// (let accidental missing))",
        "'(// \"preserved as data\")",
        "(gc)",
        "(// \"still available\")",
    ]);
    assert_eq!(
        values,
        ["1200", "()", r#"(// "preserved as data")"#, "()", "()"]
    );
}

// r[verify minds.skills]
#[test]
fn skills_embed_the_language_spec_and_render_the_live_descriptions() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), PRELUDE).await.unwrap();
        let (scope, body) = run(scope, "(get-or (get-or skills 'clave {}) 'body false)")
            .await
            .unwrap();
        assert_eq!(
            body,
            clave_core::Value::String(include_str!("../../../docs/spec/clave.md").into())
        );
        let (scope, _) = run(
            scope,
            "(let next (set skills 'art '{description \"draw\" body \"private body\"}))",
        )
        .await
        .unwrap();
        let (scope, _) = run(scope, "(let skills next)").await.unwrap();
        assert_eq!(
            run(scope, r#"(mind/on-startup "demo1234")"#).await.unwrap().1,
            clave_core::Value::String(
                "Your mind ID is demo1234.\n\n## Skills\n- art: draw\n- clave: info on the clave language".into()
            )
        );
    });
}
