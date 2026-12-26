//! Authenticated transcript reads, guarded writes and recovery.
use crate::mind::{mutate, query, record};
use clave_lang::{Value, print, read};
use im::Vector;
use iroh::{PublicKey, endpoint::Connection};

// r[impl minds.history-authority]
/// The mind's transcript, as a form.
pub(crate) fn entries(mind: &PublicKey) -> String {
    format!("(get {} 'transcript)", record(mind))
}

/// The expression whose value changes exactly when a new entry lands.
///
/// r[minds.scheduler] re-checks on attachment and whenever the last entry ID changes, so this is what the
/// driver subscribes to with `Op::Watch`. It projects one identifier and forces nothing: `last` and `get`
/// settle only a volatile first argument, never nested values. The fallback keeps an empty transcript
/// watchable rather than faulting the subscription.
// r[impl minds.scheduler]
pub(crate) fn tail_form(mind: &PublicKey) -> String {
    format!("(get (last {} '(\"\")) 0)", entries(mind))
}

/// r[minds.scheduler] reads the transcript on attachment and whenever its last entry ID changes.
// r[impl minds.scheduler]
pub(crate) async fn transcript(
    connection: &Connection,
    mind: &PublicKey,
) -> Result<Vector<Value>, String> {
    match query(connection, &entries(mind)).await? {
        Value::List(entries) => Ok(entries),
        // An absent transcript is a setup bug: setup captures the prompts and writes the startup entry
        // before run_mind is called. Faulting is better than seeding one behind setup's back.
        other => Err(format!("mind {mind} has no transcript ({})", print(&other))),
    }
}

/// Write to the transcript, but only if `tail` is still the last entry's identifier.
///
/// One mutation does the whole turn's bookkeeping: `replacement` rewrites the last entry in place, which is
/// how an active streaming entry becomes plain completed data, and `appends` are added in order after it.
/// `Ok(false)` means another writer got there first and the caller must re-read rather than overwrite.
///
/// Entries are forms, not data. All but the streaming entry are quoted, because the streaming entry has to
/// be evaluated for the kernel to execute its invocation.
// r[impl minds.history-authority]
pub(crate) async fn commit(
    connection: &Connection,
    mind: &PublicKey,
    tail: &str,
    replacement: Option<&str>,
    appends: &[String],
) -> Result<bool, String> {
    match mutate(connection, &commit_form(mind, tail, replacement, appends)).await? {
        Value::Symbol(s) if s == "ok" => Ok(true),
        Value::Symbol(s) if s == "stale" => Ok(false),
        other => Err(format!("unexpected transcript reply {}", print(&other))),
    }
}

