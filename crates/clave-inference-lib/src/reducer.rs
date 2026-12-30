//! Limit a tool result by replacing a whole depth with lookups into its durable original.
use clave_lang::{Object, Value, print, read, source::quoted};
use std::{convert::Infallible, future::Future, ops::Range};

// r[impl minds.result-budget]
#[derive(Debug, PartialEq, Eq)]
pub enum Reduction {
    Fits { value: Value, depth: Option<usize> },
    Blocked,
}

// r[impl minds.result-budget]
/// A bounded fetch can return an entire subtree or just its addressable child slots.
/// Oversized means this node cannot be retained or expanded within the budget.
pub enum Node {
    Value(Value),
    List(usize),
    Map(Vec<Value>),
    Oversized,
}

// r[impl minds.result-budget]
/// Count exactly what the canonical printer emits, without expanding a shared tree past the limit.
pub fn printed_chars(value: &Value, limit: usize) -> Option<usize> {
    let mut remaining = limit;
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        let chars = match value {
            Value::List(items) => {
                if items.len() > remaining {
                    return None;
                }
                stack.extend(items);
                2usize.checked_add(items.len().saturating_sub(1))?
            }
            Value::Map(map) => {
                let fields = map.entries.len().checked_mul(2)?;
                if fields > remaining {
                    return None;
                }
                for (key, item) in &map.entries {
                    stack.push(key);
                    stack.push(item);
                }
                2usize.checked_add(fields.saturating_sub(1))?
            }
            Value::String(s) | Value::Symbol(s) if s.len().div_ceil(4) > remaining => return None,
            atom => print(atom).chars().count(),
        };
        remaining = remaining.checked_sub(chars)?;
    }
    Some(limit - remaining)
}

// r[impl minds.result-budget]
enum Shape {
    Pending,
    Atom(Value),
    List(Range<usize>),
    Map(Range<usize>, im::OrdMap<Value, clave_lang::PublicKey>),
}

// r[impl minds.result-budget]
struct Slot {
    parent: Option<usize>,
    key: Value,
    lookup_chars: Option<usize>,
    ready: Option<Value>,
    shape: Shape,
}

// r[impl minds.result-budget]
fn path(slots: &[Slot], mut index: usize) -> Vec<Value> {
    let mut path = Vec::new();
    while let Some(parent) = slots[index].parent {
        path.push(slots[index].key.clone());
        index = parent;
    }
    path.reverse();
    path
}

// r[impl minds.result-budget]
fn lookup(root: &Value, base: &[Value], suffix: Vec<Value>) -> Value {
    Value::list([
        Value::sym("get-deep"),
        root.clone(),
        quoted(Value::list(base.iter().cloned().chain(suffix))),
    ])
}

// r[impl minds.result-budget]
fn literal_chars(key: &Value, limit: usize) -> Option<usize> {
    let count = printed_chars(key, limit)?;
    let is_literal = read(&print(key)).is_ok_and(|parsed| parsed == *key);
    is_literal.then_some(count)
}

// r[impl minds.result-budget]
struct Plan<'a> {
    slots: Vec<Slot>,
    root: &'a Value,
    base: &'a [Value],
    limit: usize,
    /// Exact cost of retained syntax, counting each unresolved value as a one-character atom.
    minimum: usize,
}

