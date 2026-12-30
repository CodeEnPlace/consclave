//! Inspection and persistence share a source representation for values.
use crate::{Error, Object, Value};

// r[impl writer.source]
pub fn tagged(tag: &str, fields: impl IntoIterator<Item = Value>) -> Value {
    Value::list(std::iter::once(Value::sym(tag)).chain(fields))
}
// r[impl writer.source]
pub fn quoted(v: Value) -> Value {
    tagged("quote", [v])
}

// r[impl eval.uneval]
pub fn uneval(value: &Value) -> Result<Value, Error> {
    // Reifying shared collections as source can expand their persistent graph exponentially.
    // r[impl eval.uneval]
    fn visit(value: &Value, depth: usize, remaining: &mut usize) -> Result<Value, Error> {
        if depth == 128 {
            return Err(Error::NestingLimit);
        }
        *remaining = remaining
            .checked_sub(1)
            .ok_or(Error::InvalidArguments("uneval form too large"))?;
        let mut child = |v: &Value| visit(v, depth + 1, remaining);
        Ok(match value {
            Value::Number(_) | Value::String(_) | Value::Blob(_) => value.clone(),
            Value::Symbol(_) => quoted(value.clone()),
            Value::Native(native) => Value::sym(native.name),
            v if v.is_procedure() => v.clone(),
            Value::List(xs) => tagged(
                "list",
                xs.iter().map(&mut child).collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Map(obj) => {
                let mut template = Object::default();
                let mut locks = Vec::new();
                for (index, (k, v)) in obj.entries.iter().enumerate() {
                    let key = child(k)?;
                    if let Some(owner) = obj.owners.get(k) {
                        locks.push(Value::list([key.clone(), Value::String(owner.to_string())]));
                    }
                    // Different runtime keys can reify to identical source forms.
                    let unique_key = tagged("do", [Value::num(index as f64), key]);
                    template.entries.insert(
                        tagged("unquote", [unique_key]),
                        tagged("unquote", [child(v)?]),
                    );
                }
                let map = tagged("quasiquote", [Value::Map(template)]);
                if locks.is_empty() {
                    map
                } else {
                    tagged("locked-map", [map, Value::list(locks)])
                }
            }
            Value::ExternalQuery(peer, path) | Value::ExternalMutation(peer, path) => tagged(
                if matches!(value, Value::ExternalQuery(..)) {
                    "clave/external-query"
                } else {
                    "clave/external-mutation"
                },
                [
                    Value::String(peer.to_string()),
                    quoted(Value::list(path.iter().cloned().map(Value::String))),
                ],
            ),
            Value::Volatile(call) => {
                if !call.finished() {
                    tagged(
                        "volatile",
                        [Value::String(call.id().to_string()), Value::sym("pending")],
                    )
                } else {
                    match call.sample() {
                        Err(error) => tagged("fault", [Value::String(error.to_string())]),
                        Ok(Some(v)) => child(&v)?,
                        Ok(None) => tagged(
                            "volatile",
                            [Value::String(call.id().to_string()), Value::sym("finished")],
                        ),
                    }
                }
            }
        })
    }
    visit(value, 0, &mut 262_144)
}
