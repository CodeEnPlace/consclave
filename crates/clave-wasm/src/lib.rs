//! Clave's plain-value Wasm ABI and Rust guest SDK.
// r[impl wasm.call]
#[cfg(feature = "guest")]
mod convert;
// r[impl wasm.call]
#[cfg(feature = "guest")]
#[doc(hidden)]
pub mod guest;
#[cfg(feature = "guest")]
pub use clave_wasm_macros::export;
#[cfg(feature = "guest")]
pub use convert::{FromValue, IntoValue};

use serde::{Deserialize, Serialize};

// r[impl wasm.call]
pub type Error = String;
// r[impl wasm.call]
pub const MAX_BYTES: usize = 8 * 1024 * 1024;
// r[impl wasm.call]
pub const MAX_DEPTH: usize = 128;
// r[impl wasm.call]
pub const MAX_NODES: usize = 131_072;

// r[impl wasm.call]
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Number(f64),
    Symbol(String),
    String(String),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Blob([u8; 8]),
}

// r[impl wasm.call]
/// Each token is shallow so resource limits apply before descending or reserving a collection.
#[derive(Deserialize, Serialize)]
enum Token<'a> {
    Number(f64),
    Symbol(&'a str),
    String(&'a str),
    List(usize),
    Map(usize),
    Blob([u8; 8]),
}

// r[impl wasm.call]
fn symbol(name: &str) -> Result<&str, Error> {
    if name.starts_with('\0') {
        return Err("symbol name starts with reserved U+0000".into());
    }
    Ok(name)
}

// r[impl wasm.call]
fn visit(depth: usize, left: &mut usize) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err("value exceeds nesting limit".into());
    }
    *left = left.checked_sub(1).ok_or("value exceeds node limit")?;
    Ok(())
}

// r[impl wasm.call]
fn write(value: &Value, bytes: &mut Vec<u8>, depth: usize, left: &mut usize) -> Result<(), Error> {
    visit(depth, left)?;
    let token = match value {
        Value::Number(n) => Token::Number(*n),
        Value::Symbol(s) => Token::Symbol(symbol(s)?),
        Value::String(s) => Token::String(s),
        Value::Blob(id) => Token::Blob(*id),
        Value::List(xs) => Token::List(xs.len()),
        Value::Map(xs) => Token::Map(xs.len()),
    };
    let size = postcard::experimental::serialized_size(&token).map_err(|e| e.to_string())?;
    if size > MAX_BYTES - bytes.len() {
        return Err("value exceeds byte limit".into());
    }
    postcard::to_io(&token, &mut *bytes).map_err(|e| e.to_string())?;
    match value {
        Value::List(xs) => {
            for x in xs {
                write(x, bytes, depth + 1, left)?;
            }
        }
        Value::Map(xs) => {
            for (k, v) in xs {
                write(k, bytes, depth + 1, left)?;
                write(v, bytes, depth + 1, left)?;
            }
        }
        _ => {}
    }
    Ok(())
}

// r[impl wasm.call]
pub fn encode(value: &Value) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    let mut left = MAX_NODES;
    write(value, &mut bytes, 0, &mut left)?;
    Ok(bytes)
}

// r[impl wasm.call]
fn read(bytes: &mut &[u8], depth: usize, left: &mut usize) -> Result<Value, Error> {
    visit(depth, left)?;
    let (token, rest) = postcard::take_from_bytes::<Token>(bytes).map_err(|e| e.to_string())?;
    *bytes = rest;
    Ok(match token {
        Token::Number(n) => Value::Number(n),
        Token::Symbol(s) => Value::Symbol(symbol(s)?.into()),
        Token::String(s) => Value::String(s.into()),
        Token::Blob(id) => Value::Blob(id),
        Token::List(n) if n <= (*left).min(rest.len()) => Value::List(
            (0..n)
                .map(|_| read(bytes, depth + 1, left))
                .collect::<Result<_, _>>()?,
        ),
        Token::Map(n) if n <= (*left).min(rest.len()) / 2 => Value::Map(
            (0..n)
                .map(|_| Ok((read(bytes, depth + 1, left)?, read(bytes, depth + 1, left)?)))
                .collect::<Result<_, Error>>()?,
        ),
        _ => return Err("collection length exceeds remaining input or node limit".into()),
    })
}

// r[impl wasm.call]
fn decode(mut bytes: &[u8]) -> Result<Value, Error> {
    if bytes.len() > MAX_BYTES {
        return Err("value exceeds byte limit".into());
    }
    let mut left = MAX_NODES;
    let value = read(&mut bytes, 0, &mut left)?;
    if !bytes.is_empty() {
        return Err("trailing bytes after value".into());
    }
    Ok(value)
}

// r[impl wasm.call]
pub fn decode_reply(bytes: &[u8]) -> Result<Value, Error> {
    if bytes.len() > MAX_BYTES {
        return Err("reply exceeds byte limit".into());
    }
    match bytes.split_first() {
        Some((0, body)) => decode(body),
        Some((1, body)) => Err(std::str::from_utf8(body).map_err(|e| e.to_string())?.into()),
        _ => Err("invalid Wasm reply status".into()),
    }
}