// r[impl minds.result-budget]
impl Plan<'_> {
    // r[impl minds.result-budget]
    fn add_cost(&mut self, chars: usize) -> Option<()> {
        self.minimum = self.minimum.checked_add(chars)?;
        (self.minimum <= self.limit).then_some(())
    }

    // r[impl minds.result-budget]
    fn child(&mut self, parent: usize, key: Value, key_chars: Option<usize>, ready: Option<Value>) {
        let separator = usize::from(parent != 0 || !self.base.is_empty());
        let lookup_chars = self.slots[parent]
            .lookup_chars
            .and_then(|n| n.checked_add(separator)?.checked_add(key_chars?));
        self.slots.push(Slot {
            parent: Some(parent),
            key,
            lookup_chars,
            ready,
            shape: Shape::Pending,
        });
    }

    // r[impl minds.result-budget]
    fn expand(&mut self, parent: usize, node: Node) -> Option<()> {
        self.minimum -= 1;
        let start = self.slots.len();
        let shape = match node {
            Node::Oversized => return None,
            Node::List(count) => {
                self.list_cost(count)?;
                for i in 0..count {
                    self.child(
                        parent,
                        Value::num(i as f64),
                        Some(i.to_string().len()),
                        None,
                    );
                }
                Shape::List(start..self.slots.len())
            }
            Node::Map(keys) => {
                self.map_cost(keys.len())?;
                for key in keys {
                    self.map_child(parent, key, None)?;
                }
                Shape::Map(start..self.slots.len(), Default::default())
            }
            Node::Value(Value::List(items)) => {
                self.list_cost(items.len())?;
                for (i, value) in items.into_iter().enumerate() {
                    self.child(
                        parent,
                        Value::num(i as f64),
                        Some(i.to_string().len()),
                        Some(value),
                    );
                }
                Shape::List(start..self.slots.len())
            }
            Node::Value(Value::Map(map)) => {
                self.map_cost(map.entries.len())?;
                for (key, value) in map.entries {
                    self.map_child(parent, key, Some(value))?;
                }
                Shape::Map(start..self.slots.len(), map.owners)
            }
            Node::Value(value) => {
                self.add_cost(printed_chars(&value, self.limit - self.minimum)?)?;
                Shape::Atom(value)
            }
        };
        self.slots[parent].shape = shape;
        Some(())
    }

    // r[impl minds.result-budget]
    fn list_cost(&mut self, count: usize) -> Option<()> {
        self.add_cost(
            2usize
                .checked_add(count.saturating_sub(1))?
                .checked_add(count)?,
        )
    }

    // r[impl minds.result-budget]
    fn map_cost(&mut self, count: usize) -> Option<()> {
        let separators = count.checked_mul(2)?.saturating_sub(1);
        self.add_cost(2usize.checked_add(separators)?.checked_add(count)?)
    }

    // r[impl minds.result-budget]
    fn map_child(&mut self, parent: usize, key: Value, ready: Option<Value>) -> Option<()> {
        self.add_cost(printed_chars(&key, self.limit - self.minimum)?)?;
        let literal = literal_chars(&key, self.limit);
        self.child(parent, key, literal, ready);
        Some(())
    }

    // r[impl minds.result-budget]
    fn fits(&self, frontier: Range<usize>) -> bool {
        let mut left = self.limit - self.minimum;
        for i in frontier {
            let Some(lookup_cost) = self.slots[i].lookup_chars else {
                return false;
            };
            let Some(rest) = left.checked_sub(lookup_cost - 1) else {
                return false;
            };
            left = rest;
        }
        true
    }

    // r[impl minds.result-budget]
    fn finish(mut self, chosen: Range<usize>, depth: Option<usize>) -> Reduction {
        let mut values = vec![None; chosen.end];
        for index in (0..chosen.end).rev() {
            let value = if depth.is_some() && chosen.contains(&index) {
                lookup(self.root, self.base, path(&self.slots, index))
            } else {
                match std::mem::replace(&mut self.slots[index].shape, Shape::Pending) {
                    Shape::Atom(value) => value,
                    Shape::List(children) => {
                        Value::list(children.map(|i| values[i].take().unwrap()))
                    }
                    Shape::Map(children, owners) => Value::Map(Object {
                        entries: children
                            .map(|i| (self.slots[i].key.clone(), values[i].take().unwrap()))
                            .collect(),
                        owners,
                    }),
                    Shape::Pending => unreachable!("only complete levels are selected"),
                }
            };
            values[index] = Some(value);
        }
        Reduction::Fits {
            value: values[0].take().unwrap(),
            depth,
        }
    }
}

