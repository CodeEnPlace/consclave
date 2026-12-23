use super::{quote, tagged};
use crate::{Fault, Value};
use std::{
    collections::{HashMap, HashSet},
    ptr,
};

fn allocation(value: &Value) -> Option<usize> {
    match value {
        Value::List(v) if !v.is_inline() => v.front().map(|x| ptr::from_ref(x).addr()),
        Value::Map(m) => m.get_min().map(|x| ptr::from_ref(x).addr()),
        _ => None,
    }
}

fn shared(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(x), Value::List(y)) => x.ptr_eq(y),
        (Value::Map(x), Value::Map(y)) => x.ptr_eq(y),
        _ => false,
    }
}

// A repeated allocation or deep tree uses the flat table. This bounds traversal of shared DAGs and keeps source
// comfortably below the reader's nesting limit, including quote prefixes.
fn literal(v: &Value, depth: usize, seen: &mut HashSet<usize>) -> bool {
    if depth > 48 || allocation(v).is_some_and(|p| !seen.insert(p)) {
        return false;
    }
    match v {
        Value::Symbol(name) => !name.starts_with('\0'),
        Value::Number(_) | Value::String(_) => true,
        Value::List(xs) => xs.iter().all(|x| literal(x, depth + 1, seen)),
        Value::Map(xs) => xs
            .iter()
            .all(|(k, v)| literal(k, depth + 1, seen) && literal(v, depth + 1, seen)),
        _ => false,
    }
}

fn simple(v: &Value) -> Option<Value> {
    if !literal(v, 0, &mut HashSet::new()) {
        return None;
    }
    Some(match v {
        Value::Symbol(_) => quote(v.clone()),
        Value::List(xs) if !xs.is_empty() => quote(v.clone()),
        _ => v.clone(),
    })
}

#[derive(Default)]
struct Graph {
    local_identity: bool,
    values: Vec<Value>,
    functions: HashMap<u64, usize>,
    gensyms: HashMap<String, usize>,
    collections: HashMap<usize, Vec<usize>>,
    faults: HashMap<*const crate::eval::Invocation, usize>,
}

// r[impl writer.source] r[impl writer.closures]
pub(super) fn source(value: &Value) -> Result<Value, Fault> {
    if let Some(form) = simple(value) {
        return Ok(form);
    }
    if let Value::Function(f) = value
        && f.locals.is_empty()
        && f.supplied.is_empty()
    {
        let code = f.source_form();
        if literal(&code, 0, &mut HashSet::new()) {
            return Ok(code);
        }
    }
    let mut graph = Graph::default();
    let root = graph.expr(value)?;
    if graph.values.is_empty() {
        return Ok(root);
    }
    let mut defs = Vec::new();
    while let Some(value) = graph.values.get(defs.len()).cloned() {
        defs.push(graph.definition(value)?);
    }
    // Creation order is observable through <= and ordered maps, independent of first encounter in the graph.
    set_ranks(graph.functions, &mut defs);
    set_ranks(graph.gensyms, &mut defs);
    Ok(tagged("restore-value", [Value::list(defs), root]))
}

// Comparison tokens are process-local. Stop at opaque values and use their actual identity rather
// than allocating the relative ranks used for portable state files.
pub(in crate::eval) fn identity_source(value: &Value) -> Result<String, Fault> {
    let mut graph = Graph {
        local_identity: true,
        ..Graph::default()
    };
    let root = graph.expr(value)?;
    let mut defs = Vec::new();
    while let Some(v) = graph.values.get(defs.len()).cloned() {
        defs.push(graph.definition(v)?);
    }
    Ok(crate::print(&Value::list([root, Value::list(defs)])))
}

fn set_ranks<K: Ord>(identities: HashMap<K, usize>, defs: &mut [Value]) {
    let mut entries: Vec<_> = identities.into_iter().collect();
    entries.sort_unstable();
    for (rank, (_, i)) in entries.into_iter().enumerate() {
        if let Value::List(fields) = &mut defs[i] {
            fields.set(1, Value::num(rank as f64));
        }
    }
}

