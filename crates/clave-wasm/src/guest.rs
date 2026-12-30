//! Entry points used by generated guest wrappers.
use crate::{Error, FromValue, Value};
#[cfg(target_arch = "wasm32")]
use crate::{MAX_BYTES, MAX_NODES, decode, write};

// r[impl wasm.call]
pub fn argument<'a, T: FromValue<'a>>(
    value: &'a Value,
    position: usize,
    name: &str,
) -> Result<T, Error> {
    T::from_value(value).map_err(|e| format!("argument {position} ({name}): {e}"))
}

// r[impl wasm.call]
#[cfg(target_arch = "wasm32")]
fn reply(
    input: &[u8],
    run: impl FnOnce(&[Value]) -> Result<Value, Error>,
) -> Result<Vec<u8>, Error> {
    let Value::List(args) = decode(input)? else {
        return Err("expected argument list".into());
    };
    let value = run(&args)?;
    let mut bytes = vec![0];
    let mut left = MAX_NODES;
    write(&value, &mut bytes, 0, &mut left)?;
    Ok(bytes)
}

// r[impl wasm.call]
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn __clave_alloc_v1(len: u32) -> u32 {
    if len == 0 || len as usize > MAX_BYTES {
        return 0;
    }
    Box::leak(vec![0u8; len as usize].into_boxed_slice()).as_mut_ptr() as u32
}

// r[impl wasm.call]
/// # Safety
/// The caller must supply the initialized range allocated by this instance's `__clave_alloc_v1`.
/// The host drops the instance, including both input and output allocations, immediately after reading the reply.
#[cfg(target_arch = "wasm32")]
pub unsafe fn invoke(
    ptr: u32,
    len: u32,
    run: impl FnOnce(&[Value]) -> Result<Value, Error>,
) -> u64 {
    let input = unsafe { std::slice::from_raw_parts(ptr as *const u8, len as usize) };
    let bytes = reply(input, run).unwrap_or_else(|error| {
        let error = if error.len() < MAX_BYTES {
            &error
        } else {
            "guest diagnostic exceeds byte limit"
        };
        let mut bytes = Vec::with_capacity(error.len() + 1);
        bytes.push(1);
        bytes.extend_from_slice(error.as_bytes());
        bytes
    });
    let bytes = Box::leak(bytes.into_boxed_slice());
    ((bytes.as_ptr() as u64) << 32) | bytes.len() as u64
}
