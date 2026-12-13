use crate::Value;
use im::{OrdMap, Vector};
use std::{collections::HashMap, ptr};

// r[impl gc.shared-data]
#[derive(Default)]
pub(super) struct Collections {
    // Versions may share their first entry. Use it to find candidates and confirm with ptr_eq.
    // Retaining the handles keeps all remembered allocations alive for the mark phase.
    lists: HashMap<*const Value, Vec<Vector<Value>>>,
    maps: HashMap<*const (Value, Value), Vec<OrdMap<Value, Value>>>,
}

impl Collections {
    pub(super) fn push_list(&mut self, list: Vector<Value>, work: &mut Vec<Value>) {
        if list.is_inline() {
            work.extend(list);
            return;
        }
        let Some(first) = list.front() else { return };
        let versions = self.lists.entry(ptr::from_ref(first)).or_default();
        if versions.iter().any(|previous| previous.ptr_eq(&list)) {
            return;
        }
        work.extend(list.iter().cloned());
        versions.push(list);
    }

    pub(super) fn push_map(&mut self, map: OrdMap<Value, Value>, work: &mut Vec<Value>) {
        let Some(first) = map.get_min() else { return };
        let versions = self.maps.entry(ptr::from_ref(first)).or_default();
        if versions.iter().any(|previous| previous.ptr_eq(&map)) {
            return;
        }
        work.extend(
            map.iter()
                .flat_map(|(key, value)| [key.clone(), value.clone()]),
        );
        versions.push(map);
    }
}
