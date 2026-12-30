use clave::{Error, Value, export};
use std::sync::atomic::{AtomicU32, Ordering};

// r[verify wasm.call]
#[export]
pub fn grep(text: &str, needle: &str) -> Vec<String> {
    text.lines()
        .filter(|line| line.contains(needle))
        .map(str::to_owned)
        .collect()
}

// r[verify wasm.call]
#[export]
pub fn collatz(mut n: u64) -> Result<u64, Error> {
    if n == 0 {
        return Err("expected a positive seed".into());
    }
    let mut depth = 0;
    while n != 1 {
        n = if n.is_multiple_of(2) {
            n / 2
        } else {
            n.checked_mul(3)
                .and_then(|v| v.checked_add(1))
                .ok_or("Collatz step overflow")?
        };
        depth += 1;
    }
    Ok(depth)
}

// r[verify wasm.call]
#[export]
pub fn args(value: Value) -> Value {
    value
}

// r[verify wasm.call]
#[export]
pub fn calls() -> u32 {
    // r[verify wasm.call]
    static COUNT: AtomicU32 = AtomicU32::new(0);
    COUNT.fetch_add(1, Ordering::Relaxed) + 1
}

// r[verify wasm.call]
#[export]
pub fn spin() -> u32 {
    loop {
        std::hint::spin_loop();
    }
}
