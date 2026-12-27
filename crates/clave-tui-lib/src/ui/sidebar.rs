//! The chat tree: groups, chat leaves, and a selection that outlives updates.
use clave_lang::{Value, print};
use std::collections::HashSet;

// r[impl tui.sidebar]
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Group {
        key: String,
        label: String,
        children: Vec<Node>,
    },
    Chat {
        mind: String,
        label: String,
    },
}

// r[impl tui.sidebar]
/// What the selection is attached to.
///
/// r[tui.sidebar] requires selection to follow the mind ID across tree updates, so the cursor is stored as
/// an identity rather than as a row number: a tree that gains or loses rows above the selection leaves it on
/// the same conversation. Groups are addressed by their stable key for the same reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    NewMind,
    Group(String),
    Chat(String),
}

// r[impl tui.sidebar]
#[derive(Debug, Default)]
pub struct Tree {
    pub roots: Vec<Node>,
    collapsed: HashSet<String>,
    selected: Option<Selection>,
}

// r[impl tui.sidebar]
/// One drawable line: how deep it sits, what it says, and what selecting it means.
pub struct Row<'a> {
    pub depth: usize,
    pub label: &'a str,
    pub selection: Selection,
    pub expandable: bool,
    pub expanded: bool,
}

// r[impl tui.sidebar]
/// Read `(tui/sidebar)`. Groups and chats are tagged lists.
///
/// A malformed node is skipped rather than failing the whole tree: the sidebar is the only way to reach any
/// conversation, so one bad entry must not hide the rest.
pub fn read(value: &Value) -> Vec<Node> {
    let Value::List(items) = value else {
        return Vec::new();
    };
    items.iter().filter_map(node).collect()
}

// r[impl tui.sidebar]
fn node(value: &Value) -> Option<Node> {
    let Value::List(parts) = value else {
        return None;
    };
    match (
        parts.front()?,
        parts.get(1)?,
        parts.get(2)?,
        parts.get(3),
        parts.len(),
    ) {
        (Value::Symbol(tag), Value::String(key), Value::String(label), Some(children), 4)
            if tag == "group" =>
        {
            Some(Node::Group {
                key: key.clone(),
                label: label.clone(),
                children: read(children),
            })
        }
        (Value::Symbol(tag), Value::String(mind), Value::String(label), None, 3)
            if tag == "chat" =>
        {
            Some(Node::Chat {
                mind: mind.clone(),
                label: label.clone(),
            })
        }
        _ => None,
    }
}

// r[impl tui.sidebar]
impl Tree {
    /// Replace the tree, keeping the selection on the same mind ID or group key.
    ///
    /// r[tui.tree-order] lets L put the selected row inside a group that is collapsed, and the move arrives
    /// back here as an ordinary tree update. Being hidden is not the same as being gone, so a selection the
    /// tree still holds keeps the cursor and opens the groups it now sits under.
    // r[impl tui.sidebar]
    pub fn update(&mut self, roots: Vec<Node>) {
        self.roots = roots;
        if self.selected == Some(Selection::NewMind) {
            return;
        }
        let found = self
            .selected
            .clone()
            .and_then(|selection| path(&self.roots, &selection));
        match found {
            Some(path) => {
                for key in ancestors(&self.roots, &path) {
                    self.collapsed.remove(&key);
                }
            }
            None => self.selected = self.rows().first().map(|row| row.selection.clone()),
        }
    }

    // r[impl tui.sidebar]
    pub fn has_chat(&self, mind: &str) -> bool {
        // r[impl tui.sidebar]
        fn contains(nodes: &[Node], mind: &str) -> bool {
            nodes.iter().any(|node| match node {
                Node::Chat { mind: id, .. } => id == mind,
                Node::Group { children, .. } => contains(children, mind),
            })
        }
        contains(&self.roots, mind)
    }

    // r[impl tui.sidebar]
    pub fn selected(&self) -> Option<&Selection> {
        self.selected.as_ref()
    }

    /// The selected conversation, if the selection is on one.
    // r[impl tui.sidebar]
    pub fn chat(&self) -> Option<&str> {
        match self.selected.as_ref()? {
            Selection::Chat(mind) => Some(mind),
            Selection::Group(_) | Selection::NewMind => None,
        }
    }

    /// Point the selection at a mind ID whether or not the tree currently shows it.
    // r[impl tui.sidebar]
    pub fn select(&mut self, mind: &str) {
        self.selected = Some(Selection::Chat(mind.to_owned()));
    }

