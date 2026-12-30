#![cfg(feature = "guest")]
use clave::{FromValue, IntoValue, Value};

// r[verify wasm.call]
#[test]
fn integer_conversions_reject_rounding_and_saturated_casts() {
    for n in [-1., f64::INFINITY, f64::NAN, 1.5, 2f64.powi(64)] {
        assert!(u64::from_value(&Value::Number(n)).is_err());
    }
    assert_eq!(
        i64::from_value(&Value::Number(-2f64.powi(63))).unwrap(),
        i64::MIN
    );
    assert!(i64::from_value(&Value::Number(2f64.powi(63))).is_err());
    assert!(u64::MAX.into_value().is_err());
    assert!(i64::MAX.into_value().is_err());
    assert!(((1u64 << 53) + 1).into_value().is_err());
    assert_eq!(
        (1u64 << 63).into_value().unwrap(),
        Value::Number(2f64.powi(63))
    );
}
