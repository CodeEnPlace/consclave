//! Compile published values into ordinary Clave expressions. Only repeated collections need names.
use clave_lang::{
    Object, Value,
    source::{quoted, tagged},
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub use crate::archive::load;

// r[impl archive.dump]
mod pretty;

// r[impl archive.dump]
#[derive(Default)]
struct Graph {
    nodes: Vec<Node>,
    collections: HashMap<*const Value, Vec<(Value, usize)>>,
    calls: HashMap<u64, usize>,
}

// r[impl archive.dump]
struct Node {
    value: Value,
    children: Vec<usize>,
    uses: usize,
}

// r[impl archive.dump]
impl Graph {
    // r[impl archive.dump]
    fn visit(&mut self, value: &Value, depth: usize) -> Result<usize, String> {
        if depth > 256 {
            return Err("archive value exceeds nesting limit".into());
        }
        // A shared first leaf alone does not establish that the collection roots are identical.
        let identity = match value {
            Value::List(xs) if !xs.is_inline() => xs.front(),
            Value::Map(obj) => obj.entries.get_min().map(|(k, _)| k),
            _ => None,
        }
        .map(std::ptr::from_ref);
        let prior = match value {
            Value::Volatile(call) => self.calls.get(&call.id()).copied(),
            _ => identity
                .and_then(|k| self.collections.get(&k))
                .and_then(|versions| {
                    versions
                        .iter()
                        .find(|(old, _)| match (old, value) {
                            (Value::List(a), Value::List(b)) => a.ptr_eq(b),
                            (Value::Map(a), Value::Map(b)) => {
                                a.entries.ptr_eq(&b.entries) && a.owners.ptr_eq(&b.owners)
                            }
                            _ => false,
                        })
                        .map(|(_, index)| *index)
                }),
        };
        if let Some(index) = prior {
            self.nodes[index].uses += 1;
            return Ok(index);
        }
        let mut children = Vec::new();
        let projected = match value {
            Value::Volatile(call) => {
                let sample = if call.finished() {
                    call.sample()
                        .map_err(|e| e.to_string())
                        .and_then(|v| v.ok_or_else(|| "missing terminal value".into()))
                } else {
                    Err("interrupted by archive".into())
                };
                let data = sample.unwrap_or_else(|why| tagged("error", [Value::String(why)]));
                let index = self.visit(&data, depth + 1)?;
                self.calls.insert(call.id(), index);
                return Ok(index);
            }
            Value::List(xs) => {
                for child in xs {
                    children.push(self.visit(child, depth + 1)?);
                }
                Value::list(children.iter().map(|&i| self.nodes[i].value.clone()))
            }
            Value::Map(map) => {
                validate_owners(map)?;
                let mut projected = Object::default();
                for (k, v) in &map.entries {
                    let key = self.visit(k, depth + 1)?;
                    let val = self.visit(v, depth + 1)?;
                    let projected_key = self.nodes[key].value.clone();
                    if projected
                        .entries
                        .insert(projected_key.clone(), self.nodes[val].value.clone())
                        .is_some()
                    {
                        return Err("map keys collide after archiving call results".into());
                    }
                    if let Some(owner) = map.owners.get(k) {
                        projected.owners.insert(projected_key, *owner);
                    }
                    children.extend([key, val]);
                }
                Value::Map(projected)
            }
            Value::Symbol(name) if name.starts_with('\0') => {
                return Err("a generated symbol has no ordinary source literal".into());
            }
            Value::Native(p) if !matches!(clave_lang::stock(p.name),Some(Value::Native(stock)) if std::ptr::eq(*stock,*p)) =>
            {
                return Err(format!("unregistered native {}", p.name));
            }
            atom => atom.clone(),
        };
        let index = self.nodes.len();
        self.nodes.push(Node {
            value: projected,
            children,
            uses: 1,
        });
        if let Some(k) = identity {
            self.collections
                .entry(k)
                .or_default()
                .push((value.clone(), index));
        }
        Ok(index)
    }
}

// r[impl archive.dump]
fn validate_owners(map: &Object) -> Result<(), String> {
    if map.owners.keys().any(|key| !map.entries.contains_key(key)) {
        return Err("archive lock has no matching entry".into());
    }
    Ok(())
}

// r[impl archive.dump]
/// Locks on ordinary named map paths can be applied after publishing all values. Locks inside lists,
/// keys, or other unaddressable positions are reconstructed on the scratch map before copying it.
fn detach_path_locks(
    value: &Value,
    path: &mut Vec<Value>,
    locks: &mut Vec<Value>,
    seen: &mut HashSet<*const Value>,
) -> Result<Option<Value>, String> {
    let Value::Map(map) = value else {
        return Ok(None);
    };
    validate_owners(map)?;
    if path.len() > 257 {
        return Err("archive value exceeds nesting limit".into());
    }
    if map
        .entries
        .get_min()
        .is_some_and(|(k, _)| !seen.insert(std::ptr::from_ref(k)))
    {
        return Ok(None);
    }
    let mut out = None;
    for (key, child) in &map.entries {
        if !matches!(
            key,
            Value::String(_) | Value::Number(_) | Value::Symbol(_) | Value::Blob(_)
        ) {
            continue;
        }
        path.push(key.clone());
        if let Some(v) = detach_path_locks(child, path, locks, seen)? {
            out.get_or_insert_with(|| map.clone())
                .entries
                .insert(key.clone(), v);
        }
        if let Some(owner) = map.owners.get(key) {
            locks.push(tagged(
                "lock-for",
                std::iter::once(Value::String(owner.to_string())).chain(path.iter().cloned()),
            ));
            out.get_or_insert_with(|| map.clone()).owners.remove(key);
        }
        path.pop();
    }
    Ok(out.map(Value::Map))
}

// r[impl archive.dump]
fn literal(value: &Value) -> Value {
    match value {
        Value::Symbol(_) => quoted(value.clone()),
        Value::List(xs) if !xs.is_empty() && !value.is_procedure() => quoted(value.clone()),
        _ => value.clone(),
    }
}

// r[impl archive.dump]
struct Expression {
    form: Value,
    literal: bool,
    height: usize,
}

// r[impl archive.dump]
fn expression(node: &Node, built: &[Expression]) -> Expression {
    let form = match &node.value {
        Value::Native(p) => Value::sym(p.name),
        Value::ExternalQuery(k) | Value::ExternalMutation(k) => tagged(
            if matches!(node.value, Value::ExternalQuery(_)) {
                "clave/external-query"
            } else {
                "clave/external-mutation"
            },
            [Value::String(k.to_string())],
        ),
        value
            if node.children.iter().all(|&i| built[i].literal)
                && !matches!(value, Value::Map(m) if !m.owners.is_empty()) =>
        {
            return Expression {
                form: literal(value),
                literal: true,
                height: node
                    .children
                    .iter()
                    .map(|&i| built[i].height + 1)
                    .max()
                    .unwrap_or(0),
            };
        }
        Value::List(_) => tagged("list", node.children.iter().map(|&i| built[i].form.clone())),
        Value::Map(_) => {
            let mut template = Object::default();
            for (n, pair) in node.children.as_chunks::<2>().0.iter().enumerate() {
                let [key, val] = [pair[0], pair[1]];
                // Different keys may be constructed with the same source shape.
                let k = tagged("do", [Value::num(n as f64), built[key].form.clone()]);
                template.entries.insert(
                    tagged("unquote", [k]),
                    tagged("unquote", [built[val].form.clone()]),
                );
            }
            tagged("quasiquote", [Value::Map(template)])
        }
        _ => unreachable!(),
    };
    Expression {
        form,
        literal: false,
        height: 1 + node
            .children
            .iter()
            .map(|&i| built[i].height)
            .max()
            .unwrap_or(0),
    }
}

// r[impl archive.dump]
fn bind(name: Value, value: Value) -> Value {
    tagged("let", [name, value])
}

// r[impl archive.dump]
fn staged_binding(name: Value, value: Value) -> Value {
    tagged(
        "list",
        [
            quoted(Value::sym("let")),
            quoted(name),
            tagged("list", [quoted(Value::sym("quote")), value]),
        ],
    )
}

// r[impl archive.dump]
// r[impl writer.source]
// r[impl writer.identity]
// r[impl writer.closures]
// r[impl writer.host-symbol]
// r[impl snapshot.values]
// r[impl volatile.snapshot]
pub fn save(root: &Object) -> Result<String, String> {
    root.validate_admin_keys().map_err(|e| e.to_string())?;
    let initial = clave_lang::initial();
    validate_owners(root)?;
    if initial
        .entries
        .keys()
        .any(|k| !root.entries.contains_key(k))
    {
        return Err("archive root is missing a stock binding".into());
    }
    let mut graph = Graph::default();
    let mut fields = BTreeMap::new();
    let mut path_locks = Vec::new();
    let mut paths_seen = HashSet::new();
    for (key, value) in &root.entries {
        let Value::Symbol(name) = key else {
            return Err("a global binding must have a symbol name".into());
        };
        if name.starts_with('\0') {
            return Err("a generated binding has no ordinary source literal".into());
        }
        if initial.entries.get(key) != Some(value) {
            let detached = detach_path_locks(
                value,
                &mut vec![key.clone()],
                &mut path_locks,
                &mut paths_seen,
            )?;
            fields.insert(
                name.clone(),
                graph.visit(detached.as_ref().unwrap_or(value), 0)?,
            );
        }
    }
    let scratch = Value::sym("filter");
    let global_scratch = graph
        .nodes
        .iter()
        .any(|n| matches!(&n.value,Value::Map(m) if !m.owners.is_empty()));
    if global_scratch && !fields.contains_key("filter") {
        let original = root
            .entries
            .get(&scratch)
            .ok_or("no scratch binding for locked map")?;
        fields.insert("filter".into(), graph.visit(original, 0)?);
    }
    let mut script = Vec::new();
    if global_scratch {
        script.push(bind(scratch.clone(), Value::Map(Object::default())));
    }
    let mut built = Vec::new();
    let mut locals = Vec::new();
    for (index, node) in graph.nodes.iter().enumerate() {
        let mut expr = expression(node, &built);
        let locks = match &node.value {
            Value::Map(m) if !m.owners.is_empty() => Some(&m.owners),
            _ => None,
        };
        // Keep constructor nesting well inside the evaluator budget on replay.
        if locks.is_some()
            || expr.height >= if expr.literal { 48 } else { 12 }
            || (node.uses > 1 && !node.children.is_empty())
        {
            let id = Value::num(index as f64);
            expr.form = if global_scratch {
                script.push(bind(
                    scratch.clone(),
                    tagged("set", [scratch.clone(), id.clone(), expr.form]),
                ));
                if let Some(owners) = locks {
                    for pair in node.children.as_chunks::<2>().0 {
                        if let Some(owner) = owners.get(&graph.nodes[pair[0]].value) {
                            let command = tagged(
                                "list",
                                [
                                    quoted(Value::sym("lock-for")),
                                    Value::String(owner.to_string()),
                                    quoted(scratch.clone()),
                                    id.clone(),
                                    built[pair[0]].form.clone(),
                                ],
                            );
                            script.push(tagged("eval", [command]));
                        }
                    }
                }
                tagged("get", [scratch.clone(), id])
            } else {
                let name = Value::sym(format!("archive/value-{index}"));
                locals.push(bind(name.clone(), expr.form));
                name
            };
            expr.literal = false;
            expr.height = 0;
        }
        built.push(expr);
    }
    // Restore application bindings while all native names still denote their stock functions.
    if !global_scratch && locals.is_empty() {
        let (overrides, ordinary): (BTreeMap<_, _>, _) = fields
            .into_iter()
            .partition(|(name, _)| clave_lang::stock(name).is_some());
        script.extend(
            ordinary
                .into_iter()
                .map(|(name, i)| bind(Value::sym(name), built[i].form.clone())),
        );
        fields = overrides;
    }
    let complex = global_scratch || !locals.is_empty() || fields.len() > 1;
    if complex {
        // Compute all values with pristine constructor bindings. The macro publishes literal results at top level.
        let mut writes = vec![quoted(Value::sym("do"))];
        if global_scratch {
            writes.push(quoted(bind(scratch, Value::list([]))));
        }
        writes.extend(
            fields
                .into_iter()
                .map(|(s, i)| staged_binding(Value::sym(s), built[i].form.clone())),
        );
        locals.push(tagged("list", writes));
        let procedure = tagged("macro", std::iter::once(Value::list([])).chain(locals));
        script.push(Value::list([procedure]));
    } else {
        script.extend(
            fields
                .into_iter()
                .map(|(s, i)| bind(Value::sym(s), built[i].form.clone())),
        );
    }
    script.extend(path_locks);
    for (name, owner) in &root.owners {
        script.push(tagged(
            "lock-for",
            [Value::String(owner.to_string()), name.clone()],
        ));
    }
    let dump = pretty::script(&script);
    clave_lang::read(&dump).map_err(|e| format!("archive cannot be read: {e}"))?;
    Ok(dump)
}

#[cfg(test)]
// r[verify archive.dump]
mod tests {
    use super::*;

    // r[verify archive.dump]
    #[test]
    fn enormous_shared_tree_replays_from_a_small_script() {
        let mut leaf = Value::num(1.);
        for _ in 0..44 {
            leaf = Value::list([leaf.clone(), leaf]);
        }
        let mut root = clave_lang::initial();
        root.entries.insert(Value::sym("data"), leaf.clone());
        let mut protected = Object::default();
        protected.entries.insert(Value::sym("x"), leaf);
        protected
            .owners
            .insert(Value::sym("x"), iroh::SecretKey::generate().public());
        root.entries.insert(
            Value::sym("protected"),
            Value::list([Value::Map(protected)]),
        );
        let script = save(&root).unwrap();
        assert!(script.len() < 20_000, "dump expanded a shared tree");
        let restored = load(&script).unwrap();
        let mut value = &restored.entries[&Value::sym("data")];
        for _ in 0..44 {
            let Value::List(xs) = value else {
                panic!("missing subtree")
            };
            assert_eq!(xs.len(), 2);
            value = &xs[0];
        }
        assert_eq!(value, &Value::num(1.));
    }

    // r[verify archive.dump]
    #[test]
    fn deepest_readable_list_replays_via_shallow_lexical_bindings() {
        let mut nested = Value::num(7.);
        for _ in 0..256 {
            nested = Value::list([nested]);
        }
        let mut root = clave_lang::initial();
        root.entries.insert(Value::sym("tree"), nested);
        let text = save(&root).unwrap();
        let restored = load(&text).unwrap();
        assert!(restored == root);
    }

    // r[verify archive.dump]
    #[test]
    fn locks_on_maps_inside_lists_and_map_keys_survive_scratch_reuse() {
        let owner = iroh::SecretKey::generate().public();
        let mut root = clave_lang::initial();
        let mut protected = Object::default();
        protected.entries.insert(Value::sym("item"), Value::num(4.));
        protected.owners.insert(Value::sym("item"), owner);
        let protected = Value::Map(protected);
        let mut outside = Object::default();
        outside
            .entries
            .insert(protected.clone(), Value::list([protected]));
        outside.entries.insert(Value::sym("inner"), Value::num(5.));
        outside.owners.insert(Value::sym("inner"), owner);
        root.entries.insert(Value::sym("tree"), Value::Map(outside));
        let script = save(&root).unwrap();
        let restored = load(&script).unwrap();
        assert!(restored == root);
    }

    // r[verify archive.dump]
    #[test]
    fn deep_or_unrepresentable_state_fails_at_dump_time() {
        let mut root = clave_lang::initial();
        let mut nested = Value::num(0.);
        for _ in 0..300 {
            nested = Value::list([nested]);
        }
        root.entries.insert(Value::sym("nested"), nested);
        assert!(save(&root).unwrap_err().contains("nesting"));
        assert!(save(&Object::default()).is_err());
    }
}