impl Graph {
    // r[impl writer.host-symbol] r[impl writer.identity]
    fn expr(&mut self, value: &Value) -> Result<Value, Fault> {
        if self.local_identity {
            let opaque = match value {
                Value::Function(f) => Some(("function", f.id().to_string())),
                Value::Symbol(s) if s.starts_with('\0') => Some(("gensym", s.clone())),
                Value::Volatile(job) => Some((
                    "invocation",
                    format!("{}:{}", job.id, job.terminal().is_some()),
                )),
                Value::External(name, _) | Value::Settling(name, _) => {
                    Some(("external", name.clone()))
                }
                Value::Native(name, _) | Value::PreviewNative(name, _) => {
                    Some(("native", name.clone()))
                }
                _ => None,
            };
            if let Some((tag, id)) = opaque {
                return Ok(tagged(tag, [Value::String(id)]));
            }
        }
        let next = self.values.len();
        let id = match value {
            Value::Source(form) => return self.expr(form),
            // r[impl volatile.snapshot]
            Value::Volatile(invocation) => match invocation.terminal() {
                Some(Ok(value)) => return self.expr(&value),
                _ => *self
                    .faults
                    .entry(std::rc::Rc::as_ptr(invocation))
                    .or_insert(next),
            },
            Value::Native(name, _)
            | Value::PreviewNative(name, _)
            | Value::External(name, _)
            | Value::Settling(name, _) => {
                if name.starts_with('\0') {
                    return Err("reserved host binding name".into());
                }
                return Ok(Value::sym(name));
            }
            Value::Symbol(s) if s.starts_with('\0') => {
                *self.gensyms.entry(s.clone()).or_insert(next)
            }
            Value::Function(f) => *self.functions.entry(f.id()).or_insert(next),
            Value::Symbol(_) => return Ok(quote(value.clone())),
            Value::List(xs) if !xs.is_empty() => self.container_id(value, next),
            Value::Map(xs) if !xs.is_empty() => self.container_id(value, next),
            _ => return Ok(value.clone()),
        };
        if id == next {
            self.values.push(value.clone());
        }
        Ok(tagged("ref", [Value::num(id as f64)]))
    }

    fn container_id(&mut self, v: &Value, next: usize) -> usize {
        let Some(key) = allocation(v) else {
            return next;
        };
        let versions = self.collections.entry(key).or_default();
        if let Some(&index) = versions.iter().find(|&&i| shared(v, &self.values[i])) {
            return index;
        }
        versions.push(next);
        next
    }

    fn definition(&mut self, value: Value) -> Result<Value, Fault> {
        let def = match value {
            Value::Volatile(invocation) => {
                let reason = match invocation.terminal() {
                    Some(Err(reason)) => reason,
                    None => "volatile invocation interrupted by restart".to_owned(),
                    Some(Ok(_)) => return Err("invocation changed during snapshot".into()),
                };
                tagged("fault", [Value::String(reason)])
            }
            Value::List(xs) => tagged(
                "list",
                xs.iter()
                    .map(|x| self.expr(x))
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            Value::Map(xs) => {
                let mut entries = Vec::new();
                for (k, v) in xs {
                    entries.extend([self.expr(&k)?, self.expr(&v)?]);
                }
                tagged("map", entries)
            }
            Value::Symbol(name) => {
                let (_, prefix) = name.split_once(':').ok_or("invalid generated symbol")?;
                tagged("gensym", [Value::num(0.), Value::String(prefix.into())])
            }
            Value::Function(f) => {
                let code = f.source_form();
                let code = match simple(&code) {
                    Some(literal) => literal,
                    None => self.expr(&code)?,
                };
                let mut frames = Vec::new();
                for frame in f.locals.inner_first().collect::<Vec<_>>().into_iter().rev() {
                    let mut bindings = Vec::new();
                    for (name, v) in frame.source_bindings()? {
                        bindings.extend([self.expr(&name)?, self.expr(&v)?]);
                    }
                    frames.push(Value::list(bindings));
                }
                let supplied = f
                    .supplied
                    .iter()
                    .map(|v| self.expr(v))
                    .collect::<Result<Vec<_>, _>>()?;
                tagged(
                    "closure",
                    [
                        Value::num(0.),
                        code,
                        Value::list(frames),
                        Value::list(supplied),
                    ],
                )
            }
            _ => unreachable!(),
        };
        Ok(def)
    }
}

// A bounded window keeps old allocations alive so recycled pointers cannot alias old node IDs.
// A new process or new epoch starts with an empty identity cache; revision numbers namespace its IDs.
#[derive(Default)]
pub struct RevisionEncoder {
    graph: Graph,
    epoch: usize,
}

pub struct Revision {
    pub epoch: usize,
    pub root: Value,
    pub definitions: Vec<(usize, Value)>,
    pub pending: Vec<std::rc::Weak<crate::eval::Invocation>>,
}

impl RevisionEncoder {
    pub fn encode(&mut self, rev: usize, scope: &super::Scope) -> Result<Revision, Fault> {
        if rev.saturating_sub(self.epoch) >= 64
            || self.graph.values.len() >= 16_384
            || self.graph.values.is_empty()
        {
            self.graph = Graph::default();
            self.epoch = rev;
        }
        let mut id = self.graph.values.len();
        let root = self.graph.expr(&scope.state_value())?;
        let mut definitions = Vec::new();
        let mut pending = Vec::new();
        while let Some(v) = self.graph.values.get(id).cloned() {
            let mut def = self.graph.definition(v.clone())?;
            let Value::List(fields) = &mut def else {
                unreachable!()
            };
            match &v {
                // Use the host's creation order. Only relative order must survive a reload.
                Value::Function(f) => {
                    fields.set(1, Value::String(format!("{:016x}", f.id())));
                }
                Value::Symbol(s) => {
                    fields.set(1, Value::String(s.clone()));
                }
                Value::Volatile(job) if job.terminal().is_none() => {
                    pending.push(std::rc::Rc::downgrade(job))
                }
                _ => {}
            }
            definitions.push((id, def));
            id += 1;
        }
        Ok(Revision {
            epoch: self.epoch,
            root,
            definitions,
            pending,
        })
    }
}
