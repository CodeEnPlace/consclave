//! The startup entry: a mind's prompts are captured once and then belong to its transcript.
//!
//! Editing `minds/SYSTEM.md` or `minds/AGENTS.md` later changes future minds only. A mind whose record already
//! holds a transcript is never re-prompted, so the captured text stays with the ID that captured it.
use crate::mind::{now, query, random_id};
use clave_lang::{Value, print};
use iroh::endpoint::Connection;

// r[impl minds.startup]
/// Call both prompt functions with the mind's registry ID and render the startup entry the driver reads.
///
/// Shape, agreed with the driver: `(id at kind data)` with an eight-character entry ID, epoch milliseconds, a
/// symbol kind and a map payload.
pub(super) async fn startup_entry(connection: &Connection, mind: &str) -> Result<String, String> {
    let id = print(&Value::String(mind.to_owned()));
    let system = prompt(connection, "minds/SYSTEM.md", &id).await?;
    let context = prompt(connection, "minds/AGENTS.md", &id).await?;
    Ok(format!(
        "({} {} startup {{system {} context {}}})",
        print(&Value::String(random_id())),
        now(),
        print(&Value::String(system)),
        print(&Value::String(context)),
    ))
}

// r[impl minds.startup]
/// Call one prompt function with the mind ID and require a string back.
async fn prompt(connection: &Connection, name: &str, id: &str) -> Result<String, String> {
    match query(connection, &format!("({name} {id})")).await? {
        Value::String(text) => Ok(text),
        _ => Err(format!("{name} must return a string")),
    }
}
