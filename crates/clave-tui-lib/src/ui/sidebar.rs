//! The chat tree: groups, chat leaves, and a selection that outlives updates.
use clave_lang::Value;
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
    // r[impl tui.sidebar]
    pub fn update(&mut self, roots: Vec<Node>) {
        self.roots = roots;
        if self.selected.as_ref().is_none_or(|s| !self.contains(s)) {
            self.selected = self.rows().first().map(|row| row.selection.clone());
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
            Selection::Group(_) => None,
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

    // r[impl tui.sidebar]
    fn contains(&self, selection: &Selection) -> bool {
        self.rows().iter().any(|row| &row.selection == selection)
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
}
