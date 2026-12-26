//! Authenticated transcript reads, guarded writes and recovery.
use crate::mind::{mutate, query, record};
use clave_lang::{Value, print, read};
use im::Vector;
use iroh::endpoint::Connection;

// r[impl minds.history-authority]
/// The mind's transcript, as a form.
pub(crate) fn entries(mind: &str) -> String {
    format!("(get {} 'transcript)", record(mind))
}

/// The expression whose value changes exactly when a new entry lands.
///
/// r[minds.scheduler] re-checks on attachment and whenever the last entry ID changes, so this is what the
/// driver subscribes to with `Op::Watch`. It projects one identifier and forces nothing: `last` and `get`
/// settle only a volatile first argument, never nested values. The fallback keeps an empty transcript
/// watchable rather than faulting the subscription.
// r[impl minds.scheduler]
pub(crate) fn tail_form(mind: &str) -> String {
    format!("(get (last {} '(\"\")) 0)", entries(mind))
}

// r[impl tui.history-replay]
pub(super) struct History {
    pub entries: Vector<Value>,
    pub branch: Value,
    pub halt: Value,
    pub tail: Value,
    pub startup: Value,
}

// r[impl minds.scheduler]
// r[impl tui.history-replay]
pub(super) async fn transcript(connection: &Connection, mind: &str) -> Result<History, String> {
    let record = record(mind);
    let form = format!(
        "(list (get {record} 'forked-from false) (get {record} 'fork-tail false)
        (get {record} 'fork-startup false) (get {record} 'halt false) {})",
        entries(mind)
    );
    let Value::List(mut fields) = query(connection, &form).await? else {
        return Err("invalid mind history".into());
    };
    let Some(Value::List(entries)) = fields.pop_back() else {
        return Err(format!("mind {mind} has no transcript"));
    };
    Ok(History {
        entries,
        branch: fields[0].clone(),
        tail: fields[1].clone(),
        startup: fields[2].clone(),
        halt: fields[3].clone(),
    })
}

// r[impl tui.history-replay]
pub(super) fn on_branch(mind: &str, branch: &Value, form: &str, stale: &str) -> String {
    format!(
        "(if (= (get {} 'forked-from false) '{}) {form} {stale})",
        record(mind),
        print(branch)
    )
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
    mind: &str,
    tail: &str,
    branch: Option<&Value>,
    replacement: Option<&str>,
    appends: &[String],
) -> Result<bool, String> {
    let mut form = commit_form(mind, tail, replacement, appends);
    if let Some(branch) = branch {
        form = on_branch(mind, branch, &form, "'stale");
    }
    match mutate(connection, &form).await? {
        Value::Symbol(s) if s == "ok" => Ok(true),
        Value::Symbol(s) if s == "stale" => Ok(false),
        other => Err(format!("unexpected transcript reply {}", print(&other))),
    }
}

// r[impl minds.tool]
pub(crate) async fn claim_tool(
    connection: &Connection,
    mind: &str,
    index: usize,
    id: &str,
    history: &History,
) -> Result<bool, String> {
    let list = entries(mind);
    let item = format!("(get {list} {index})");
    let fields = format!("(get {item} 3)");
    let claim =
        format!("(assoc {list} {index} (assoc {item} 3 (assoc {fields} 'status 'running)))");
    let form = format!(
        "(if (= (list (first {item}) (get {fields} 'status) {}) '({} queued {}))
        (begin (let minds (assoc minds \"{mind}\" (assoc {} 'transcript {claim}))) true) false)",
        super::halt_form(mind),
        print(&Value::String(id.into())),
        print(&history.halt),
        record(mind)
    );
    Ok(mutate(
        connection,
        &on_branch(mind, &history.branch, &form, "false"),
    )
    .await?
        == Value::sym("true"))
}

// r[impl minds.stream-volatile]
pub(crate) async fn open(
    connection: &Connection,
    mind: &str,
    tail: &str,
    branch: &Value,
    index: usize,
    entry: &str,
) -> Result<bool, String> {
    let next = format!(
        "(assoc (assoc {} 'transcript (append {} {entry})) 'active-index {index})",
        record(mind),
        entries(mind)
    );
    let form = format!(
        "(if (= (list {} (get {} 'forked-from false)) (list {} '{})) (begin (let minds (assoc minds \"{mind}\" {next})) true) false)",
        tail_form(mind),
        record(mind),
        print(&Value::String(tail.into())),
        print(branch)
    );
    Ok(mutate(connection, &form).await? == Value::sym("true"))
}

// r[impl minds.scheduler]
pub(crate) async fn complete(
    connection: &Connection,
    mind: &str,
    index: usize,
    stream_id: &str,
    branch: Option<&Value>,
    settled: &str,
    following: &[String],
) -> Result<(), String> {
    if commit(
        connection,
        mind,
        stream_id,
        branch,
        Some(settled),
        following,
    )
    .await?
    {
        return Ok(());
    }
    // Input arrived during inference. Keep this response with the input that started it.
    loop {
        let list = entries(mind);
        let cleaned = format!("(assoc {list} {index} {settled})");
        let projected = format!("(list (first (get {list} {index})) {cleaned})");
        let projected = branch.map_or_else(
            || projected.clone(),
            |b| on_branch(mind, b, &projected, "false"),
        );
        let result = query(connection, &projected).await?;
        if result == Value::sym("false") {
            return Ok(());
        }
        let Value::List(pair) = result else {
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
fn commit_form(mind: &str, tail: &str, replacement: Option<&str>, appends: &[String]) -> String {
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
    fn mind() -> String {
        crate::mind::random_id()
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
