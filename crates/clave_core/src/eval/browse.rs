//! Raw inspection and conditional replacement. No selected value or editor input is evaluated.
use super::Scope;
use crate::{Fault, Outcome, Value, load_source, print, write_source};

fn kind(v: &Value) -> &'static str {
    match v.datum() {
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Symbol(_) => "symbol",
        Value::List(_) => "list",
        Value::Map(_) => "map",
        Value::Function(f) if f.is_macro() => "macro",
        Value::Function(_) => "function",
        Value::External(..) | Value::Settling(..) => "external",
        Value::Native(..) | Value::PreviewNative(..) => "native",
        Value::Volatile(_) => "volatile",
        Value::Source(_) => unreachable!(),
    }
}

// Format display and equality separately: equal source code can describe two distinct closures.
// The encoder visits shared graphs once, preserves the ordering of keys, and includes identity ranks.
fn token(value: &Value) -> Result<String, Fault> {
    // A draft left open across a server restart must reconfirm even when a new closure
    // receives its predecessor's process-local ID.
    use std::{
        hash::{BuildHasher, RandomState},
        sync::LazyLock,
    };
    static SESSION: LazyLock<[u8; 8]> = LazyLock::new(|| {
        RandomState::new()
            .hash_one("clave state editor")
            .to_le_bytes()
    });
    let mut hash = blake3::Hasher::new();
    hash.update(&*SESSION);
    hash.update(super::source::identity_source(value)?.as_bytes());
    Ok(hash.finalize().to_hex().to_string())
}

fn index(key: &Value) -> Option<usize> {
    if let Value::Number(n) = key
        && n.0 >= 0.
        && n.0.fract() == 0.
        && n.0 < usize::MAX as f64
    {
        Some(n.0 as usize)
    } else {
        None
    }
}

fn resolve(parent: &Value, selector: &Value) -> Result<(Value, Value), Fault> {
    match parent.datum() {
        Value::Map(m) => {
            for (k, v) in m {
                if map_selector(k)? == *selector {
                    return Ok((k.clone(), v.clone()));
                }
            }
        }
        Value::List(items) => {
            if let Some(v) = index(selector).and_then(|i| items.get(i)) {
                return Ok((selector.clone(), v.clone()));
            }
        }
        _ => {}
    }
    Err("state path no longer exists".into())
}

fn map_selector(key: &Value) -> Result<Value, Fault> {
    Ok(match key.datum() {
        Value::Symbol(s) if !s.starts_with('\0') => {
            Value::list([Value::sym("symbol"), Value::String(s.clone())])
        }
        Value::String(s) => Value::String(s.clone()),
        Value::Number(_) => key.clone(),
        _ => Value::list([Value::sym("key"), Value::String(token(key)?)]),
    })
}

// r[impl tui.state-browser]
pub(super) fn inspect(scope: Scope, forms: &[Value]) -> Outcome {
    let [Value::List(path), selected] = forms else {
        return Err("inspect-path expects a literal path and selector".into());
    };
    let mut parent = scope.global_bindings();
    for selector in path.iter() {
        let Ok((_, next)) = resolve(&parent, selector) else {
            return Ok((scope, Value::sym("missing")));
        };
        parent = next;
    }
    let mut rows = Vec::new();
    let mut focus = None;
    let mut add = |sel: Value, label: String, v: &Value| {
        if focus.is_none() || sel == *selected {
            focus = Some((sel.clone(), v.clone()))
        }
        rows.push(Value::list([
            sel,
            Value::String(label),
            Value::sym(kind(v)),
        ]));
    };
    match parent.datum() {
        Value::Map(m) => {
            for (k, v) in m {
                add(map_selector(k)?, print(k), v)
            }
        }
        Value::List(l) => {
            for (i, v) in l.iter().enumerate() {
                add(Value::num(i as f64), format!("[{i}]"), v)
            }
        }
        _ => {}
    }
    let detail = if let Some((sel, v)) = focus {
        let text = if let Value::String(s) = v.datum() {
            s.clone()
        } else {
            write_source(&v)?
        };
        Value::list([
            sel,
            Value::sym(kind(&v)),
            Value::String(text),
            Value::String(token(&v)?),
        ])
    } else {
        Value::list([])
    };
    Ok((scope, Value::list([Value::list(rows), detail])))
}

// r[impl tui.edit-format]
pub(super) fn replace(scope: Scope, forms: &[Value]) -> Outcome {
    let [
        Value::List(path),
        Value::String(expected),
        Value::String(text),
    ] = forms
    else {
        return Err("replace-path expects a literal path, comparison token and text".into());
    };
    if scope.read_only || scope.is_preview() {
        return Err("cannot edit state during a query or preview".into());
    }
    let Some(first) = path.front() else {
        return Err("select a binding before editing".into());
    };
    let (name, mut current) = resolve(&scope.global_bindings(), first)?;
    let mut parents = Vec::new();
    for selector in path.iter().skip(1) {
        let (key, next) = resolve(&current, selector)?;
        parents.push((current, key));
        current = next;
    }
    if &token(&current)? != expected {
        return Err("edit conflict: selected value changed; draft retained".into());
    }
    let mut value = match current.datum() {
        Value::String(_) => Value::String(text.clone()),
        _ => load_source(&scope, text)?,
    };
    while let Some((parent, key)) = parents.pop() {
        value = match parent.into_datum() {
            Value::Map(mut map) => {
                map.insert(key, value);
                Value::Map(map)
            }
            Value::List(mut list) => {
                let i = index(&key).ok_or("invalid list index")?;
                list.set(i, value);
                Value::List(list)
            }
            _ => return Err("invalid edit path".into()),
        };
    }
    Ok((scope.replace_global(name, value)?, Value::sym("saved")))
}
