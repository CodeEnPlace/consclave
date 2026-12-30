//! Only compiled code is shared. A fresh store bounds and isolates every guest invocation.
use crate::BlobStore;
use clave_lang::{Error, Object, Value};
use clave_wasm_abi as abi;
use im::Vector;
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;
use wasmtime::{Config, Engine, Instance, Module, Store, StoreLimitsBuilder};

// r[impl wasm.call]
const MODULE_BYTES: u64 = 2 * 1024 * 1024;
// r[impl wasm.call]
const MEMORY_BYTES: usize = 64 * 1024 * 1024;
// r[impl wasm.call]
const FUEL: u64 = 100_000_000;

// r[impl wasm.call]
pub(crate) struct Wasm {
    blobs: BlobStore,
    engine: Engine,
    cached: Mutex<Option<([u8; 8], Module)>>,
    slots: Arc<Semaphore>,
}

// r[impl wasm.call]
impl Wasm {
    // r[impl wasm.call]
    pub fn new(blobs: BlobStore) -> Result<Self, String> {
        let mut config = Config::new();
        config
            .consume_fuel(true)
            // Charge initialization identically on hosts with and without copy-on-write images.
            .memory_init_cow(false)
            .cranelift_nan_canonicalization(true)
            .wasm_relaxed_simd(false)
            .wasm_multi_memory(false)
            .wasm_memory64(false)
            .memory_reservation(MEMORY_BYTES as u64);
        Ok(Self {
            blobs,
            engine: Engine::new(&config).map_err(|e| e.to_string())?,
            cached: Mutex::default(),
            slots: Arc::new(Semaphore::new(2)),
        })
    }

    // r[impl wasm.call]
    pub async fn call(
        self: &Arc<Self>,
        id: [u8; 8],
        export: String,
        args: Vector<Value>,
    ) -> Result<Value, Error> {
        let permit = self
            .slots
            .clone()
            .acquire_owned()
            .await
            .expect("open semaphore");
        let wasm = self.clone();
        tokio::task::spawn_blocking(move || {
            // A cancelled caller still occupies a slot until its bounded guest actually exits.
            let _permit = permit;
            wasm.run(id, &export, args)
                .map_err(|e| Error::Host(format!("wasm/call {export:?}: {e:#}")))
        })
        .await
        .map_err(|e| Error::Host(e.to_string()))?
    }

    // r[impl wasm.call]
    fn module(&self, id: [u8; 8]) -> wasmtime::Result<Module> {
        let mut cache = self.cached.lock().expect("module cache lock");
        if let Some((cached, module)) = &*cache
            && *cached == id
        {
            return Ok(module.clone());
        }
        let bytes = self.blobs.get_with_limit(id, MODULE_BYTES)?;
        let module = Module::from_binary(&self.engine, &bytes)?;
        if module.imports().next().is_some() {
            return Err(wasmtime::Error::msg("module imports are forbidden"));
        }
        *cache = Some((id, module.clone()));
        Ok(module)
    }

    // r[impl wasm.call]
    fn run(&self, id: [u8; 8], export: &str, args: Vector<Value>) -> wasmtime::Result<Value> {
        if export.starts_with("__clave_") {
            return Err(wasmtime::Error::msg("reserved ABI export"));
        }
        let module = self.module(id)?;
        let args = InputBudget::default().convert(&Value::List(args), 0)?;
        let bytes = abi::encode(&args).map_err(wasmtime::Error::msg)?;
        let limits = StoreLimitsBuilder::new()
            .memory_size(MEMORY_BYTES)
            .table_elements(65_536)
            .memories(1)
            .tables(1)
            .instances(1)
            .build();
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|limits| limits);
        store.set_fuel(FUEL)?;
        let instance = Instance::new(&mut store, &module, &[])?;
        let memory = instance
            .get_memory(&mut store, "memory")
            .ok_or_else(|| wasmtime::Error::msg("missing exported memory"))?;
        let alloc = instance.get_typed_func::<u32, u32>(&mut store, "__clave_alloc_v1")?;
        let function = instance.get_typed_func::<(u32, u32), u64>(&mut store, export)?;
        let len = u32::try_from(bytes.len())?;
        let ptr = alloc.call(&mut store, len)?;
        memory.write(&mut store, ptr as usize, &bytes)?;
        let result = function.call(&mut store, (ptr, len))?;
        let (ptr, len) = ((result >> 32) as usize, result as u32 as usize);
        if len > abi::MAX_BYTES {
            return Err(wasmtime::Error::msg("guest reply exceeds byte limit"));
        }
        let reply = memory
            .data(&store)
            .get(ptr..)
            .and_then(|tail| tail.get(..len))
            .ok_or_else(|| wasmtime::Error::msg("invalid guest result buffer"))?;
        from_guest(abi::decode_reply(reply).map_err(wasmtime::Error::msg)?)
    }
}

