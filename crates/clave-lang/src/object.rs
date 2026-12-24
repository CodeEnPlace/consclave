//! Locks belong to object entries. Persistent copies retain them.
use crate::{Fault, PublicKey, Value};
use im::OrdMap;

#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Object {
    pub entries: OrdMap<Value, Value>,
    pub owners: OrdMap<Value, PublicKey>,
}

#[derive(Clone, Copy, Default)]
pub struct Authority {
    pub caller: Option<PublicKey>,
    pub admin: Option<PublicKey>,
}

impl Authority {
    pub fn permits(self, owner: PublicKey) -> bool {
        self.caller == Some(owner) || self.caller.is_some() && self.caller == self.admin
    }
}

impl From<OrdMap<Value, Value>> for Object {
    fn from(entries: OrdMap<Value, Value>) -> Self {
        Self {
            entries,
            ..Self::default()
        }
    }
}

impl Object {
    pub fn owner(&self, path: &[Value]) -> Result<Option<PublicKey>, Fault> {
        let (key, rest) = path.split_first().ok_or("expected an object key")?;
        if let Some(owner) = self.owners.get(key) {
            return Ok(Some(*owner));
        }
        if rest.is_empty() {
            return Ok(None);
        }
        let Some(Value::Map(child)) = self.entries.get(key) else {
            return Err("expected an object on lock path".into());
        };
        child.owner(rest)
    }

    pub fn set(&mut self, key: Value, mut value: Value, who: Authority) -> Result<(), Fault> {
        self.check(&key, who)?;
        if let Some(old) = self.entries.get(&key) {
            preserve(old, &mut value, who)?;
        }
        self.entries.insert(key, value);
        Ok(())
    }

    fn check(&self, key: &Value, who: Authority) -> Result<(), Fault> {
        if let Some(owner) = self.owners.get(key)
            && !who.permits(*owner)
        {
            return Err(format!("key locked by {owner}"));
        }
        Ok(())
    }

    pub fn lock(&mut self, path: &[Value], who: Authority, lock: bool) -> Result<(), Fault> {
        let (key, rest) = path.split_first().ok_or("expected an object key")?;
        self.check(key, who)?;
        if rest.is_empty() {
            if !self.entries.contains_key(key) {
                return Err("missing key".into());
            }
            if lock {
                self.owners
                    .insert(key.clone(), who.caller.ok_or("missing caller identity")?);
            } else {
                self.owners.remove(key);
            }
        } else {
            let Some(Value::Map(child)) = self.entries.get_mut(key) else {
                return Err("expected an object on lock path".into());
            };
            child.lock(rest, who, lock)?;
        }
        Ok(())
    }
}

// An ancestor replacement cannot silently drop a descendant's lock.
fn preserve(old: &Value, new: &mut Value, who: Authority) -> Result<(), Fault> {
    if old == new {
        return Ok(());
    }
    match old {
        Value::Map(before) => {
            for (k, v) in &before.entries {
                let after = match new {
                    Value::Map(obj) => Some(obj),
                    _ => None,
                };
                if let Some(owner) = before.owners.get(k)
                    && !who.permits(*owner)
                {
                    let obj = after.ok_or("replacement removes locked entry")?;
                    if obj.entries.get(k) != Some(v) {
                        return Err(format!("key locked by {owner}"));
                    }
                    obj.owners.insert(k.clone(), *owner);
                } else if let Some(object) = after
                    && let Some(target) = object.entries.get_mut(k)
                {
                    preserve(v, target, who)?;
                    if let Some(owner) = before.owners.get(k) {
                        object.owners.insert(k.clone(), *owner);
                    }
                } else if protected(v, who) {
                    return Err("replacement removes locked entry".into());
                }
            }
        }
        Value::List(xs) => {
            for (i, v) in xs.iter().enumerate() {
                if let Value::List(ys) = new
                    && let Some(y) = ys.get_mut(i)
                {
                    preserve(v, y, who)?;
                } else if protected(v, who) {
                    return Err("replacement removes locked entry".into());
                }
            }
        }
        _ => {}
    }
    Ok(())
}
fn protected(v: &Value, who: Authority) -> bool {
    match v {
        Value::Map(o) => {
            o.owners.values().any(|owner| !who.permits(*owner))
                || o.entries.values().any(|v| protected(v, who))
        }
        Value::List(xs) => xs.iter().any(|v| protected(v, who)),
        _ => false,
    }
}
