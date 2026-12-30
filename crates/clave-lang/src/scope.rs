//! Each call binds parameters locally and resolves remaining names against the current globals.
use crate::{Authority, Error, Object, PublicKey, Value};
use im::OrdMap;
use std::{collections::BTreeSet, sync::Arc};

// r[impl locks.admin]
const ADMIN_KEYS: &str = "clave/admin-keys";
// r[impl scope.root]
pub type Bindings = OrdMap<String, Value>;
// r[impl value.persistence]
// r[impl scope.root]
#[derive(Clone, Default)]
pub struct Scope {
    pub globals: crate::Object,
    pub authority: crate::Authority,
    pub locals: Bindings,
    pub local_frame: bool,
    pub inspect: bool,
    pub host: Option<Arc<dyn Host>>,
}

// r[impl host.native]
// r[impl value.plain]
pub trait Host: Send + Sync {
    fn pure_native(&self, name: &str) -> bool;
    // r[impl wasm.call]
    fn wasm_call(
        &self,
        _module: [u8; 8],
        _export: String,
        _args: im::Vector<Value>,
    ) -> futures::future::BoxFuture<'_, Result<Value, Error>> {
        Box::pin(async { Err(Error::NoHost) })
    }
    fn call(&self, external: &Value, args: Vec<Value>) -> Result<Value, Error>;
}

// r[impl scope.root]
impl Scope {
    // r[impl locks.for]
    /// Trusted local replay uses stock bindings and no host. Network scopes derive admin rights from membership.
    pub fn for_archive_replay(caller: PublicKey) -> Self {
        Self {
            globals: crate::initial(),
            authority: Authority {
                caller: Some(caller),
                is_admin: true,
            },
            ..Self::default()
        }
    }

    // r[impl host.native]
    pub fn install(&mut self, primitive: &'static crate::Primitive) -> Result<(), Error> {
        self.bind_global(primitive.name, Value::Native(primitive))
    }

    // r[impl locks.admin]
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

    // r[impl locks.admin]
    pub fn effective_authority(&self) -> Authority {
        let caller = self.authority.caller;
        Authority {
            caller,
            is_admin: caller
                .is_some_and(|key| self.authority.is_admin || self.globals.is_admin(key)),
        }
    }

    // r[impl locks.admin]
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

    // r[impl function.capture]
    // r[impl function.late]
    pub fn lookup(&self, name: &str) -> Option<&Value> {
        crate::stock(name)
            .filter(|value| matches!(value, Value::Native(p) if p.syntax_rule().is_some()))
            .or_else(|| self.locals.get(name))
            .or_else(|| self.globals.entries.get(&Value::sym(name)))
    }
}

// r[impl locks.admin]
impl Object {
    // r[impl locks.admin]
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

    // r[impl locks.admin]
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

// r[impl locks.admin]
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
