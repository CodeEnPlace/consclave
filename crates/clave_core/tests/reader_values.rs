use clave_core::{Outcome, Resolver, Scope, Value, read};
use futures::future::LocalBoxFuture;
use im::{OrdMap, Vector};
use std::{cmp::Ordering, rc::Rc};

fn empty(scope: Scope, _: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async { Ok((scope, Value::list([]))) })
}

fn identity(scope: Scope, args: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async { Ok((scope, Value::list(args))) })
}

// r[verify value.order]
#[test]
fn orders_variants_and_compares_collections_lexicographically() {
    let values = [
        read("1").unwrap(),
        read("x").unwrap(),
        read(r#""x""#).unwrap(),
        read("(x)").unwrap(),
        read("{x 1}").unwrap(),
        Value::External(
            "x".to_owned(),
            Rc::new(|_| Box::pin(async { Ok(Value::num(1.)) })),
        ),
        Value::Native("x".to_owned(), empty),
    ];
    for (i, left) in values.iter().enumerate() {
        for (j, right) in values.iter().enumerate() {
            assert_eq!(left.cmp(right), i.cmp(&j));
            assert_eq!(left == right, i == j);
        }
    }

    for (lower, higher) in [
        ("a", "b"),
        (r#""a""#, r#""b""#),
        ("(1 9)", "(2)"),
        ("(1)", "(1 0)"),
        ("{a 1 z 1}", "{b 1}"),
        ("{a 1 z 1}", "{a 2}"),
    ] {
        assert!(read(lower).unwrap() < read(higher).unwrap());
    }
    assert_eq!(read("{a 1 b 2}").unwrap(), read("{b 2 a 1}").unwrap());
}

// r[verify value.number-order]
#[test]
fn orders_nonfinite_numbers_and_equates_signed_zeros_and_nans() {
    let numbers = [f64::NEG_INFINITY, -1., -0., 1., f64::INFINITY, f64::NAN];
    assert!(
        numbers
            .windows(2)
            .all(|pair| Value::num(pair[0]) < Value::num(pair[1]))
    );
    assert_eq!(Value::num(-0.), Value::num(0.));
    assert_eq!(
        Value::num(f64::NAN),
        Value::num(f64::from_bits(0xfff8_0000_0000_0002))
    );
}

// r[verify value.callable-order]
#[test]
fn compares_host_values_by_kind_and_name() {
    assert_eq!(
        Value::Native("x".to_owned(), empty),
        Value::Native("x".to_owned(), identity)
    );
    assert!(Value::Native("x".to_owned(), empty) < Value::Native("y".to_owned(), empty));

    let first: Resolver = Rc::new(|_| Box::pin(async { Ok(Value::num(1.)) }));
    let second: Resolver = Rc::new(|_| Box::pin(async { Ok(Value::num(2.)) }));
    let left = Value::External("x".to_owned(), first);
    let right = Value::External("x".to_owned(), second.clone());

    assert_eq!(left.cmp(&right), Ordering::Equal);
    assert!(left < Value::External("y".to_owned(), second));
    assert!(left < Value::Native("x".to_owned(), empty));
}

// r[verify value.order]
// r[verify value.persistence]
#[test]
fn map_edits_accept_any_value_key_and_preserve_shared_list_data() {
    let payload = Value::List(
        (0..256)
            .map(|n| Value::num(f64::from(n)))
            .collect::<Vector<_>>()
            .into(),
    );
    let original: OrdMap<_, _> = [(read("{list (1 2)}").unwrap(), payload)]
        .into_iter()
        .collect();
    let key = read("{list (1 2)}").unwrap();
    let other_key = read(r#"(other "list key")"#).unwrap();
    let updated = original.update(other_key.clone(), Value::num(42.));
    let removed = updated.without(&key);
    let (Some(Value::List(before)), Some(Value::List(after))) =
        (original.get(&key), updated.get(&key))
    else {
        panic!("list payload missing");
    };

    assert!(before.ptr_eq(after));
    assert_eq!(before.get(255), Some(&Value::num(255.)));
    assert_eq!(original.len(), 1);
    assert_eq!(original.get(&other_key), None);
    assert_eq!(updated.len(), 2);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed.get(&key), None);
    assert_eq!(removed.get(&other_key), Some(&Value::num(42.)));
}
