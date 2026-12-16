use super::{number, tagged};
use crate::{Fault, Value};
use im::Vector;

pub(super) fn list(value: Value) -> Result<Vector<Value>, Fault> {
    match value.into_datum() {
        Value::List(list) => Ok(std::rc::Rc::unwrap_or_clone(list.values)),
        _ => Err("expected a list".into()),
    }
}

// r[impl builtin.collection]
// r[impl primitive.list]
pub(super) fn cons([value, tail]: [Value; 2]) -> Result<Value, Fault> {
    let mut tail = list(tail)?;
    tail.push_front(value);
    Ok(Value::List(tail.into()))
}

// r[impl builtin.collection]
// r[impl primitive.list]
pub(super) fn first([value]: [Value; 1]) -> Result<Value, Fault> {
    list(value)?
        .pop_front()
        .ok_or_else(|| "list is empty".into())
}

// r[impl builtin.collection]
// r[impl primitive.list]
pub(super) fn rest([value]: [Value; 1]) -> Result<Value, Fault> {
    let mut values = list(value)?;
    values.pop_front();
    Ok(Value::List(values.into()))
}

fn list_index(key: Value, length: usize) -> Result<Option<usize>, Fault> {
    let key = number(key)?;
    let index = key as usize;
    Ok((index < length && index as f64 == key).then_some(index))
}

// r[impl builtin.collection]
// r[impl primitive.collection]
pub(super) fn get([collection, key]: [Value; 2]) -> Result<Value, Fault> {
    let selection = match collection.into_datum() {
        Value::Map(values) => values.get(&key).cloned().ok_or("key not found"),
        Value::List(values) => list_index(key, values.len())?
            .and_then(|index| values.get(index))
            .cloned()
            .ok_or("list index out of range"),
        _ => return Err("expected a list or map".into()),
    };
    Ok(tagged(selection))
}

// r[impl builtin.collection]
// r[impl primitive.collection]
// r[impl value.persistence]
pub(super) fn set([collection, key, value]: [Value; 3]) -> Result<Value, Fault> {
    match collection.into_datum() {
        Value::Map(mut values) => {
            values.insert(key, value);
            Ok(Value::Map(values))
        }
        Value::List(mut values) => {
            let index = list_index(key, values.len())?.ok_or("list index out of range")?;
            values.set(index, value);
            Ok(Value::List(values))
        }
        _ => Err("expected a list or map".into()),
    }
}

// r[impl builtin.collection]
// r[impl primitive.collection]
// r[impl value.persistence]
pub(super) fn del([collection, key]: [Value; 2]) -> Result<Value, Fault> {
    match collection.into_datum() {
        Value::Map(mut values) => {
            values.remove(&key);
            Ok(Value::Map(values))
        }
        Value::List(mut values) => {
            let index = list_index(key, values.len())?.ok_or("list index out of range")?;
            values.remove(index);
            Ok(Value::List(values))
        }
        _ => Err("expected a list or map".into()),
    }
}

// r[impl builtin.collection]
// r[impl primitive.collection]
pub(super) fn keys([collection]: [Value; 1]) -> Result<Value, Fault> {
    match collection.into_datum() {
        Value::Map(values) => Ok(Value::list(values.keys().cloned())),
        Value::List(values) => Ok(Value::list((0..values.len()).map(|i| Value::num(i as f64)))),
        _ => Err("expected a list or map".into()),
    }
}
