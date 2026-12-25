use clave_lang::{Value, print, read};

// r[verify reader.roundtrip]
#[test]
fn plain_data_round_trips_without_losing_blob_or_symbol_identity() {
    let blob = Value::Blob([0xab; 8]);
    let symbol = Value::sym(print(&blob));
    let data = Value::list([blob, symbol, Value::String("line\nbreak".into())]);
    assert_eq!(read(&print(&data)).unwrap(), data);
}

// r[verify reader.atoms]
// r[verify reader.collection]
// r[verify reader.escapes]
// r[verify reader.quote]
// r[verify reader.generated-symbol]
// r[verify reader.form]
#[test]
fn reads_one_form_with_comments_escapes_and_abbreviations() {
    let form =
        read(" ; before\r\u{2003}{ x 0 x '(\u{60}y ,z ,@w) |a\\|| \"\\u{1F31A}\" } ; end").unwrap();
    assert_eq!(
        print(&form),
        "{|a\\|| \"🌚\" x (quote ((quasiquote y) (unquote z) (unquote-splicing w)))}"
    );
    assert_eq!(read("+1.25e2").unwrap(), Value::num(125.0));
    for invalid in [
        "; empty",
        "x x",
        "{x}",
        "(}",
        "#blob:abc",
        "|\\u{D800}|",
        "\"\\x\"",
        "|\\0private|",
    ] {
        assert!(read(invalid).is_err(), "{invalid}");
    }
    assert_eq!(
        print(&Value::sym("\0hidden")),
        "(generated-symbol \"hidden\")"
    );
}

// r[verify reader.depth]
#[test]
fn bounds_reader_depth() {
    for depth in [256, 257] {
        let source = format!("{}x", "'".repeat(depth));
        assert_eq!(read(&source).is_ok(), depth == 256);
    }
}

// r[verify value.variants]
// r[verify value.order]
// r[verify value.callable-order]
// r[verify value.number-order]
// r[verify reader.host-repr]
#[test]
fn values_have_stable_order_and_runtime_descriptions() {
    use clave_lang::{Bindings, Scope, evaluate, restore_function};
    use futures::executor::block_on;
    let peer = iroh_base::SecretKey::generate().public();
    let query = Value::ExternalQuery(peer, ["a".to_owned()].into_iter().collect());
    let mutation = Value::ExternalMutation(peer, Default::default());
    let restored = restore_function(
        40,
        Default::default(),
        [Value::num(1.)].into_iter().collect(),
        Bindings::new(),
        false,
    )
    .unwrap();
    let (_, f) = block_on(evaluate(Scope::default(), &read("(fn () 1)").unwrap())).unwrap();
    assert!(restored < f);
    assert_eq!(f, f.clone());
    let kinds = [
        Value::num(f64::NAN),
        Value::sym("x"),
        Value::String("x".into()),
        Value::list([]),
        Value::Map(Default::default()),
        Value::Blob([0; 8]),
        query.clone(),
        mutation.clone(),
        f.clone(),
    ];
    assert!(kinds.windows(2).all(|p| p[0] < p[1]));
    assert_eq!(Value::num(-0.), Value::num(0.));
    assert_eq!(Value::num(-f64::NAN), Value::num(f64::NAN));
    assert!(Value::num(f64::INFINITY) < Value::num(f64::NAN));
    assert_eq!(print(&query), format!("(external-query \"{peer}\")"));
    assert_eq!(print(&mutation), format!("(external-mutation \"{peer}\")"));
    assert_eq!(read(&print(&f)).unwrap(), read("(function)").unwrap());
    assert_ne!(read(&print(&f)).unwrap(), f);
}

// r[verify value.predicates]
// r[verify value.predicate-inspection]
// r[verify value.plain]
#[test]
fn predicates_inspect_values_without_dispatching_calls() {
    use clave_lang::{Scope, evaluate};
    use futures::executor::block_on;
    let peer = iroh_base::SecretKey::generate().public();
    let mut scope = Scope::default();
    scope
        .bind_global("query", Value::ExternalQuery(peer, Default::default()))
        .unwrap();
    for (source, expected) in [
        ("(clave/is-external query)", true),
        ("(clave/is-external (query))", false),
        ("(clave/is-volatile query)", false),
        ("(clave/is-plain '{x (1)})", true),
        ("(clave/is-plain query)", false),
        ("(clave/is-plain (query))", false),
        ("(clave/is-pure query)", true),
    ] {
        let (_, value) = block_on(evaluate(scope.clone(), &read(source).unwrap())).unwrap();
        assert_eq!(
            value,
            Value::sym(if expected { "true" } else { "false" }),
            "{source}"
        );
    }
    let result = block_on(evaluate(scope, &read("(query (fn () 42))").unwrap()));
    assert!(matches!(result, Err(clave_lang::Error::TypeMismatch(_))));
}
