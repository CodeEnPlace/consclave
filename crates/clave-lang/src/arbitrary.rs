//! Shrinking strategies for Clave values. Enable the `proptest` feature in downstream test dependencies.
use crate::{Bindings, Error, Pending, PublicKey, Value, function, stock_primitives};
use futures::{FutureExt, future::BoxFuture};
use proptest::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

// r[verify value.plain]
fn scalar() -> BoxedStrategy<Value> {
    prop_oneof![
        any::<f64>().prop_map(Value::num),
        any::<[u8; 8]>().prop_map(Value::Blob),
        "[A-Za-z_/]{1,12}".prop_map(Value::sym),
        prop::sample::select(vec!["", "false", "true", "42", "quote", "λ"]).prop_map(Value::sym),
        prop::collection::vec(any::<char>(), 0..8)
            .prop_map(|chars| { Value::String(chars.into_iter().collect()) }),
    ]
    .boxed()
}

// r[verify value.persistence]
fn collection(inner: BoxedStrategy<Value>) -> BoxedStrategy<Value> {
    prop_oneof![
        prop::collection::vec(inner.clone(), 0..4).prop_map(Value::list),
        prop::collection::btree_map(inner.clone(), inner, 0..4).prop_map(|pairs| {
            Value::Map(pairs.into_iter().collect::<im::OrdMap<_, _>>().into())
        }),
    ]
    .boxed()
}

// r[verify value.plain]
/// Values that can cross the wire, including recursively generated keys.
pub fn plain_value() -> BoxedStrategy<Value> {
    scalar().prop_recursive(3, 32, 4, collection).boxed()
}

// r[verify external.handle]
fn external() -> BoxedStrategy<Value> {
    let peer: PublicKey = "3cdc9878de08c355da26249bc1461dd4160d248acc39b309b24087983af49783"
        .parse()
        .unwrap();
    (any::<bool>(), prop::collection::vec("[a-z]{1,6}", 1..4))
        .prop_map(move |(query, path)| {
            let path = path.into_iter().collect();
            if query {
                Value::ExternalQuery(peer, path)
            } else {
                Value::ExternalMutation(peer, path)
            }
        })
        .boxed()
}

// r[verify function.capture]
// r[verify eval.fresh]
fn closure(captured: BoxedStrategy<Value>) -> BoxedStrategy<Value> {
    (0usize..4, any::<bool>(), any::<bool>(), captured)
        .prop_flat_map(|(required, variadic, is_macro, value)| {
            let mut parameters: im::Vector<_> =
                (0..required).map(|i| Value::sym(format!("p{i}"))).collect();
            if variadic {
                parameters.extend([Value::sym("&"), Value::sym("rest")]);
            }
            let captures = Bindings::unit("captured".to_owned(), value);
            // Allocate once per generated tree so repeated current() calls preserve function identity.
            Just(function::function(
                parameters,
                im::Vector::unit(Value::sym("captured")),
                captures,
                is_macro,
            ))
        })
        .boxed()
}

// r[verify volatile.alias]
// r[verify volatile.demand]
struct Terminal {
    id: u64,
    outcome: Result<Value, Error>,
}

// r[verify volatile.demand]
impl Pending for Terminal {
    // r[verify volatile.alias]
    fn id(&self) -> u64 {
        self.id
    }
    // r[verify volatile.demand]
    fn sample(&self) -> Result<Option<Value>, Error> {
        self.outcome.clone().map(Some)
    }
    // r[verify value.volatile]
    fn finished(&self) -> bool {
        true
    }
    // r[verify volatile.demand]
    fn read(&self, _: bool) -> BoxFuture<'static, Result<Value, Error>> {
        futures::future::ready(self.outcome.clone()).boxed()
    }
}

// r[verify value.volatile]
fn settled_call() -> BoxedStrategy<Value> {
    // r[verify volatile.alias]
    static NEXT_ID: AtomicU64 = AtomicU64::new(u64::MAX);
    prop::option::of(plain_value())
        .prop_flat_map(|sample| {
            Just(Value::Volatile(Arc::new(Terminal {
                id: NEXT_ID.fetch_sub(1, Ordering::Relaxed),
                outcome: sample.ok_or_else(|| Error::Host("generated fault".into())),
            })))
        })
        .boxed()
}

// r[verify value.variants]
/// Generates every value kind. Calls are terminal and handles are inert, so sampling needs no network or executor.
impl Arbitrary for Value {
    // r[verify value.variants]
    type Parameters = ();
    // r[verify value.variants]
    type Strategy = BoxedStrategy<Self>;

    // r[verify value.variants]
    fn arbitrary_with(_: ()) -> Self::Strategy {
        let definitions = stock_primitives();
        prop_oneof![
            4 => scalar(),
            2 => external(),
            1 => (0..definitions.len()).prop_map(move |index| Value::Native(&definitions[index])),
            1 => settled_call(),
        ]
        .prop_recursive(3, 32, 4, |inner| {
            prop_oneof![
                3 => collection(inner.clone()),
                1 => closure(inner),
            ]
        })
        .boxed()
    }
}
