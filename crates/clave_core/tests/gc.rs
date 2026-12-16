use clave_core::{Scope, Value, eval::run};
use futures::executor::block_on;
use im::{OrdMap, Vector};
use std::fmt::Write;

// r[verify gc.shared-data]
#[test]
fn collection_traces_shared_list_and_map_data() {
    block_on(async {
        let mut source = String::from("(let retained 42 discarded 13 x0 'retained");
        for level in 1..=40 {
            let previous = level - 1;
            if level % 2 == 0 {
                write!(
                    source,
                    " x{level} `{{left ,x{previous} right ,x{previous}}}"
                )
                .unwrap();
            } else {
                write!(source, " x{level} (list x{previous} x{previous})").unwrap();
            }
        }
        source.push_str(" clave-gc-keep `{entry ,x40})");
        let (scope, _) = run(Scope::initial(), &source).await.unwrap();
        let (scope, _) = run(scope, "(gc)").await.unwrap();

        assert_eq!(
            run(scope.clone(), "retained").await.unwrap().1,
            Value::num(42.0)
        );
        assert!(run(scope.clone(), "x40").await.is_err());
        assert!(run(scope, "discarded").await.is_err());
    });
}

// r[verify gc.shared-data]
#[test]
fn collection_keeps_references_from_distinct_versions_and_closures() {
    block_on(async {
        let mut left: Vector<_> = (0..256).map(|_| Value::num(0.0)).collect();
        left.set(100, Value::sym("left-list"));
        let right = left.update(100, Value::sym("right-list"));
        assert!(std::ptr::eq(left.front().unwrap(), right.front().unwrap()));

        let mut first: OrdMap<_, _> = (0..256)
            .map(|key| (Value::num(f64::from(key)), Value::num(0.0)))
            .collect();
        let key = Value::num(100.0);
        first.insert(key.clone(), Value::sym("first-map"));
        let second = first.update(key, Value::sym("second-map"));
        assert!(std::ptr::eq(
            first.get_min().unwrap(),
            second.get_min().unwrap()
        ));
        let versions = Value::list([
            Value::List(left.into()),
            Value::List(right.into()),
            Value::Map(first),
            Value::Map(second),
        ]);
        let scope = Scope::initial().with_binding("versions", versions).unwrap();
        let (scope, _) = run(
            scope,
            "(let make (fn (captured) (fn () captured))
                  left-closure (make 'first-capture) right-closure (make 'second-capture)
                  left-list 1 right-list 2 first-map 3 second-map 4 first-capture 5 second-capture 6
                  clave-gc-keep {versions left-closure closures right-closure})",
        )
        .await
        .unwrap();
        let (scope, _) = run(scope, "(gc)").await.unwrap();

        for (index, name) in [
            "left-list",
            "right-list",
            "first-map",
            "second-map",
            "first-capture",
            "second-capture",
        ]
        .iter()
        .enumerate()
        {
            assert_eq!(
                run(scope.clone(), name).await.unwrap().1,
                Value::num((index + 1) as f64)
            );
        }
    });
}
