use clave_core::{Scope, eval::run, read, write_source_with_width};
use futures::executor::block_on;

// r[verify writer.layout]
#[test]
fn flat_and_indented_source_reload_the_same_nested_data() {
    let value = read(r#"{alpha (a b c) beta ("one two" "three four")}"#).unwrap();
    let flat = write_source_with_width(&value, 120).unwrap();
    assert!(!flat.contains('\n'));
    let narrow = write_source_with_width(&value, 18).unwrap();
    assert!(narrow.contains("\n "), "{narrow}");
    assert_eq!(narrow, write_source_with_width(&value, 18).unwrap());
    assert!(narrow.lines().all(|line| line.trim_end() == line));
    for source in [flat, narrow] {
        let (_, loaded) = block_on(run(Scope::initial(), &source)).unwrap();
        assert_eq!(loaded, value);
    }
}

// r[verify writer.closures] r[verify writer.layout]
#[test]
fn plain_lambdas_print_as_readable_executable_source() {
    block_on(async {
        let scope = Scope::initial();
        let (_, callable) = run(scope.clone(), "(fn (x) (list x x))").await.unwrap();
        let source = write_source_with_width(&callable, 14).unwrap();
        assert_eq!(source, "(fn (x)\n  (list x x))");
        let (_, result) = run(scope, &format!("({source} 7)")).await.unwrap();
        assert_eq!(result, read("(7 7)").unwrap());
    });
}

// r[verify writer.source] r[verify writer.closures] r[verify writer.host-symbol]
#[test]
fn shipped_prelude_bindings_can_be_saved_and_used_in_a_fresh_session() {
    use clave_core::{PRELUDE, Value, load_source, write_source};

    block_on(async {
        let (_, library) = run(Scope::initial(), PRELUDE).await.unwrap();
        let source = write_source(&library).unwrap();
        let mut destination = Scope::initial();
        let Value::Map(bindings) = load_source(&destination, &source).unwrap() else {
            panic!("expected a binding map");
        };
        for (key, value) in bindings {
            let Value::Symbol(name) = key else {
                panic!("expected a binding name");
            };
            destination = destination.with_binding(&name, value).unwrap();
        }
        let (_, result) = run(destination, "(map (fn (x) (+ x 1)) '(1 2 3))")
            .await
            .unwrap();
        assert_eq!(result, read("(2 3 4)").unwrap());
    });
}

// r[verify writer.identity]
#[test]
fn saving_functions_in_reverse_creation_order_preserves_comparisons() {
    use clave_core::{Value, load_source, write_source};

    block_on(async {
        let (_, ordered) = run(Scope::initial(), "(list (fn () 0) (fn () 0))")
            .await
            .unwrap();
        let Value::List(originals) = ordered else {
            panic!("expected a function pair");
        };
        assert!(originals[0] < originals[1]);
        let reversed = Value::list([originals[1].clone(), originals[0].clone()]);
        let copy = load_source(&Scope::initial(), &write_source(&reversed).unwrap()).unwrap();
        let Value::List(copies) = copy else {
            panic!("expected a restored pair");
        };
        assert!(copies[0] > copies[1]);
        assert_ne!(copies[1], originals[0]);
    });
}
