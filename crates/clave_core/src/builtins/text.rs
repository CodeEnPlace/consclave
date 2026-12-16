use super::{collection, tagged};
use crate::{Fault, Value, reader};

fn string(value: Value) -> Result<String, Fault> {
    match value.into_datum() {
        Value::String(text) => Ok(text),
        _ => Err("expected a string".into()),
    }
}

fn code_point(value: Value) -> Option<char> {
    let Value::Number(number) = value.into_datum() else {
        return None;
    };
    let scalar = number.into_inner();
    let integer = scalar as u32;
    if f64::from(integer) != scalar {
        return None;
    }
    char::from_u32(integer)
}

// r[impl builtin.text]
// r[impl primitive.text]
pub(super) fn string_to_list([value]: [Value; 1]) -> Result<Value, Fault> {
    Ok(Value::list(
        string(value)?
            .chars()
            .map(|ch| Value::num(f64::from(u32::from(ch)))),
    ))
}

// r[impl builtin.text]
// r[impl primitive.text]
pub(super) fn list_to_string([value]: [Value; 1]) -> Result<Value, Fault> {
    let text = collection::list(value)?
        .into_iter()
        .map(|value| code_point(value).ok_or("invalid Unicode scalar value"))
        .collect::<Result<String, _>>();
    Ok(tagged(text.map(Value::String)))
}

// r[impl builtin.text]
// r[impl primitive.text]
pub(super) fn string_to_symbol([value]: [Value; 1]) -> Result<Value, Fault> {
    let name = string(value)?;
    if name.starts_with('\0') {
        return Err("reserved symbol name".into());
    }
    Ok(Value::source(Value::Symbol(name)))
}

// r[impl builtin.text]
// r[impl primitive.text]
pub(super) fn symbol_to_string([value]: [Value; 1]) -> Result<Value, Fault> {
    match value.into_datum() {
        Value::Symbol(symbol) => Ok(Value::String(symbol)),
        _ => Err("expected a symbol".into()),
    }
}

// r[impl builtin.meta]
// r[impl primitive.serialization]
pub(super) fn read([value]: [Value; 1]) -> Result<Value, Fault> {
    Ok(tagged(reader::read(&string(value)?).map(Value::source)))
}

// r[impl builtin.meta]
// r[impl primitive.serialization]
pub(super) fn print([value]: [Value; 1]) -> Result<Value, Fault> {
    Ok(Value::String(reader::print(&value)))
}
