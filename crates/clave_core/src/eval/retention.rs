//! Recursive groups store weak links to initializing groups. Escaping values anchor their dependencies.

use super::{
    Function,
    scope::{Group, GroupLink},
};
use crate::Value;
use im::{OrdMap, Vector};
use std::{collections::HashMap, rc::Rc};

type CollectionMemo<C> = HashMap<*const Value, Vec<(C, Option<C>)>>;

#[derive(Default)]
pub(super) struct Relink<'a> {
    owner: Option<&'a Group>,
    links: HashMap<u64, GroupLink>,
    functions: HashMap<*const Function, Option<Value>>,
    lists: CollectionMemo<Vector<Value>>,
    maps: CollectionMemo<OrdMap<Value, Value>>,
}

impl<'a> Relink<'a> {
    pub(super) fn store(owner: &'a Group) -> Self {
        Self {
            owner: Some(owner),
            ..Self::default()
        }
    }

    pub(super) fn restore() -> Self {
        Self::default()
    }

    pub(super) fn link(&mut self, link: &GroupLink) -> Option<GroupLink> {
        if self.owner.is_none() && matches!(link, GroupLink::Live { .. }) {
            return None;
        }
        let group = link.group()?;
        let next = self
            .links
            .entry(group.id)
            .or_insert_with(|| match self.owner {
                Some(owner) => owner.store_link(group),
                None => group.restore_link(),
            });
        if std::mem::discriminant(link) == std::mem::discriminant(next) {
            return None;
        }
        Some(next.clone())
    }

    pub(super) fn value(&mut self, value: &Value) -> Option<Value> {
        match value {
            Value::Function(function) => {
                let identity = Rc::as_ptr(function);
                if let Some(changed) = self.functions.get(&identity) {
                    return changed.clone();
                }
                let changed = function
                    .relink(self)
                    .map(|function| Value::Function(Rc::new(function)));
                self.functions.insert(identity, changed.clone());
                changed
            }
            Value::Source(form) => self.value(&form.value).map(|value| {
                Value::Source(Rc::new(crate::SourceForm {
                    value,
                    identity: form.identity.clone(),
                }))
            }),
            Value::List(list) => self.list(list).map(|values| {
                Value::List(crate::List {
                    identity: list.identity.clone(),
                    values: Rc::new(values),
                })
            }),
            Value::Map(map) => self.map(map).map(Value::Map),
            _ => None,
        }
    }

    pub(super) fn list(&mut self, list: &Vector<Value>) -> Option<Vector<Value>> {
        let key = list
            .front()
            .filter(|_| !list.is_inline())
            .map(std::ptr::from_ref);
        if let Some(entries) = key.and_then(|key| self.lists.get(&key))
            && let Some((_, changed)) = entries.iter().find(|(original, _)| original.ptr_eq(list))
        {
            return changed.clone();
        }
        let mut changed = None;
        for (index, value) in list.iter().enumerate() {
            if let Some(value) = self.value(value) {
                changed
                    .get_or_insert_with(|| list.clone())
                    .set(index, value);
            }
        }
        if let Some(key) = key {
            self.lists
                .entry(key)
                .or_default()
                .push((list.clone(), changed.clone()));
        }
        changed
    }

    pub(super) fn map(&mut self, map: &OrdMap<Value, Value>) -> Option<OrdMap<Value, Value>> {
        let key = map.iter().next().map(|(key, _)| std::ptr::from_ref(key));
        if let Some(entries) = key.and_then(|key| self.maps.get(&key))
            && let Some((_, changed)) = entries.iter().find(|(original, _)| original.ptr_eq(map))
        {
            return changed.clone();
        }
        let mut changed = None;
        for (key, value) in map {
            let next_key = self.value(key);
            let next_value = self.value(value);
            if next_key.is_some() || next_value.is_some() {
                let next = changed.get_or_insert_with(|| map.clone());
                if next_key.is_some() {
                    next.remove(key);
                }
                next.insert(
                    next_key.unwrap_or_else(|| key.clone()),
                    next_value.unwrap_or_else(|| value.clone()),
                );
            }
        }
        if let Some(key) = key {
            self.maps
                .entry(key)
                .or_default()
                .push((map.clone(), changed.clone()));
        }
        changed
    }
}
