//! Kernel access and transcript identifiers shared by setup and scheduling.
use clave_kernel_lib::wire::{self, Op};
use clave_lang::{Value, read};
use iroh::endpoint::Connection;

// r[impl minds.history-authority]
async fn evaluate(connection: &Connection, op: Op, form: &str) -> Result<Value, String> {
    let bytes = wire::once(connection, op, form.as_bytes()).await?;
    read(std::str::from_utf8(&bytes).map_err(wire::message)?).map_err(wire::message)
}

// r[impl minds.history-authority]
/// A read-only evaluation. The kernel refuses bindings in this mode, so a query can never mutate state.
pub(crate) async fn query(connection: &Connection, form: &str) -> Result<Value, String> {
    evaluate(connection, Op::Query, form).await
}

// r[impl minds.history-authority]
/// A mutation evaluated under the mind's own authority.
pub(crate) async fn mutate(connection: &Connection, form: &str) -> Result<Value, String> {
    evaluate(connection, Op::Eval, form).await
}

// r[impl minds.history-authority]
/// The mind's record inside the shared `minds` map. Shared with setup so neither of us writes its own string.
pub(crate) fn record(mind: &str) -> String {
    format!("(get minds \"{mind}\")")
}

// r[impl minds.scheduler]
pub(crate) fn now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}

// r[impl minds.scheduler]
pub(crate) fn random_id() -> String {
    // r[impl minds.scheduler]
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..8)
        .map(|_| ALPHABET[fastrand::usize(..ALPHABET.len())] as char)
        .collect()
}

// r[impl minds.discovery]
pub(crate) fn valid_id(s: &str) -> bool {
    s.len() == 8
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}
