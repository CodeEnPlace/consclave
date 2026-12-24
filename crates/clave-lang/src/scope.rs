//! A call reads captured locals first and current globals second.
use crate::{Authority, Error, Object, PublicKey, Value};
use im::OrdMap;
use std::{collections::BTreeSet, sync::Arc};

const ADMIN_KEYS: &str = "clave/admin-keys";
pub type Bindings = OrdMap<String, Value>;
#[derive(Clone, Default)]
pub struct Scope {
    pub globals: crate::Object,
    pub authority: crate::Authority,
    pub locals: Bindings,
    pub local_frame: bool,
    pub inspect: bool,
    pub host: Option<Arc<dyn Host>>,
}

pub trait Host: Send + Sync {
    fn call(&self, external: &Value, args: Vec<Value>) -> Result<Value, Error>;
    fn pure_native(&self, name: &str) -> bool;
}

impl Scope {
    pub fn bind_global(&mut self, key: &str, value: Value) -> Result<(), Error> {
        if self.inspect {
            return Err(Error::ReadOnly("global binding in read-only evaluation"));
        }
        let who = self.effective_authority();
        let name = Value::sym(key);
        if key != ADMIN_KEYS {
            return self.globals.set(name, value, who);
        }
        let creator = who.caller.ok_or(Error::MissingIdentity)?;
        if self.globals.entries.contains_key(&name) && !who.is_admin {
            return Err(Error::AdminMembershipRequired);
        }
        validate_keys(&value)?;
        self.globals.set(name.clone(), value, who)?;
        self.globals.owners.entry(name).or_insert(creator);
        Ok(())
    }

    pub fn effective_authority(&self) -> Authority {
        let caller = self.authority.caller;
        Authority {
            caller,
            is_admin: caller.is_some_and(|key| self.globals.is_admin(key)),
        }
    }

    pub(crate) fn lock_global(&mut self, path: &[Value], lock: bool) -> Result<(), Error> {
        let who = self.effective_authority();
        if let [Value::Symbol(name)] = path
            && name == ADMIN_KEYS
            && self.globals.entries.contains_key(&path[0])
        {
            if !lock {
                return Err(Error::AdminRegistryLocked);
            }
            return if who.is_admin {
                Ok(())
            } else {
                Err(Error::AdminMembershipRequired)
            };
        }
        self.globals.lock(path, who, lock)
    }

    pub fn lookup(&self, name: &str) -> Option<&Value> {
        self.locals
            .get(name)
            .or_else(|| self.globals.entries.get(&Value::sym(name)))
    }
}

impl Object {
    fn is_admin(&self, caller: PublicKey) -> bool {
        let name = Value::sym(ADMIN_KEYS);
        let Some(Value::List(keys)) = self.entries.get(&name) else {
            return false;
        };
        if !self.owners.contains_key(&name) {
            return false;
        }
        let caller = caller.to_string();
        keys.iter()
            .any(|key| matches!(key, Value::String(text) if text.eq_ignore_ascii_case(&caller)))
    }

    pub fn validate_admin_keys(&self) -> Result<(), Error> {
        let name = Value::sym(ADMIN_KEYS);
        match (self.entries.get(&name), self.owners.get(&name)) {
            (None, None) => Ok(()),
            (Some(value), Some(_)) => validate_keys(value),
            _ => Err(Error::InvalidArguments(
                "invalid stored clave/admin-keys: restore a snapshot with a locked registry or remove the binding and its lock before bootstrapping",
            )),
        }
    }
}

fn validate_keys(value: &Value) -> Result<(), Error> {
    let Value::List(keys) = value else {
        return Err(Error::InvalidArguments(
            "clave/admin-keys expects a list of public key strings",
        ));
    };
    let mut unique = BTreeSet::new();
    for key in keys {
        let Value::String(text) = key else {
            return Err(Error::InvalidArguments(
                "clave/admin-keys expects hexadecimal public key strings",
            ));
        };
        let key = (text.len() == 2 * PublicKey::LENGTH)
            .then(|| text.to_ascii_lowercase().parse::<PublicKey>().ok())
            .flatten()
            .ok_or(Error::InvalidArguments(
                "clave/admin-keys expects valid 64-digit hexadecimal public keys",
            ))?;
        if !unique.insert(key) {
            return Err(Error::InvalidArguments(
                "clave/admin-keys contains a duplicate public key",
            ));
        }
    }
    Ok(())
}
