//! Portable S-expressions. Definitions are written dependencies first, so loading never executes Lisp.
use crate::pending::Call;
use clave_lang::source::{function_form, quoted, tagged};
use clave_lang::{Bindings, Object, PublicKey, Value, print, read};
use std::collections::HashMap;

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
struct Restored {
    nodes: Vec<Option<Value>>,
    stock: std::cell::LazyCell<Object, fn() -> Object>,
}

// r[impl snapshot.values]
// r[impl writer.host-symbol]
fn expr(v: &Value, defs: &Restored) -> Result<Value, String> {
    match v {
        Value::Symbol(s) => clave_lang::restored_native(match s.as_str() {
            // Historical names occur here as native references. Quoted symbols and closure source remain data.
            "begin" => "do",
            "external-query" => "clave/external-query",
            "external-mutation" => "clave/external-mutation",
            name => name,
        })
        .or_else(|| defs.stock.entries.get(v).cloned())
        .ok_or_else(|| format!("unknown native {s}")),
        Value::List(_) => match list(v)?.as_slice() {
            [Value::Symbol(tag), v] if tag == "quote" => Ok(v.clone()),
            [Value::Symbol(tag), i] if tag == "ref" => defs
                .nodes
                .get(integer(i)? as usize)
                .and_then(Clone::clone)
                .ok_or_else(|| "invalid object reference".into()),
            _ => Err("invalid snapshot expression".into()),
        },
        _ => Ok(v.clone()),
    }
}
// r[impl snapshot.values]
fn map(fields: &[Value], defs: &Restored) -> Result<Object, String> {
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
fn definition(v: &Value, defs: &Restored) -> Result<Value, String> {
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
    // A legacy native filter alias may be decoded before a closure with the same numeric rank as the next free ID.
    for node in &nodes {
        if let Value::List(fields) = node
            && fields.front() == Some(&Value::sym("closure"))
            && let Some(rank) = fields.get(1)
        {
            clave_lang::reserve_function_id(integer(rank)?)?;
        }
    }
    let mut defs = Restored {
        nodes: vec![None; nodes.len()],
        stock: std::cell::LazyCell::new(clave_lang::initial),
    };
    let mut visiting = vec![false; nodes.len()];
    let mut indices = std::collections::HashSet::new();
    for start in 0..nodes.len() {
        let mut work = vec![(start, false)];
        while let Some((i, ready)) = work.pop() {
            let node = nodes.get(i).ok_or("invalid object reference")?;
            if defs.nodes[i].is_some() {
                continue;
            }
            if ready {
                let value = definition(node, &defs)?;
                if let Value::Function { id, .. } = &value
                    && !indices.insert(*id)
                {
                    return Err("duplicate closure rank".into());
                }
                defs.nodes[i] = Some(value);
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
        Value::Map(mut root) => {
            // r[impl kernel.list-upgrade]
            if matches!(root.entries.get(&Value::sym("list")), Some(Value::Native(native)) if native.name == "list")
            {
                for (key, value) in &defs.stock.entries {
                    if matches!(key, Value::Symbol(name) if matches!(name.as_str(), "filter" | "uneval" | "len" | "set" | "get-deep" | "set-deep" | "append" | "concat" | "fresh-id" | "now-ms" | "type-of"))
                    {
                        root.entries
                            .entry(key.clone())
                            .or_insert_with(|| value.clone());
                    }
                }
            }
            Ok(root)
        }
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

    // r[verify kernel.list-upgrade]
    // r[verify writer.identity]
    #[test]
    fn legacy_filter_aliases_share_one_lisp_callable_and_preserve_stored_ranks_and_overrides() {
        for (binding, overridden) in [("", false), ("'filter 17", true)] {
            let src = format!(
                "(restore-value ((list filter filter) (closure 901 '(fn () 1) () ()) (map 'callbacks (ref 0) 'other (ref 1) 'list list {binding})) (ref 2))"
            );
            let root = load(&src).unwrap();
            for root in [root.clone(), load(&save(&root).unwrap()).unwrap()] {
                let Value::List(callbacks) = &root.entries[&Value::sym("callbacks")] else {
                    panic!()
                };
                assert!(matches!(callbacks[0], Value::Function { id, .. } if id > 901));
                assert_eq!(callbacks[0], callbacks[1]);
                assert!(matches!(
                    root.entries[&Value::sym("other")],
                    Value::Function { id: 901, .. }
                ));
                let expected = if overridden {
                    Value::num(17.)
                } else {
                    callbacks[0].clone()
                };
                assert_eq!(root.entries[&Value::sym("filter")], expected);
            }
        }
    }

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
        assert_eq!(clave_lang::source::uneval(&call).unwrap(), expected);
        assert!(matches!(
            requests.try_recv(),
            Err(tokio::sync::mpsc::error::TryRecvError::Empty)
        ));
        updates.send_replace(crate::pending::Sample::Done(Err(clave_lang::Error::Host(
            "failed".into(),
        ))));
        assert_eq!(
            clave_lang::source::uneval(&call).unwrap(),
            tagged("fault", [Value::String("failed".into())])
        );
    }
}
