//! Authenticated transcript reads, guarded writes and recovery.
use crate::mind::{mutate, query, record, tool_archive};
use clave_lang::{Value, print};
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
/// driver subscribes to with `Op::Watch`. It projects one identifier. Indexed reads
/// settle only a volatile first argument, never nested values. The fallback keeps an empty transcript
/// watchable rather than faulting the subscription.
// r[impl minds.scheduler]
pub(crate) fn tail_form(mind: &str) -> String {
    format!("(get (get {} -1 '(\"\")) 0)", entries(mind))
}

// r[impl tui.history-replay]
pub(super) struct History {
    pub entries: Vector<Value>,
    pub branch: Value,
    pub tail: Value,
    pub startup: Value,
}

// r[impl minds.scheduler]
// r[impl tui.history-replay]
pub(super) async fn transcript(connection: &Connection, mind: &str) -> Result<History, String> {
    let record = record(mind);
    // Host values remain in the kernel. Only their source projection can travel in provider history.
    let projection = format!(
        "(map (fn (entry)
        (if (= (get entry 2) 'tool_result)
          ((fn (output) (if (clave/is-plain output) entry
            (list (get entry 0) (get entry 1) 'tool_result
              `{{call_id ,(get-deep entry '(3 call_id)) request_id ,(get-deep entry '(3 request_id))
                status ,(get-deep entry '(3 status)) output ,((fn (source) (if (clave/is-plain source) source (read (print source)))) (uneval output))}})))
           (get-deep entry '(3 output)))
          entry)) {})",
        entries(mind)
    );
    let form = format!(
        "(list (get {record} 'forked-from false) (get {record} 'fork-tail false)
        (get {record} 'fork-startup false) {projection})"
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
    let claim = format!("(set {list} {index} (set {item} 3 (set {fields} 'status 'running)))");
    let next = history.entries.len();
    let form = format!(
        "(if (= (list (get {item} 0) (get {fields} 'status) (get (get {list} {next} '()) 0 false)) '({} queued false))
        (do (let minds (set minds \"{mind}\" (set {} 'transcript {claim}))) true) false)",
        print(&Value::String(id.into())),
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
        "(set (set {} 'transcript (append {} {entry})) 'active-index {index})",
        record(mind),
        entries(mind)
    );
    let form = format!(
        "(if (= (list {} (get {} 'forked-from false)) (list {} '{})) (do (let minds (set minds \"{mind}\" {next})) true) false)",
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
    // Splice against the live root. Historical entries may have identities or locks that cannot cross the wire.
    let list = entries(mind);
    let id = print(&Value::String(stream_id.into()));
    let updated = splice(&list, &id, settled, following);
    let next = format!(
        "(set (set {} 'transcript {updated}) 'active-index false)",
        record(mind)
    );
    let form = format!(
        "(if (= (get (get {list} {index}) 0) {id})
        (do (let minds (set minds \"{mind}\" {next})) true) false)"
    );
    let form = branch.map_or_else(|| form.clone(), |b| on_branch(mind, b, &form, "false"));
    mutate(connection, &form).await?;
    Ok(())
}

// r[impl minds.history-authority]
fn splice(list: &str, id: &str, settled: &str, following: &[String]) -> String {
    let following = following.join(" ");
    format!(
        "(apply concat (map (fn (entry) (if (= (get entry 0) {id})
      (list {settled} {following}) (list entry))) {list}))"
    )
}

// r[impl minds.tool-recovery]
pub(super) fn tool_slot(mind: &str) -> String {
    format!("(get {} 'tool-output '())", record(mind))
}

// r[impl minds.tool-recovery]
pub(super) fn staged_index(slot: &Value, id: &str) -> Option<usize> {
    let Value::List(fields) = slot else {
        return None;
    };
    let Some(Value::Number(index)) = fields.get(1) else {
        return None;
    };
    (fields.len() == 2
        && fields.front() == Some(&Value::String(id.into()))
        && index.0 >= 0.0
        && index.0.fract() == 0.0
        && index.0 <= (1u64 << 53) as f64)
        .then_some(index.0 as usize)
}

// r[impl minds.tool]
// r[impl minds.tool-recovery]
pub(super) async fn stage_tool(
    connection: &Connection,
    mind: &str,
    branch: &Value,
    id: &str,
    source: &str,
) -> Result<Option<usize>, String> {
    let name = print(&Value::String(id.into()));
    let source = print(&clave_lang::read(source)?);
    let archive = tool_archive(mind);
    let cursor = format!("(get {archive} 'stage-index 0)");
    let slot = format!("(list {name} {cursor})");
    // The user form evaluates at top level once. The archive owns the value, so clearing the
    // transcript marker never removes borrowed locks from a mind record.
    let form = format!(
        "(do (let {archive} ((fn (value) (set {archive} {cursor} value)) {source}))
        (let minds (set minds \"{mind}\" (set {} 'tool-output {slot}))) {slot})",
        record(mind)
    );
    let value = mutate(connection, &on_branch(mind, branch, &form, "false")).await?;
    if value == Value::sym("false") {
        return Ok(None);
    }
    staged_index(&value, id)
        .map(Some)
        .ok_or_else(|| "invalid tool staging index".into())
}

// r[impl minds.tool]
// r[impl minds.tool-recovery]
pub(super) async fn finish_tool(
    connection: &Connection,
    mind: &str,
    branch: &Value,
    anchor: (usize, &str),
    entry: (&str, Option<&str>),
    staged: Option<(&str, usize)>,
    archive: Option<(&str, &str)>,
) -> Result<(), String> {
    let (index, anchor) = anchor;
    let anchor = print(&Value::String(anchor.into()));
    let list = entries(mind);
    let spliced = splice(&list, &anchor, "entry", &["completed".to_owned()]);
    let updated = format!(
        "(if (= {} {anchor}) (append {list} completed) {spliced})",
        tail_form(mind)
    );
    let next = format!("(set {} 'transcript {updated})", record(mind));
    let (ready, next) = if let Some((id, slot)) = staged {
        let id = print(&Value::String(id.into()));
        (
            format!("(= {} (list {id} {slot}))", tool_slot(mind)),
            format!("(set {next} 'tool-output '())"),
        )
    } else {
        ("true".into(), next)
    };
    let publication = |entry: &str, keep_slot: bool| {
        let publish =
            format!("(let minds ((fn (completed) (set minds \"{mind}\" {next})) {entry}))");
        let publish = if let Some((_, index)) = staged {
            let store = tool_archive(mind);
            let cleanup = if keep_slot {
                format!("(set {store} 'stage-index {})", index + 1)
            } else {
                format!("(set {store} {index} '())")
            };
            format!("(do {publish} (let {store} {cleanup}))")
        } else {
            publish
        };
        let publish = if let Some((key, original)) = archive {
            let archive = tool_archive(mind);
            let occupied = super::result::occupied(&archive, key);
            let key = print(&Value::String(key.into()));
            format!(
                "(if {occupied} false (do (let {archive} (set {archive} {key} {original})) {publish} true))"
            )
        } else {
            format!("(do {publish} true)")
        };
        let form = format!(
            "(if (= (get (get {list} {index}) 0) {anchor}) (if {ready} {publish} false) false)"
        );
        on_branch(mind, branch, &form, "false")
    };
    let form = |keep| {
        publication_frame(
            |entry| publication(entry, keep),
            entry,
            clave_kernel_lib::wire::FRAME_LIMIT,
        )
    };
    if let Err(reason) = mutate(connection, &form(false)?).await {
        if staged.is_none() || reason != clave_lang::Error::RemovesLockedEntry.to_string() {
            return Err(reason);
        }
        // The failed transaction published nothing. Keep the foreign-owned subtree and use a new
        // reusable integer slot for the next call. The same branch, anchor and call marker must match.
        mutate(connection, &form(true)?).await?;
    }
    Ok(())
}

// r[impl minds.result-budget]
fn publication_frame(
    build: impl Fn(&str) -> String,
    (entry, blocked): (&str, Option<&str>),
    limit: usize,
) -> Result<String, String> {
    let form = build(entry);
    if let Some(blocked) = blocked {
        // The wire writes a canonical form, expanding quote abbreviations before its byte check.
        let encoded = print(&clave_lang::read(&form)?);
        if encoded.len() > limit {
            return Ok(build(blocked));
        }
    }
    Ok(form)
}

// r[impl minds.history-authority]
fn commit_form(mind: &str, tail: &str, replacement: Option<&str>, appends: &[String]) -> String {
    // Index -1 addresses the last element, so an active streaming entry is rewritten without touching,
    // or forcing, anything before it.
    let mut transcript = match replacement {
        Some(entry) => format!("(set {} -1 {entry})", entries(mind)),
        None => entries(mind),
    };
    for entry in appends {
        transcript = format!("(append {transcript} {entry})");
    }
    let next = format!("(set {} 'transcript {transcript})", record(mind));
    let next = if replacement.is_some() {
        format!("(set {next} 'active-index false)")
    } else {
        next
    };
    format!(
        "(if (= {} {}) (do (let minds (set minds \"{mind}\" {next})) 'ok) 'stale)",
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

    // r[verify minds.result-budget]
    #[test]
    fn publication_uses_the_blocked_entry_only_when_the_entire_encoded_request_exceeds_the_frame() {
        let publish = |entry: &str| {
            format!("(if ready (do (let archived original result {entry}) true) false)")
        };
        let entry = "'{status ok output \"éééééééééééééééé\"}";
        let blocked = "'{status blocked archive-id \"call0001\"}";
        let exact = publish(entry);
        let bytes = print(&clave_lang::read(&exact).unwrap()).len();
        assert!(exact.len() < bytes);
        assert!(print(&clave_lang::read(&publish(blocked)).unwrap()).len() < bytes);
        assert_eq!(
            publication_frame(publish, (entry, Some(blocked)), bytes).unwrap(),
            exact
        );
        assert_eq!(
            publication_frame(publish, (entry, Some(blocked)), bytes - 1).unwrap(),
            publish(blocked)
        );
    }

    // r[verify minds.history-authority]
    // r[verify minds.stream-volatile]
    #[tokio::test(flavor = "current_thread")]
    async fn completing_a_stream_with_newer_input_preserves_historical_identity() {
        use clave_kernel_lib::{Kernel, wire};
        use iroh::{Endpoint, endpoint::presets};
        tokio::task::LocalSet::new().run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn = wire::connect(&client, kernel.addr()).await.unwrap();
            mutate(&conn, r#"(do (let original (fn () 7) minds
                (set {} "mind0001" (set {} 'transcript
                  (list (list "result01" 1 'tool_result (set {} 'output original))
                        '("stream01" 2 stream {status active}) '("latest01" 3 statement {}))))) true)"#).await.unwrap();
            complete(&conn, "mind0001", 1, "stream01", None,
                r#"'("stream01" 2 stream {status complete})"#, &[r#"'("finish01" 4 finish {})"#.into()]).await.unwrap();
            let form = format!("((fn (history) (list (= (get-deep history '(0 3 output)) original)
                (map (fn (entry) (get entry 0)) history))) {})", entries("mind0001"));
            assert_eq!(query(&conn, &form).await.unwrap(),
                clave_lang::read(r#"(true ("result01" "stream01" "finish01" "latest01"))"#).unwrap());
            kernel.shutdown().await.unwrap();
        }).await;
    }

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
            format!("(get (get (get (get minds \"{mind}\") 'transcript) -1 '(\"\")) 0)"),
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
                "(if (= (get (get (get (get minds \"{mind}\") 'transcript) -1 '(\"\")) 0) \"aaaaaaaa\")"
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
            .find("(set (get (get minds")
            .expect("replacement present");
        let append = form.find("(append (set").expect("append present");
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
