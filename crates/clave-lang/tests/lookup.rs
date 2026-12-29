use clave_lang::{Error, Scope, Value, evaluate};
use futures::executor::block_on;

// r[verify eval.namespace]
// r[verify kernel.initial]
#[test]
fn every_stock_name_identifies_its_descriptor_and_obeys_its_namespace() {
    let initial = clave_lang::initial();
    let mut names = std::collections::BTreeSet::new();
    for descriptor in clave_lang::stock_primitives() {
        let name = descriptor.name;
        assert!(names.insert(name), "duplicate stock primitive {name}");
        let symbol = Value::sym(name);
        let is_global = initial.entries.contains_key(&symbol);
        let mut scope = Scope {
            globals: initial.clone(),
            ..Default::default()
        };
        let (_, actual) = block_on(evaluate(scope.clone(), &symbol)).unwrap();
        assert!(
            matches!(actual, Value::Native(def) if std::ptr::eq(def, descriptor)),
            "{name}"
        );
        let saved = Value::sym("saved-stock-value");
        scope.bind_global("saved-stock-value", actual).unwrap();
        scope.bind_global(name, Value::num(11.)).unwrap();
        for local in [false, true] {
            if local {
                scope.locals.insert(name.into(), Value::num(22.));
            }
            let (_, alias) = block_on(evaluate(scope.clone(), &saved)).unwrap();
            assert!(
                matches!(alias, Value::Native(def) if std::ptr::eq(def, descriptor)),
                "{name}"
            );
            let (_, selected) = block_on(evaluate(scope.clone(), &symbol)).unwrap();
            if is_global {
                assert_eq!(
                    selected,
                    Value::num(if local { 22. } else { 11. }),
                    "{name}"
                );
                for arity in 0..=4 {
                    let operands = vec![Value::num(0.); arity];
                    assert!(
                        matches!(
                            block_on(evaluate(
                                scope.clone(),
                                &Value::list(std::iter::once(symbol.clone()).chain(operands))
                            )),
                            Err(Error::TypeMismatch(_))
                        ),
                        "{name} arity {arity}"
                    );
                }
            } else {
                assert!(
                    matches!(selected, Value::Native(def) if std::ptr::eq(def, descriptor)),
                    "{name}"
                );
            }
        }
    }
    for name in initial.entries.keys() {
        let Value::Symbol(name) = name else {
            panic!("invalid initial binding {name:?}")
        };
        assert!(
            names.contains(name.as_str())
                || matches!(
                    initial.entries.get(&Value::sym(name)),
                    Some(Value::Function { .. })
                ),
            "unregistered initial binding {name}"
        );
    }
}