    /// Visible rows, depth-first, with collapsed groups hiding their descendants.
    // r[impl tui.sidebar]
    pub fn rows(&self) -> Vec<Row<'_>> {
        let mut rows = Vec::new();
        self.walk(&self.roots, 0, &mut rows);
        rows.push(Row {
            depth: 0,
            label: "New Mind",
            selection: Selection::NewMind,
            expandable: false,
            expanded: false,
        });
        rows
    }

    // r[impl tui.sidebar]
    fn walk<'a>(&'a self, nodes: &'a [Node], depth: usize, rows: &mut Vec<Row<'a>>) {
        for node in nodes {
            match node {
                Node::Group {
                    key,
                    label,
                    children,
                } => {
                    let expanded = !self.collapsed.contains(key);
                    rows.push(Row {
                        depth,
                        label,
                        selection: Selection::Group(key.clone()),
                        expandable: true,
                        expanded,
                    });
                    if expanded {
                        self.walk(children, depth + 1, rows);
                    }
                }
                Node::Chat { mind, label } => rows.push(Row {
                    depth,
                    label,
                    selection: Selection::Chat(mind.clone()),
                    expandable: false,
                    expanded: false,
                }),
            }
        }
    }

    /// Move the selection by whole visible rows.
    // r[impl tui.sidebar]
    pub fn step(&mut self, delta: isize) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let current = rows
            .iter()
            .position(|row| Some(&row.selection) == self.selected.as_ref())
            .unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, rows.len() as isize - 1) as usize;
        self.selected = Some(rows[next].selection.clone());
    }

    // r[impl tui.modes]
    pub fn horizontal(&mut self, right: bool) {
        let rows = self.rows();
        let Some(i) = rows
            .iter()
            .position(|r| Some(&r.selection) == self.selected.as_ref())
        else {
            return;
        };
        let row = &rows[i];
        if row.expandable && row.expanded != right {
            self.toggle();
        } else {
            let target = if right {
                rows.get(i + 1).filter(|next| next.depth > row.depth)
            } else {
                rows[..i].iter().rev().find(|prev| prev.depth < row.depth)
            };
            if let Some(target) = target {
                self.selected = Some(target.selection.clone());
            }
        }
    }

    /// Collapse or expand the selected group. r[tui.sidebar] allows this at any depth.
    // r[impl tui.sidebar]
    pub fn toggle(&mut self) {
        if let Some(Selection::Group(key)) = self.selected.clone()
            && !self.collapsed.remove(&key)
        {
            self.collapsed.insert(key);
        }
    }

    /// What a selected group shows instead of a transcript: the labels of its direct children, in order.
    ///
    /// An unknown key is an empty preview rather than a fault: the drawn selection can name a group the
    /// latest tree no longer has.
    // r[impl tui.tree-order]
    pub fn group_preview(&self, key: &str) -> Vec<&str> {
        group(&self.roots, key)
            .unwrap_or_default()
            .iter()
            .map(|node| match node {
                Node::Group { label, .. } | Node::Chat { label, .. } => label.as_str(),
            })
            .collect()
    }

    /// The mutation that moves the selection: `J`/`K` among siblings, `H` out of the group, `L` into the
    /// group above. `None` when the move has nowhere to go, so an edge keystroke writes nothing.
    ///
    /// r[tui.tree-order] says other clients observe the saved order, so the move cannot be a local edit of
    /// `roots`: it names the tree it was computed against and lets the kernel refuse it if that tree has
    /// moved on. Collapsed groups are irrelevant here — a move is between siblings of the model, not between
    /// drawn rows, so folding a group away cannot change where J lands.
    // r[impl tui.tree-order]
    pub fn reorder_form(&self, direction: char) -> Option<String> {
        // A duplicated row identity makes the saved order ambiguous for every client.
        // r[impl tui.tree-order]
        fn unique<'a>(nodes: &'a [Node], seen: &mut HashSet<(bool, &'a str)>) -> bool {
            nodes.iter().all(|node| match node {
                Node::Chat { mind, .. } => seen.insert((false, mind)),
                Node::Group { key, children, .. } => {
                    seen.insert((true, key)) && unique(children, seen)
                }
            })
        }
        if !unique(&self.roots, &mut HashSet::new()) {
            return None;
        }
        let path = path(&self.roots, self.selected.as_ref()?)?;
        let (&index, parent) = path.split_last()?;
        let mut roots = self.roots.clone();
        match direction {
            'J' | 'K' => {
                let target = if direction == 'J' {
                    index + 1
                } else {
                    index.checked_sub(1)?
                };
                let siblings = container(&mut roots, parent);
                if target >= siblings.len() {
                    return None;
                }
                siblings.swap(index, target);
            }
            'H' => {
                let (&parent_index, grandparent) = parent.split_last()?;
                let node = container(&mut roots, parent).remove(index);
                container(&mut roots, grandparent).insert(parent_index + 1, node);
            }
            'L' => {
                let previous = index.checked_sub(1)?;
                let siblings = container(&mut roots, parent);
                if !matches!(siblings.get(previous), Some(Node::Group { .. })) {
                    return None;
                }
                let node = siblings.remove(index);
                let Node::Group { children, .. } = &mut siblings[previous] else {
                    unreachable!("just checked")
                };
                children.push(node);
            }
            _ => return None,
        }
        Some(format!(
            "(if (= ((fn (walk) (walk walk (tui/ordered-sidebar)))
                (fn (walk nodes) (map (fn (node) (if (= (first node) 'group)
                    (list 'group (get node 1) (walk walk (get node 3)))
                    (list 'chat (get node 1)))) nodes))) '{})
               (if (tui/stock-tree?) {} (begin (let tui/order '{}) 'ok)) (get {{}} 'sidebar-moved-under-the-edit))",
            print(&skeleton(&self.roots)),
            placement_form(&roots, self.selected.as_ref()?),
            print(&skeleton(&roots))
        ))
    }
}

/// Where a selection sits, as the index at each level from the roots down.
// r[impl tui.tree-order]
fn path(nodes: &[Node], selection: &Selection) -> Option<Vec<usize>> {
    for (index, node) in nodes.iter().enumerate() {
        let found = match node {
            Node::Group { key, children, .. } => {
                if selection == &Selection::Group(key.clone()) {
                    Some(Vec::new())
                } else {
                    path(children, selection)
                }
            }
            Node::Chat { mind, .. } => (selection == &Selection::Chat(mind.clone())).then(Vec::new),
        };
        if let Some(mut below) = found {
            below.insert(0, index);
            return Some(below);
        }
    }
    None
}

/// The keys of the groups a path passes through on its way down.
// r[impl tui.tree-order]
fn ancestors(nodes: &[Node], path: &[usize]) -> Vec<String> {
    let mut keys = Vec::new();
    let mut current = nodes;
    for &index in path.iter().take(path.len().saturating_sub(1)) {
        let Node::Group { key, children, .. } = &current[index] else {
            break;
        };
        keys.push(key.clone());
        current = children;
    }
    keys
}

/// The sibling list a path of group indices leads into.
// r[impl tui.tree-order]
fn container<'a>(nodes: &'a mut Vec<Node>, path: &[usize]) -> &'a mut Vec<Node> {
    let mut current = nodes;
    for &index in path {
        let Node::Group { children, .. } = &mut current[index] else {
            unreachable!("a path only descends through groups")
        };
        current = children;
    }
    current
}

/// A group's direct children, found by its stable key at any depth.
// r[impl tui.tree-order]
fn group<'a>(nodes: &'a [Node], key: &str) -> Option<&'a [Node]> {
    nodes.iter().find_map(|node| match node {
        Node::Group {
            key: found,
            children,
            ..
        } if found == key => Some(children.as_slice()),
        Node::Group { children, .. } => group(children, key),
        Node::Chat { .. } => None,
    })
}

/// The tree with its labels dropped: what `tui/order` saves and what a move is checked against.
///
/// Labels are presentation and belong to `(tui/sidebar)`, which an operator may rebind at any time; saving
/// them here would let a stale label fail an otherwise valid move.
// r[impl tui.tree-order]
fn skeleton(nodes: &[Node]) -> Value {
    Value::list(nodes.iter().map(|node| match node {
        Node::Group { key, children, .. } => Value::list([
            Value::sym("group"),
            Value::String(key.clone()),
            skeleton(children),
        ]),
        Node::Chat { mind, .. } => Value::list([Value::sym("chat"), Value::String(mind.clone())]),
    }))
}

/// Apply placement in one kernel evaluation so a stale tree or a denied transcript write rolls back the whole move.
// r[impl tui.sidebar-metadata]
fn placement_form(nodes: &[Node], selected: &Selection) -> String {
    // r[impl tui.sidebar-metadata]
    fn collect(nodes: &[Node], path: &mut Vec<Value>, placements: &mut Vec<Value>) {
        for node in nodes {
            match node {
                Node::Group {
                    key,
                    label,
                    children,
                } => {
                    path.push(Value::String(
                        if key == "minds" { key } else { label }.clone(),
                    ));
                    collect(children, path, placements);
                    path.pop();
                }
                Node::Chat { mind, .. } => placements.push(Value::list([
                    Value::String(mind.clone()),
                    Value::list(path.iter().cloned()),
                    Value::num(placements.len() as f64),
                ])),
            }
        }
    }
    let mut placements = Vec::new();
    collect(nodes, &mut Vec::new(), &mut placements);
    let preferred = if let Selection::Chat(id) = selected {
        let index = placements.iter().position(|p| matches!(p, Value::List(parts) if parts.front() == Some(&Value::String(id.clone())))).expect("selected chat retained by move");
        let neighbor = |index: Option<usize>| match index.and_then(|i| placements.get(i)) {
            Some(Value::List(parts)) => parts[0].clone(),
            _ => Value::sym("false"),
        };
        Value::list([
            placements[index].clone(),
            neighbor(index.checked_sub(1)),
            neighbor(Some(index + 1)),
        ])
    } else {
        Value::sym("false")
    };
    format!(
        "(eval ({} (tui/stock-rows (tui/base-tree)) '{} '{}))",
        include_str!("../placement.cl"),
        print(&Value::list(placements)),
        print(&preferred)
    )
}