// r[impl minds.result-budget]
/// Inspect unresolved nodes breadth-first. The probe receives a relative path and the character budget.
/// Only the fixed syntax cost is monotonic: an intermediate level of lookups can be larger than a deeper one.
pub async fn reduce_with<E, F: Future<Output = Result<Node, E>>>(
    root: &Value,
    base_path: &[Value],
    max_chars: usize,
    mut inspect: impl FnMut(Vec<Value>, usize) -> F,
) -> Result<Reduction, E> {
    if max_chars == 0 {
        return Ok(Reduction::Blocked);
    }
    let lookup_chars = base_path
        .iter()
        .all(|key| literal_chars(key, max_chars).is_some())
        .then(|| printed_chars(&lookup(root, base_path, Vec::new()), max_chars))
        .flatten();
    let mut plan = Plan {
        slots: vec![Slot {
            parent: None,
            key: Value::list([]),
            lookup_chars,
            ready: None,
            shape: Shape::Pending,
        }],
        root,
        base: base_path,
        limit: max_chars,
        minimum: 1,
    };
    let mut frontier = 0..1;
    let mut depth = 0;
    let mut best = None;
    loop {
        if depth > 0 && plan.fits(frontier.clone()) {
            best = Some((frontier.clone(), depth));
        }
        let start = plan.slots.len();
        for index in frontier {
            let node = match plan.slots[index].ready.take() {
                Some(value) => Node::Value(value),
                None => inspect(path(&plan.slots, index), max_chars).await?,
            };
            if plan.expand(index, node).is_none() {
                return Ok(match best {
                    Some((cut, depth)) => plan.finish(cut, Some(depth)),
                    None => Reduction::Blocked,
                });
            }
        }
        frontier = start..plan.slots.len();
        if frontier.is_empty() {
            return Ok(plan.finish(frontier, None));
        }
        depth += 1;
    }
}

// r[impl minds.result-budget]
pub fn reduce(source: &Value, root: &Value, base_path: &[Value], max_chars: usize) -> Reduction {
    if printed_chars(source, max_chars).is_some() {
        return Reduction::Fits {
            value: source.clone(),
            depth: None,
        };
    }
    if !matches!(source, Value::List(_) | Value::Map(_)) {
        return Reduction::Blocked;
    }
    let reduced = reduce_with(root, base_path, max_chars, |_, _| {
        std::future::ready(Ok::<_, Infallible>(Node::Value(source.clone())))
    });
    use futures::FutureExt;
    reduced
        .now_or_never()
        .expect("an in-memory probe is ready")
        .unwrap()
}

#[cfg(test)]
// r[verify minds.result-budget]
mod tests {
    use super::*;
    use futures::executor::block_on;

    // r[verify minds.result-budget]
    #[test]
    fn shared_tree_does_not_need_to_expand_to_its_printed_size() {
        let mut tree = Value::String("x".repeat(1024));
        for _ in 0..48 {
            tree = Value::list([tree.clone(), tree]);
        }
        let root = Value::sym("archive");
        let id = Value::String("12345678".into());
        let reduced = reduce(&tree, &root, std::slice::from_ref(&id), 300);
        let Reduction::Fits {
            value,
            depth: Some(2),
        } = reduced
        else {
            panic!("expected the deepest fitting level")
        };
        assert!(print(&value).chars().count() <= 300);
        assert_eq!(printed_chars(&tree, 300), None);

        let mut probes = 0;
        let probed = block_on(reduce_with(&root, &[id], 300, |_, _| {
            probes += 1;
            std::future::ready(Ok::<_, Infallible>(Node::List(2)))
        }))
        .unwrap();
        assert_eq!(
            probed,
            Reduction::Fits {
                value,
                depth: Some(2)
            }
        );
        assert!(probes <= 300);
    }

    // r[verify minds.result-budget]
    #[test]
    fn too_many_siblings_or_an_atomic_root_block_without_fetching_children() {
        for node in [Node::List(usize::MAX), Node::Oversized] {
            let mut response = Some(node);
            let reduced = block_on(reduce_with(&Value::sym("archive"), &[], 64, |path, _| {
                assert!(path.is_empty());
                std::future::ready(Ok::<_, Infallible>(response.take().unwrap()))
            }))
            .unwrap();
            assert_eq!(reduced, Reduction::Blocked);
        }
    }
}
