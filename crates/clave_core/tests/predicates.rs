use clave_core::{PRELUDE, Scope, Value, eval};
use futures::executor::block_on;
use std::{cell::Cell, rc::Rc};

// r[verify value.predicates] r[verify value.predicate-inspection]
#[test]
fn predicates_classify_handles_without_running_or_waiting_for_them() {
    block_on(async {
        let count = Rc::new(Cell::new(0));
        let reads = count.clone();
        let clock = Value::External(
            "clock".into(),
            Rc::new(move |_| {
                reads.set(reads.get() + 1);
                Box::pin(async { Ok(Value::num(7.)) })
            }),
        );
        let job = eval::Publisher::new(Value::num(3.));
        let scope = Scope::initial()
            .with_binding("clock", clock.clone())
            .unwrap()
            .with_binding("items", Value::list([clock, job.value()]))
            .unwrap()
            .with_binding("job", job.value())
            .unwrap()
            .with_binding(
                "broken",
                Value::Volatile(eval::Invocation::failed("broken".into())),
            )
            .unwrap();
        let (scope, _) = eval::run(scope, PRELUDE).await.unwrap();
        let (scope, _) = eval::run(scope, "(let ext clave/is-external)")
            .await
            .unwrap();
        for form in [
            "(ext clock)",
            "(ext (first items))",
            "(clave/is-list items)",
            "(clave/is-volatile job)",
            "(clave/is-volatile (first (rest items)))",
        ] {
            assert_eq!(
                eval::run(scope.clone(), form).await.unwrap().1,
                Value::sym("true"),
                "{form}"
            );
        }
        let (_, value) = eval::run(scope.clone(), "(apply clave/is-volatile (rest items))")
            .await
            .unwrap();
        assert_eq!(value, Value::sym("true"));
        assert_eq!(count.get(), 0);
        assert_eq!(
            eval::run(scope.clone(), "(clave/is-number (- clock 1))")
                .await
                .unwrap()
                .1,
            Value::sym("true")
        );
        assert_eq!(count.get(), 1);
        job.finish(Value::num(9.));
        for (form, expected) in [
            ("(clave/is-number job)", "true"),
            ("(clave/is-volatile job)", "false"),
            ("(clave/is-volatile broken)", "false"),
            ("(clave/is-string broken)", "false"),
            ("(clave/is-function do)", "true"),
            ("(clave/is-macro do)", "true"),
            ("(clave/is-native apply)", "true"),
        ] {
            assert_eq!(
                eval::run(scope.clone(), form).await.unwrap().1,
                Value::sym(expected)
            );
        }
        for form in [
            "(clave/is-symbol missing-variable)",
            "(clave/is-number (first ()))",
            "(ext)",
            "(ext 1 2)",
        ] {
            assert!(eval::run(scope.clone(), form).await.is_err());
        }
        let (scope, _) = eval::run(scope, "(gc)").await.unwrap();
        assert_eq!(
            eval::run(scope, "(clave/is-symbol 'hello)")
                .await
                .unwrap()
                .1,
            Value::sym("true")
        );
    });
}