// r[impl minds.tool]
pub(crate) async fn claim_tool(
    connection: &Connection,
    mind: &PublicKey,
    index: usize,
    id: &str,
) -> Result<bool, String> {
    let list = entries(mind);
    let item = format!("(get {list} {index})");
    let fields = format!("(get {item} 3)");
    let claim =
        format!("(assoc {list} {index} (assoc {item} 3 (assoc {fields} 'status 'running)))");
    let form = format!(
        "(if (= (list (first {item}) (get {fields} 'status)) '({} queued))
        (begin (let minds (assoc minds \"{mind}\" (assoc {} 'transcript {claim}))) true) false)",
        print(&Value::String(id.into())),
        record(mind)
    );
    Ok(mutate(connection, &form).await? == Value::sym("true"))
}

// r[impl minds.stream-volatile]
pub(crate) async fn open(
    connection: &Connection,
    mind: &PublicKey,
    tail: &str,
    index: usize,
    entry: &str,
) -> Result<bool, String> {
    let next = format!(
        "(assoc (assoc {} 'transcript (append {} {entry})) 'active-index {index})",
        record(mind),
        entries(mind)
    );
    let form = format!(
        "(if (= {} {}) (begin (let minds (assoc minds \"{mind}\" {next})) true) false)",
        tail_form(mind),
        print(&Value::String(tail.into()))
    );
    Ok(mutate(connection, &form).await? == Value::sym("true"))
}

// r[impl minds.scheduler]
pub(crate) async fn complete(
    connection: &Connection,
    mind: &PublicKey,
    index: usize,
    stream_id: &str,
    settled: &str,
    following: &[String],
) -> Result<(), String> {
    if commit(connection, mind, stream_id, Some(settled), following).await? {
        return Ok(());
    }
    // Input arrived during inference. Keep this response with the input that started it.
    loop {
        let list = entries(mind);
        let cleaned = format!("(assoc {list} {index} {settled})");
        let projected = format!("(list (first (get {list} {index})) {cleaned})");
        let Value::List(pair) = query(connection, &projected).await? else {
            return Err("invalid transcript".into());
        };
        if pair.front() != Some(&Value::String(stream_id.to_owned())) {
            return Ok(());
        }
        let Some(Value::List(snapshot)) = pair.get(1) else {
            return Err("invalid transcript".into());
        };
        let mut updated = snapshot.clone();
        let suffix = updated.split_off(index + 1);
        for form in following {
            let Value::List(quoted) = read(form)? else {
                return Err("expected a quoted transcript entry".into());
            };
            updated.push_back(quoted.get(1).ok_or("missing transcript entry")?.clone());
        }
        updated.append(suffix);
        let next = format!(
            "(assoc (assoc {} 'transcript '{}) 'active-index false)",
            record(mind),
            print(&Value::List(updated))
        );
        let check = format!(
            "(if (= {projected} '{}) (begin (let minds (assoc minds \"{mind}\" {next})) true) false)",
            print(&Value::List(pair))
        );
        if mutate(connection, &check).await? == Value::sym("true") {
            return Ok(());
        }
    }
}

// r[impl minds.history-authority]
fn commit_form(
    mind: &PublicKey,
    tail: &str,
    replacement: Option<&str>,
    appends: &[String],
) -> String {
    // Index -1 addresses the last element, so an active streaming entry is rewritten without touching,
    // or forcing, anything before it.
    let mut transcript = match replacement {
        Some(entry) => format!("(assoc {} -1 {entry})", entries(mind)),
        None => entries(mind),
    };
    for entry in appends {
        transcript = format!("(append {transcript} {entry})");
    }
    let next = format!("(assoc {} 'transcript {transcript})", record(mind));
    let next = if replacement.is_some() {
        format!("(assoc {next} 'active-index false)")
    } else {
        next
    };
    format!(
        "(if (= {} {}) (begin (let minds (assoc minds \"{mind}\" {next})) 'ok) 'stale)",
        tail_form(mind),
        print(&Value::String(tail.into())),
    )
}

// r[impl minds.history-authority]
/// One quoted entry of inert data: `(id at kind data)`.
pub(crate) fn data_entry(id: &str, at: u128, kind: &str, data: &Value) -> String {
    print(&Value::list([
        Value::sym("quote"),
        Value::list([
            Value::String(id.to_owned()),
            Value::num(at as f64),
            Value::sym(kind),
            data.clone(),
        ]),
    ]))
}

// r[verify minds.history-authority]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.history-authority]
    fn mind() -> PublicKey {
        iroh::SecretKey::generate().public()
    }

    // r[verify minds.scheduler]
    #[test]
    fn the_watch_expression_projects_one_identifier_and_tolerates_an_empty_transcript() {
        let mind = mind();
        assert_eq!(
            tail_form(&mind),
            format!("(get (last (get (get minds \"{mind}\") 'transcript) '(\"\")) 0)"),
            "watching the whole transcript would force the active entry's own invocation"
        );
    }

    // r[verify minds.history-authority]
    #[test]
    fn a_commit_is_guarded_by_the_tail_identifier_alone() {
        let mind = mind();
        let form = commit_form(
            &mind,
            "aaaaaaaa",
            None,
            &[data_entry(
                "bbbbbbbb",
                1,
                "statement",
                &Value::Map(Default::default()),
            )],
        );
        assert!(
            form.starts_with(&format!(
                "(if (= (get (last (get (get minds \"{mind}\") 'transcript) '(\"\")) 0) \"aaaaaaaa\")"
            )),
            "guard must compare a string, not a list: {form}"
        );
        assert!(
            form.contains("(append (get (get minds") && form.ends_with("'ok) 'stale)"),
            "appends go after the existing transcript: {form}"
        );
    }

    // r[verify minds.history-authority]
    #[test]
    fn a_replacement_rewrites_the_last_entry_before_any_appends() {
        let form = commit_form(
            &mind(),
            "aaaaaaaa",
            Some("'(\"aaaaaaaa\" 2 stream {})"),
            &[data_entry(
                "bbbbbbbb",
                3,
                "finish",
                &Value::Map(Default::default()),
            )],
        );
        let replace = form
            .find("(assoc (get (get minds")
            .expect("replacement present");
        let append = form.find("(append (assoc").expect("append present");
        assert!(
            append < replace,
            "the append must wrap the replacement so the rewrite happens first: {form}"
        );
        assert!(
            form.contains("-1 '(\"aaaaaaaa\" 2 stream {})"),
            "index -1 addresses the last entry without forcing earlier ones: {form}"
        );
    }

    // r[verify minds.history-authority]
    #[test]
    fn data_entries_are_quoted_so_the_kernel_does_not_evaluate_them() {
        assert_eq!(
            data_entry(
                "aaaaaaaa",
                1700000000000,
                "startup",
                &Value::Map(Default::default())
            ),
            "(quote (\"aaaaaaaa\" 1700000000000 startup {}))",
            "an unquoted entry would be evaluated as a call to its own identifier"
        );
    }
}