// Bound expansion of structurally shared Lisp data before allocating a portable tree.
// r[impl wasm.call]
#[derive(Default)]
struct InputBudget {
    nodes: usize,
    string_bytes: usize,
}

// r[impl wasm.call]
impl InputBudget {
    // r[impl wasm.call]
    fn convert(&mut self, value: &Value, depth: usize) -> wasmtime::Result<abi::Value> {
        self.nodes += 1;
        if depth > abi::MAX_DEPTH || self.nodes > abi::MAX_NODES {
            return Err(wasmtime::Error::msg("arguments exceed WASM value limits"));
        }
        if let Value::String(s) | Value::Symbol(s) = value {
            self.string_bytes = self.string_bytes.saturating_add(s.len());
            if self.string_bytes > abi::MAX_BYTES {
                return Err(wasmtime::Error::msg("arguments exceed WASM byte limit"));
            }
        }
        Ok(match value {
            Value::Number(n) => abi::Value::Number(n.0),
            Value::Symbol(s) => abi::Value::Symbol(s.clone()),
            Value::String(s) => abi::Value::String(s.clone()),
            Value::Blob(id) => abi::Value::Blob(*id),
            Value::List(xs) => abi::Value::List(
                xs.iter()
                    .map(|v| self.convert(v, depth + 1))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Map(obj) if obj.owners.is_empty() => abi::Value::Map(
                obj.entries
                    .iter()
                    .map(|(k, v)| Ok((self.convert(k, depth + 1)?, self.convert(v, depth + 1)?)))
                    .collect::<wasmtime::Result<_>>()?,
            ),
            Value::Map(_) => {
                return Err(wasmtime::Error::msg(
                    "locked maps cannot cross the WASM boundary",
                ));
            }
            _ => return Err(wasmtime::Error::msg("WASM arguments must be plain data")),
        })
    }
}

// r[impl wasm.call]
fn from_guest(value: abi::Value) -> wasmtime::Result<Value> {
    Ok(match value {
        abi::Value::Number(n) => Value::num(n),
        abi::Value::Symbol(s) => Value::sym(s),
        abi::Value::String(s) => Value::String(s),
        abi::Value::Blob(id) => Value::Blob(id),
        abi::Value::List(xs) => {
            Value::List(xs.into_iter().map(from_guest).collect::<Result<_, _>>()?)
        }
        abi::Value::Map(pairs) => {
            let mut obj = Object::default();
            for (k, v) in pairs {
                if obj.entries.insert(from_guest(k)?, from_guest(v)?).is_some() {
                    return Err(wasmtime::Error::msg("duplicate guest map key"));
                }
            }
            Value::Map(obj)
        }
    })
}

#[cfg(test)]
// r[verify wasm.call]
mod tests {
    use super::*;

    // r[verify wasm.call]
    #[test]
    fn shared_lisp_lists_are_limited_by_expanded_size() {
        let mut tree = Value::list([]);
        for _ in 0..24 {
            tree = Value::list([tree.clone(), tree]);
        }
        let error = InputBudget::default().convert(&tree, 0).unwrap_err();
        assert!(error.to_string().contains("value limits"));
    }

    // r[verify wasm.call]
    #[test]
    fn duplicate_map_keys_use_lisp_number_equality() {
        let pairs = [0., -0.]
            .into_iter()
            .map(|n| (abi::Value::Number(n), abi::Value::List(vec![])))
            .collect();
        let error = from_guest(abi::Value::Map(pairs)).unwrap_err();
        assert!(error.to_string().contains("duplicate guest map key"));
    }
}
