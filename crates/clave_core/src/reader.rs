use crate::{Fault, Value};
pub fn read(_source: &str) -> Result<Value, Fault> { Err("reader pending".to_owned()) }
pub fn print(_value: &Value) -> String { String::new() }
