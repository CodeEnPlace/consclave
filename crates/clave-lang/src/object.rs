//! Locks belong to object entries. Persistent copies retain them.
use crate::{Error, PublicKey, Value};
use im::OrdMap;

// r[impl locks.entries]
// r[impl value.persistence]
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Object {
    pub entries: OrdMap<Value, Value>,
    pub owners: OrdMap<Value, PublicKey>,
}

// r[impl locks.entries]
#[derive(Clone, Copy, Default)]
pub struct Authority {
    pub caller: Option<PublicKey>,
    pub is_admin: bool,
}

// r[impl locks.entries]
impl Authority {
    // r[impl locks.entries]
    pub fn permits(self, owner: PublicKey) -> bool {
        self.caller.is_some() && (self.caller == Some(owner) || self.is_admin)
    }
}

// r[impl locks.entries]
impl From<OrdMap<Value, Value>> for Object {
    // r[impl locks.entries]
    fn from(entries: OrdMap<Value, Value>) -> Self {
        Self {
            entries,
            ..Self::default()
        }
    }
}

// r[impl locks.entries]
impl Object {
    // r[impl locks.entries]
    // r[impl locks.owner]
    pub fn owner(&self, path: &[Value]) -> Result<Option<PublicKey>, Error> {
        let (key, rest) = path
            .split_first()
            .ok_or(Error::TypeMismatch("expected an object key"))?;
        if let Some(owner) = self.owners.get(key) {
            return Ok(Some(*owner));
        }
        if rest.is_empty() {
            return Ok(None);
        }
        let Some(Value::Map(child)) = self.entries.get(key) else {
            return Err(Error::TypeMismatch("expected an object on lock path"));
        };
        child.owner(rest)
    }

    // r[impl locks.entries]
    pub fn set(&mut self, key: Value, mut value: Value, who: Authority) -> Result<(), Error> {
        self.check(&key, who)?;
        if let Some(old) = self.entries.get(&key) {
            preserve(old, &mut value, who)?;
        }
        self.entries.insert(key, value);
        Ok(())
    }

    // r[impl locks.entries]
    fn check(&self, key: &Value, who: Authority) -> Result<(), Error> {
        if let Some(owner) = self.owners.get(key)
            && !who.permits(*owner)
        {
            return Err(Error::Locked(*owner));
        }
        Ok(())
    }

    // r[impl locks.entries]
    pub fn lock(&mut self, path: &[Value], who: Authority, lock: bool) -> Result<(), Error> {
        let owner = if lock {
            Some(who.caller.ok_or(Error::MissingIdentity)?)
        } else {
            None
        };
        self.assign_lock(path, who, owner)
    }

    // r[impl locks.for]
    pub(crate) fn assign_lock(
        &mut self,
        path: &[Value],
        who: Authority,
        owner: Option<PublicKey>,
    ) -> Result<(), Error> {
        let (key, rest) = path
            .split_first()
            .ok_or(Error::TypeMismatch("expected an object key"))?;
        self.check(key, who)?;
        if rest.is_empty() {
            if !self.entries.contains_key(key) {
                return Err(Error::MissingKey);
            }
            if let Some(owner) = owner {
                self.owners.insert(key.clone(), owner);
            } else {
                self.owners.remove(key);
            }
        } else {
            let Some(Value::Map(child)) = self.entries.get_mut(key) else {
                return Err(Error::TypeMismatch("expected an object on lock path"));
            };
            child.assign_lock(rest, who, owner)?;
        }
        Ok(())
    }
}

// An ancestor replacement cannot silently drop a descendant's lock.
// r[impl locks.entries]
pub(crate) fn preserve(old: &Value, new: &mut Value, who: Authority) -> Result<(), Error> {
    let unchanged = match (old, &*new) {
        (Value::List(a), Value::List(b)) => a.ptr_eq(b),
        (Value::Map(a), Value::Map(b)) => {
            a.entries.ptr_eq(&b.entries) && a.owners.ptr_eq(&b.owners)
        }
        _ => old == new,
    };
    if unchanged {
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
                    let obj = after.ok_or(Error::RemovesLockedEntry)?;
                    if obj.entries.get(k) != Some(v) {
                        return Err(Error::Locked(*owner));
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
                    return Err(Error::RemovesLockedEntry);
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
                    return Err(Error::RemovesLockedEntry);
                }
            }
        }
        _ => {}
    }
    Ok(())
}
// r[impl locks.entries]
fn protected(v: &Value, who: Authority) -> bool {
    if who.is_admin && who.caller.is_some() {
        return false;
    }
    match v {
        Value::Map(o) => {
            o.owners.values().any(|owner| !who.permits(*owner))
                || o.entries.values().any(|v| protected(v, who))
        }
        Value::List(xs) => xs.iter().any(|v| protected(v, who)),
        _ => false,
    }
}
