//! Portable S-expressions. Definitions are written dependencies first, so loading never executes Lisp.
use crate::{natives, pending::Call};
use clave_lang::{Bindings, Object, PublicKey, Value, print, read};
use std::collections::HashMap;

// r[impl writer.source]
fn tagged(tag: &str, fields: impl IntoIterator<Item = Value>) -> Value {
    Value::list(std::iter::once(Value::sym(tag)).chain(fields))
}
// r[impl writer.source]
fn quoted(v: Value) -> Value {
    tagged("quote", [v])
}

// r[impl eval.uneval]
// r[impl writer.closures]
fn function_form(
    parameters: &im::Vector<Value>,
    body: &im::Vector<Value>,
    is_macro: bool,
) -> Value {
    tagged(
        if is_macro { "macro" } else { "fn" },
        std::iter::once(Value::List(parameters.clone())).chain(body.iter().cloned()),
    )
}

// r[impl eval.uneval]
pub(crate) fn uneval(value: &Value) -> Result<Value, clave_lang::Error> {
    // A shared closure graph can expand exponentially when rendered as an editable tree.
    // r[impl eval.uneval]
    fn visit(
        value: &Value,
        depth: usize,
        remaining: &mut usize,
    ) -> Result<Value, clave_lang::Error> {
        if depth == 128 {
            return Err(clave_lang::Error::NestingLimit);
        }
        *remaining = remaining
            .checked_sub(1)
            .ok_or(clave_lang::Error::InvalidArguments("uneval form too large"))?;
        let mut child = |v: &Value| visit(v, depth + 1, remaining);
        Ok(match value {
            Value::Number(_) | Value::String(_) | Value::Blob(_) => value.clone(),
            Value::Symbol(_) => quoted(value.clone()),
            Value::Native(native) => Value::sym(native.name),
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
                    // Distinct function keys can have identical source forms.
                    let unique_key = tagged("begin", [Value::num(index as f64), key]);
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
            Value::Function {
                parameters,
                body,
                captures,
                is_macro,
                ..
            } => {
                let form = function_form(parameters, body, *is_macro);
                let form = if form.is_plain() {
                    form
                } else {
                    tagged("eval", [child(&form)?])
                };
                if captures.is_empty() {
                    form
                } else {
                    let params = Value::list(captures.keys().map(Value::sym));
                    let wrapper = tagged("fn", [params, form]);
                    Value::list(
                        std::iter::once(wrapper).chain(
                            captures
                                .values()
                                .map(child)
                                .collect::<Result<Vec<_>, _>>()?,
                        ),
                    )
                }
            }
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

// r[impl writer.source]
#[derive(Default)]
struct Writer {
    defs: Vec<Value>,
    functions: HashMap<u64, Value>,
    calls: HashMap<u64, Value>,
    collections: HashMap<*const Value, Vec<(Value, Value)>>,
}
// r[impl writer.source]
impl Writer {
    // r[impl writer.closures]
    // r[impl writer.identity]
    // r[impl snapshot.values]
    // r[impl volatile.snapshot]
    // r[impl writer.host-symbol]
    fn encode(&mut self, v: &Value) -> Result<Value, String> {
        // Persistent collections may share their first leaf even when later entries differ.
        let first = match v {
            Value::List(xs) if !xs.is_inline() => xs.front(),
            Value::Map(obj) => obj.entries.get_min().map(|(key, _)| key),
            _ => None,
        }
        .map(std::ptr::from_ref);
        if let Some(versions) = first.and_then(|key| self.collections.get(&key)) {
            for (prior, reference) in versions {
                let shared = match (v, prior) {
                    (Value::List(a), Value::List(b)) => a.ptr_eq(b),
                    (Value::Map(a), Value::Map(b)) => {
                        a.entries.ptr_eq(&b.entries) && a.owners.ptr_eq(&b.owners)
                    }
                    _ => false,
                };
                if shared {
                    return Ok(reference.clone());
                }
            }
        }
        let def = match v {
            Value::Number(_) | Value::Blob(_) | Value::String(_) => return Ok(v.clone()),
            Value::Symbol(_) => return Ok(quoted(v.clone())),
            Value::Native(native) => return Ok(Value::sym(native.name)),
            Value::List(xs) => tagged(
                "list",
                xs.iter()
                    .map(|v| self.encode(v))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Map(obj) => {
                let mut fields = Vec::new();
                for (k, v) in &obj.entries {
                    fields.extend([self.encode(k)?, self.encode(v)?]);
                }
                let map = tagged("map", fields);
                if obj.owners.is_empty() {
                    map
                } else {
                    let mut locks = Vec::new();
                    for (k, owner) in &obj.owners {
                        locks.extend([self.encode(k)?, Value::String(owner.to_string())]);
                    }
                    tagged("locked-map", [map, Value::list(locks)])
                }
            }
            Value::ExternalQuery(k, path) | Value::ExternalMutation(k, path) => tagged(
                if matches!(v, Value::ExternalQuery(..)) {
                    "external-query"
                } else {
                    "external-mutation"
                },
                [
                    Value::String(k.to_string()),
                    Value::list(path.iter().cloned().map(Value::String)),
                ],
            ),
            Value::Function {
                id,
                parameters,
                body,
                captures,
                is_macro,
            } => {
                if let Some(r) = self.functions.get(id) {
                    return Ok(r.clone());
                }
                let source = function_form(parameters, body, *is_macro);
                let mut pairs = Vec::new();
                for (n, v) in captures {
                    pairs.extend([quoted(Value::sym(n)), self.encode(v)?]);
                }
                tagged(
                    "closure",
                    [
                        Value::num(*id as f64),
                        self.encode(&source)?,
                        Value::list([Value::list(pairs)]),
                        Value::list([]),
                    ],
                )
            }
            Value::Volatile(c) => {
                if let Some(r) = self.calls.get(&c.id()) {
                    return Ok(r.clone());
                }
                let why = if c.finished() {
                    match c.sample() {
                        Ok(Some(v)) => return self.encode(&v),
                        Err(e) => e.to_string(),
                        _ => "missing terminal value".into(),
                    }
                } else {
                    "external call interrupted by restart".into()
                };
                tagged("fault", [Value::String(why)])
            }
        };
        let reference = tagged("ref", [Value::num(self.defs.len() as f64)]);
        self.defs.push(def);
        match v {
            Value::Function { id, .. } => {
                self.functions.insert(*id, reference.clone());
            }
            Value::Volatile(c) => {
                self.calls.insert(c.id(), reference.clone());
            }
            _ => {}
        }
        if let Some(key) = first {
            self.collections
                .entry(key)
                .or_default()
                .push((v.clone(), reference.clone()));
        }
        Ok(reference)
    }
}
// r[impl writer.source]
pub fn save(root: &Object) -> Result<String, String> {
    let mut w = Writer::default();
    let r = w.encode(&Value::Map(root.clone()))?;
    Ok(print(&tagged("restore-value", [Value::list(w.defs), r])))
}
// r[impl writer.source]
fn list(v: &Value) -> Result<Vec<Value>, String> {
    match v {
        Value::List(xs) => Ok(xs.iter().cloned().collect()),
        _ => Err("expected a list".into()),
    }
}
// r[impl writer.source]
fn string(v: &Value) -> Result<&str, String> {
    match v {
        Value::String(s) => Ok(s),
        _ => Err("expected a string".into()),
    }
}
// r[impl writer.source]
fn integer(v: &Value) -> Result<u64, String> {
    match v {
        Value::Number(n) if n.0 >= 0. && n.0 <= (1u64 << 53) as f64 && n.0.fract() == 0. => {
            Ok(n.0 as u64)
        }
        _ => Err("invalid object index".into()),
    }
}

// r[impl snapshot.values]
// r[impl writer.host-symbol]
fn expr(v: &Value, defs: &[Option<Value>]) -> Result<Value, String> {
    match v {
        Value::Symbol(s) => natives::initial()
            .entries
            .get(&Value::sym(match s.as_str() {
                // Stored native references predate the namespaced external constructors.
                "external-query" => "clave/external-query",
                "external-mutation" => "clave/external-mutation",
                name => name,
            }))
            .cloned()
            .ok_or_else(|| format!("unknown native {s}")),
        Value::List(_) => match list(v)?.as_slice() {
            [Value::Symbol(tag), v] if tag == "quote" => Ok(v.clone()),
            [Value::Symbol(tag), i] if tag == "ref" => defs
                .get(integer(i)? as usize)
                .and_then(Clone::clone)
                .ok_or_else(|| "invalid object reference".into()),
            _ => Err("invalid snapshot expression".into()),
        },
        _ => Ok(v.clone()),
    }
}
// r[impl snapshot.values]
fn map(fields: &[Value], defs: &[Option<Value>]) -> Result<Object, String> {
    if fields.len() % 2 != 0 {
        return Err("incomplete map".into());
    }
    let mut obj = Object::default();
    for pair in fields.as_chunks::<2>().0 {
        if obj
            .entries
            .insert(expr(&pair[0], defs)?, expr(&pair[1], defs)?)
            .is_some()
        {
            return Err("duplicate map key".into());
        }
    }
    Ok(obj)
}
// r[impl writer.closures]
// r[impl writer.identity]
// r[impl snapshot.values]
// r[impl volatile.snapshot]
fn definition(v: &Value, defs: &[Option<Value>]) -> Result<Value, String> {
    let fields = list(v)?;
    let [Value::Symbol(tag), args @ ..] = fields.as_slice() else {
        return Err("invalid definition".into());
    };
    match (tag.as_str(), args) {
        ("map", xs) => Ok(Value::Map(map(xs, defs)?)),
        ("locked-map", [m, locks]) => {
            let Value::Map(mut obj) = definition(m, defs)? else {
                return Err("expected map".into());
            };
            let owners = map(&list(locks)?, defs)?;
            for (k, v) in owners.entries {
                if !obj.entries.contains_key(&k) {
                    return Err("lock on missing key".into());
                }
                obj.owners.insert(
                    k,
                    string(&v)?
                        .parse::<PublicKey>()
                        .map_err(crate::wire::message)?,
                );
            }
            Ok(Value::Map(obj))
        }
        ("list", xs) => Ok(Value::list(
            xs.iter()
                .map(|v| expr(v, defs))
                .collect::<Result<Vec<_>, _>>()?,
        )),
        ("external-query" | "external-mutation", [key, path]) => {
            let key = string(key)?.parse().map_err(crate::wire::message)?;
            let path = list(path)?
                .iter()
                .map(|v| Ok(string(v)?.to_owned()))
                .collect::<Result<_, String>>()?;
            Ok(if tag == "external-query" {
                Value::ExternalQuery(key, path)
            } else {
                Value::ExternalMutation(key, path)
            })
        }
        ("closure", [rank, code, frames, supplied]) if list(supplied)?.is_empty() => {
            let form = list(&expr(code, defs)?)?;
            let [Value::Symbol(kind), Value::List(params), body @ ..] = form.as_slice() else {
                return Err("invalid closure".into());
            };
            if !matches!(kind.as_str(), "fn" | "macro") || body.is_empty() {
                return Err("invalid closure body".into());
            }
            let mut captures = Bindings::new();
            for frame in list(frames)? {
                for (k, v) in map(&list(&frame)?, defs)?.entries {
                    let Value::Symbol(name) = k else {
                        return Err("invalid capture".into());
                    };
                    captures.insert(name, v);
                }
            }
            clave_lang::restore_function(
                integer(rank)?,
                params.clone(),
                body.iter().cloned().collect(),
                captures,
                kind == "macro",
            )
            .map_err(Into::into)
        }
        ("fault", [reason]) => Ok(Call::interrupted(string(reason)?.into())),
        _ => Err(format!("invalid snapshot definition {tag}")),
    }
}
// r[impl writer.source]
pub fn load(text: &str) -> Result<Object, String> {
    let parsed = read(text)?;
    if let Value::Map(root) = parsed {
        return Ok(root);
    }
    let fields = list(&parsed)?;
    let [Value::Symbol(tag), nodes, root] = fields.as_slice() else {
        return Err("invalid snapshot".into());
    };
    if tag != "restore-value" {
        return Err("expected restore-value".into());
    }
    let nodes = list(nodes)?;
    let mut defs = vec![None; nodes.len()];
    let mut visiting = vec![false; nodes.len()];
    let mut indices = std::collections::HashSet::new();
    for start in 0..nodes.len() {
        let mut work = vec![(start, false)];
        while let Some((i, ready)) = work.pop() {
            let node = nodes.get(i).ok_or("invalid object reference")?;
            if defs[i].is_some() {
                continue;
            }
            if ready {
                let value = definition(node, &defs)?;
                if let Value::Function { id, .. } = &value
                    && !indices.insert(*id)
                {
                    return Err("duplicate closure rank".into());
                }
                defs[i] = Some(value);
                visiting[i] = false;
                continue;
            }
            if visiting[i] {
                return Err("cyclic snapshot reference".into());
            }
            visiting[i] = true;
            work.push((i, true));
            references(node, &mut work)?;
        }
    }
    match expr(root, &defs)? {
        Value::Map(o) => Ok(o),
        _ => Err("expected root object".into()),
    }
}

// r[impl writer.source]
fn references(v: &Value, work: &mut Vec<(usize, bool)>) -> Result<(), String> {
    if let Value::List(xs) = v {
        if xs.front() == Some(&Value::sym("quote")) {
            return Ok(());
        }
        if xs.front() == Some(&Value::sym("ref")) && xs.len() == 2 {
            work.push((integer(&xs[1])? as usize, false));
        } else {
            for x in xs {
                references(x, work)?;
            }
        }
    }
    Ok(())
}

// r[verify volatile.snapshot]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify volatile.snapshot]
    // r[verify writer.source]
    #[test]
    fn restart_interrupts_pending_work_and_rejects_invalid_graphs() {
        let (_sender, pending, _) = Call::channel();
        let mut root = Object::default();
        root.entries.insert(Value::sym("job"), pending);
        let restored = load(&save(&root).unwrap()).unwrap();
        let Value::Volatile(job) = &restored.entries[&Value::sym("job")] else {
            panic!("expected fault")
        };
        assert!(job.finished());
        assert!(job.sample().unwrap_err().to_string().contains("restart"));
        for invalid in [
            "(restore-value ((list (ref 0))) {})",
            "(restore-value () (ref 9))",
            "(restore-value () (let a {}))",
        ] {
            assert!(load(invalid).is_err(), "{invalid}");
        }
    }
}

// r[verify eval.uneval]
#[cfg(test)]
mod inspection {
    use super::*;

    // r[verify eval.uneval]
    #[test]
    fn inspecting_pending_and_failed_calls_never_requests_a_sample() {
        let (updates, call, mut requests) = Call::channel();
        let Value::Volatile(handle) = &call else {
            unreachable!()
        };
        let expected = tagged(
            "volatile",
            [
                Value::String(handle.id().to_string()),
                Value::sym("pending"),
            ],
        );
        assert_eq!(uneval(&call).unwrap(), expected);
        assert!(matches!(
            requests.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        updates.send_replace(crate::pending::Sample::Done(Err(clave_lang::Error::Host(
            "failed".into(),
        ))));
        assert_eq!(
            uneval(&call).unwrap(),
            tagged("fault", [Value::String("failed".into())])
        );
    }
}
