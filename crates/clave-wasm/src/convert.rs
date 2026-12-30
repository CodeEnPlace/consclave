use crate::{Error, Value};
use std::{collections::BTreeMap, fmt::Display};

// r[impl wasm.call]
pub trait FromValue<'a>: Sized {
    // r[impl wasm.call]
    fn from_value(value: &'a Value) -> Result<Self, Error>;
}

// r[impl wasm.call]
pub trait IntoValue {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error>;
}

// r[impl wasm.call]
macro_rules! convert {
    ($t:ty, $pat:pat => $read:expr, $expected:literal; $ret:ident => $write:expr) => {
        impl<'a> FromValue<'a> for $t {
            fn from_value(value: &'a Value) -> Result<Self, Error> {
                match value {
                    $pat => Ok($read),
                    _ => Err(concat!("expected ", $expected).into()),
                }
            }
        }
        impl IntoValue for $t {
            fn into_value(self) -> Result<Value, Error> {
                let $ret = self;
                Ok($write)
            }
        }
    };
}

convert!(String, Value::String(s) => s.clone(), "string"; s => Value::String(s));
convert!(f64, Value::Number(n) => *n, "number"; n => Value::Number(n));
convert!([u8; 8], Value::Blob(id) => *id, "blob"; id => Value::Blob(id));

// r[impl wasm.call]
impl<'a> FromValue<'a> for &'a str {
    // r[impl wasm.call]
    fn from_value(value: &'a Value) -> Result<Self, Error> {
        match value {
            Value::String(s) => Ok(s),
            _ => Err("expected string".into()),
        }
    }
}

// r[impl wasm.call]
impl IntoValue for &str {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        Ok(Value::String(self.into()))
    }
}

// r[impl wasm.call]
impl<'a> FromValue<'a> for &'a Value {
    // r[impl wasm.call]
    fn from_value(value: &'a Value) -> Result<Self, Error> {
        Ok(value)
    }
}

// r[impl wasm.call]
impl FromValue<'_> for Value {
    // r[impl wasm.call]
    fn from_value(value: &Value) -> Result<Self, Error> {
        Ok(value.clone())
    }
}

// r[impl wasm.call]
impl IntoValue for Value {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        Ok(self)
    }
}

// r[impl wasm.call]
impl IntoValue for &Value {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        Ok(self.clone())
    }
}

// r[impl wasm.call]
macro_rules! integers {
    ($($t:ty),+ $(,)?) => {$(
        impl FromValue<'_> for $t {
            fn from_value(value: &Value) -> Result<Self, Error> {
                let n = f64::from_value(value)?;
                if n.fract() == 0.0 && n >= <$t>::MIN as f64 && n < (<$t>::MAX as i128 + 1) as f64 {
                    Ok(n as $t)
                } else {
                    Err(concat!("expected exact ", stringify!($t)).into())
                }
            }
        }
        impl IntoValue for $t {
            fn into_value(self) -> Result<Value, Error> {
                let n = self as f64;
                if n as i128 == self as i128 {
                    Ok(Value::Number(n))
                } else {
                    Err(concat!(stringify!($t), " result is not exactly representable as a Lisp number").into())
                }
            }
        }
    )+};
}
integers!(i8, i16, i32, i64, u8, u16, u32, u64);

// r[impl wasm.call]
impl FromValue<'_> for bool {
    // r[impl wasm.call]
    fn from_value(value: &Value) -> Result<Self, Error> {
        match value {
            Value::Symbol(s) if s == "true" => Ok(true),
            Value::Symbol(s) if s == "false" => Ok(false),
            _ => Err("expected true or false".into()),
        }
    }
}

// r[impl wasm.call]
impl IntoValue for bool {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        Ok(Value::Symbol(self.to_string()))
    }
}

// r[impl wasm.call]
impl IntoValue for () {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        Ok(Value::List(vec![]))
    }
}

// r[impl wasm.call]
impl<'a, T: FromValue<'a>> FromValue<'a> for Vec<T> {
    // r[impl wasm.call]
    fn from_value(value: &'a Value) -> Result<Self, Error> {
        match value {
            Value::List(xs) => xs.iter().map(T::from_value).collect(),
            _ => Err("expected list".into()),
        }
    }
}

// r[impl wasm.call]
impl<T: IntoValue> IntoValue for Vec<T> {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        self.into_iter()
            .map(T::into_value)
            .collect::<Result<_, _>>()
            .map(Value::List)
    }
}

// r[impl wasm.call]
impl<'a, K: FromValue<'a> + Ord, V: FromValue<'a>> FromValue<'a> for BTreeMap<K, V> {
    // r[impl wasm.call]
    fn from_value(value: &'a Value) -> Result<Self, Error> {
        let Value::Map(entries) = value else {
            return Err("expected map".into());
        };
        let mut out = BTreeMap::new();
        for (k, v) in entries {
            if out.insert(K::from_value(k)?, V::from_value(v)?).is_some() {
                return Err("duplicate converted map key".into());
            }
        }
        Ok(out)
    }
}

// r[impl wasm.call]
impl<K: IntoValue, V: IntoValue> IntoValue for BTreeMap<K, V> {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        self.into_iter()
            .map(|(k, v)| Ok((k.into_value()?, v.into_value()?)))
            .collect::<Result<_, Error>>()
            .map(Value::Map)
    }
}

// r[impl wasm.call]
impl<T: IntoValue, E: Display> IntoValue for Result<T, E> {
    // r[impl wasm.call]
    fn into_value(self) -> Result<Value, Error> {
        self.map_err(|e| e.to_string())?.into_value()
    }
}
