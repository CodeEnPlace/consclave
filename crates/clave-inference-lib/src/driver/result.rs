//! Bounded projections of a staged tool result. The original stays in the kernel.
use super::{
    data_entry,
    turn::{map, string},
};
use crate::mind::DEFAULT_BUDGET;
use crate::{
    mind::{now, query, random_id, tool_archive},
    reducer::{Node, Reduction, reduce_with},
};
use clave_lang::{Value, print};
use iroh::endpoint::Connection;

// r[impl minds.result-budget]
pub(super) enum ToolResult {
    Unchanged,
    Fault(String),
    Reduced {
        key: String,
        value: Value,
        depth: usize,
    },
    Blocked {
        key: String,
        diagnostic: String,
    },
}

// r[impl minds.result-budget]
impl ToolResult {
    // r[impl minds.result-budget]
    pub(super) fn archive_id(&self) -> Option<&str> {
        match self {
            Self::Blocked { key, .. } | Self::Reduced { key, .. } => Some(key),
            _ => None,
        }
    }

    // r[impl minds.result-budget]
    pub(super) fn entry(&self, id: &str, call: &str, request: &str, original: &str) -> String {
        let mut fields = map([("call_id", string(call)), ("request_id", string(request))]);
        let status = match self {
            Self::Unchanged => "ok",
            Self::Fault(reason) => {
                fields.insert(Value::sym("output"), string(reason));
                "error"
            }
            Self::Reduced { value, depth, .. } => {
                fields.insert(Value::sym("output"), value.clone());
                fields.insert(Value::sym("reference-depth"), Value::num(*depth as f64));
                "ok"
            }
            Self::Blocked { diagnostic, .. } => {
                fields.insert(Value::sym("diagnostic"), string(diagnostic));
                "blocked"
            }
        };
        fields.insert(Value::sym("status"), Value::sym(status));
        if let Some(key) = self.archive_id() {
            fields.insert(Value::sym("archive-id"), string(key));
        }
        let entry = data_entry(id, now(), "tool_result", &Value::Map(fields.into()));
        if matches!(self, Self::Unchanged) {
            format!("(set-deep {entry} '(3 output) {original})")
        } else {
            entry
        }
    }
}

// r[impl minds.result-budget]
pub(super) fn occupied(archive: &str, key: &str) -> String {
    let key = print(&string(key));
    format!("(find (fn (k) (= k {key})) (keys {archive}) false)")
}

// r[impl minds.result-budget]
async fn projection(
    connection: &Connection,
    source: &str,
) -> Result<Option<(String, Option<Value>)>, String> {
    let Value::List(mut fields) = (match query(connection, source).await {
        Ok(value) => value,
        Err(reason)
            if reason.contains("exceeds 64 MiB") || reason.contains("exceeds frame limit") =>
        {
            return Ok(None);
        }
        Err(reason) => return Err(reason),
    }) else {
        return Err("invalid tool result projection".into());
    };
    let Some(Value::Symbol(kind)) = fields.pop_front() else {
        return Err("invalid tool result projection".into());
    };
    Ok(Some((kind, fields.pop_front())))
}

// r[impl minds.result-budget]
pub(super) fn settled_outer(form: &str) -> String {
    format!("((fn (v) (if (= (type-of v) 'volatile) (eval (list 'quote v)) v)) {form})")
}

// r[impl minds.result-budget]
enum Shape {
    Atom(Value),
    Display(Value),
    List(usize),
    Map(usize),
    Oversized,
}

// r[impl minds.result-budget]
async fn shape(connection: &Connection, form: &str) -> Result<Shape, String> {
    let inspected = format!(
        "((fn (v (kind (type-of v))) (if (= kind 'list) (list 'list (len v))
        (if (= kind 'map) (list 'map (len v))
        (if (clave/is-plain v) (list 'value v) (list 'host (read (print v))))))) {form})"
    );
    match projection(connection, &inspected).await? {
        Some((kind, Some(value))) if kind == "value" => Ok(Shape::Atom(value)),
        Some((kind, Some(value))) if kind == "host" => Ok(Shape::Display(value)),
        Some((kind, Some(Value::Number(size)))) if kind == "list" => {
            Ok(Shape::List(size.0 as usize))
        }
        Some((kind, Some(Value::Number(size)))) if kind == "map" => Ok(Shape::Map(size.0 as usize)),
        None => Ok(Shape::Oversized),
        _ => Err("invalid tool result shape".into()),
    }
}

// r[impl minds.result-budget]
async fn fits(
    connection: &Connection,
    original: &str,
    budget: usize,
) -> Result<(bool, bool), String> {
    // For sizing only, a map and a list of its alternating keys and values have exactly the same punctuation.
    // Ordinal access includes opaque map keys without copying those keys across the wire.
    let host = std::cell::Cell::new(false);
    let host = &host;
    let outcome = reduce_with(
        &Value::sym("unused"),
        &[],
        budget.min(clave_kernel_lib::wire::FRAME_LIMIT),
        |path, _| async move {
            // Defaults bind successively in one frame. The eval nesting limit applies to each step separately.
            let mut parameters = String::from("v0");
            let mut parent = String::from("v0");
            for (depth, step) in path.into_iter().enumerate() {
                let Value::Number(index) = step else {
                    return Err(String::from("invalid ordinal in tool measurement"));
                };
                let i = index.0 as usize;
                let key = format!("(get (keys {parent}) {})", i / 2);
                let item = if i.is_multiple_of(2) {
                    key
                } else {
                    format!("(get {parent} {key})")
                };
                let lookup = settled_outer(&format!(
                    "(if (= (type-of {parent}) 'map) {item} (get {parent} {i}))"
                ));
                parent = format!("v{}", depth + 1);
                parameters.push_str(&format!(" ({parent} {lookup})"));
            }
            let form = format!("((fn ({parameters}) {parent}) {original})");
            Ok(match shape(connection, &form).await? {
                Shape::Atom(v) => Node::Value(v),
                Shape::Display(v) => {
                    host.set(true);
                    Node::Value(v)
                }
                Shape::List(n) => Node::List(n),
                Shape::Map(n) => Node::List(n.saturating_mul(2)),
                Shape::Oversized => Node::Oversized,
            })
        },
    )
    .await?;
    let fits = match outcome {
        Reduction::Fits { value, depth: None } => fits_frame(&value, budget),
        _ => false,
    };
    Ok((fits, host.get()))
}

// r[impl minds.result-budget]
fn fits_frame(value: &Value, budget: usize) -> bool {
    // Every printed Unicode scalar takes at most four UTF-8 bytes. Check bytes only for unusually high budgets.
    budget <= (clave_kernel_lib::wire::FRAME_LIMIT - 5) / 4
        || print(value).len().saturating_add(5) <= clave_kernel_lib::wire::FRAME_LIMIT
}

// r[impl minds.result-budget]
pub(super) async fn limit(
    connection: &Connection,
    mind: &str,
    call: &str,
    original: &str,
) -> Result<ToolResult, String> {
    let configured = query(
        connection,
        "(if (= (type-of minds/max-lisp-chars) 'number) minds/max-lisp-chars false)",
    )
    .await?;
    let budget = match configured {
        Value::Number(n) if n.0.is_finite() && n.0 >= 0. && n.0.fract() == 0. => n.0 as usize,
        _ => DEFAULT_BUDGET,
    };
    let (raw_fits, host) = fits(connection, original, budget).await?;
    if raw_fits {
        if !host {
            return Ok(ToolResult::Unchanged);
        }
        match fits(connection, &format!("(uneval {original})"), budget).await {
            Ok((true, _)) => return Ok(ToolResult::Unchanged),
            Ok(_) => (),
            Err(e) if e.contains("uneval form too large") || e.contains("nesting limit") => (),
            Err(e) => return Err(e),
        }
    }
    let archive = tool_archive(mind);
    let mut key = call.to_owned();
    while query(connection, &occupied(&archive, &key)).await? != Value::sym("false") {
        key = random_id();
    }
    let base = [string(&key)];
    let outcome = reduce_with(
        &Value::sym(&archive),
        &base,
        budget.min(clave_kernel_lib::wire::FRAME_LIMIT),
        |path, budget| inspect(connection, original, path, budget),
    )
    .await?;
    match outcome {
        Reduction::Fits {
            value,
            depth: Some(depth),
        } if fits_frame(&value, budget) => Ok(ToolResult::Reduced { value, depth, key }),
        _ => {
            let quoted = print(&base[0]);
            let diagnostic = format!(
                "Tool result cannot fit within {budget} characters and the wire frame limit. Original: (get-deep {archive} '({quoted})). Select a smaller subtree or compute a summary."
            );
            Ok(ToolResult::Blocked { key, diagnostic })
        }
    }
}

// r[impl minds.result-budget]
async fn inspect(
    connection: &Connection,
    original: &str,
    path: Vec<Value>,
    budget: usize,
) -> Result<Node, String> {
    let path = print(&Value::list(path));
    let node = format!("(get-deep {original} '{path})");
    let node = settled_outer(&node);
    Ok(match shape(connection, &node).await? {
        Shape::Atom(v) => Node::Value(v),
        Shape::Display(_) | Shape::Oversized => Node::Oversized,
        Shape::List(n) => Node::List(n),
        Shape::Map(n) => {
            if n > budget / 2 {
                return Ok(Node::Oversized);
            }
            let keys = format!("(keys {node})");
            if fits(connection, &keys, budget).await? != (true, false) {
                return Ok(Node::Oversized);
            }
            let checked = format!("((fn (ks) (if (= ks (read (print ks))) ks false)) {keys})");
            let Value::List(keys) = query(connection, &checked).await? else {
                return Ok(Node::Oversized);
            };
            Node::Map(keys.into_iter().collect())
        }
    })
}

// r[verify minds.result-budget]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::mind::mutate;
    use clave_kernel_lib::{Kernel, wire};
    use iroh::{Endpoint, endpoint::presets};

    // r[verify minds.result-budget]
    #[tokio::test(flavor = "current_thread")]
    async fn configuration_preserves_zero_and_reused_ids_cannot_overwrite_an_archive() {
        tokio::task::LocalSet::new().run_until(async {
            let dir = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path()).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let conn=wire::connect(&client,kernel.addr()).await.unwrap();
            mutate(&conn, r#"(do (let minds/mind000a/tool-results {"call0001" 7} minds/max-lisp-chars 1) true)"#).await.unwrap();
            // '+' is one character as source but its runtime representation is longer.
            let limited = limit(&conn,"mind000a","call0001","+").await.unwrap();
            let ToolResult::Blocked{key,diagnostic}=limited else {panic!("native display exceeded one character")};
            assert_ne!(key,"call0001");
            assert!(diagnostic.contains(&key));
            mutate(&conn, "(do (let minds/max-lisp-chars 0) true)").await.unwrap();
            assert!(matches!(limit(&conn,"mind000a","call0002","0").await.unwrap(), ToolResult::Blocked{..}));
            for setting in ["-1", "0.5", "(fn () 42)", "'invalid"] {
                mutate(&conn,&format!("(do (let minds/max-lisp-chars {setting}) true)")).await.unwrap();
                assert!(matches!(limit(&conn,"mind000a","call0002","0").await.unwrap(), ToolResult::Unchanged));
            }
            mutate(&conn, "(do (let key {a 1}) (lock key a) (let locked-keyed (set {} key (list 0))) true)").await.unwrap();
            assert!(matches!(limit(&conn,"mind000a","call0002","locked-keyed").await.unwrap(), ToolResult::Unchanged));
            let payload=print(&Value::String("x".repeat(300)));
            mutate(&conn,&format!("(do (let minds/max-lisp-chars 120 locked-keyed (set locked-keyed key {payload})) true)")).await.unwrap();
            assert!(matches!(limit(&conn,"mind000a","call0002","locked-keyed").await.unwrap(), ToolResult::Blocked{..}));
            let wrapped=limit(&conn,"mind000a","call0002","(list locked-keyed)").await.unwrap();
            assert!(matches!(wrapped, ToolResult::Reduced{depth:1,..}));
            // The kernel reader accepts deeper values than the evaluator accepts nested calls.
            let nested = format!("'{}0{}", "(".repeat(75), ")".repeat(75));
            mutate(&conn,&format!("(do (let deep {nested} minds/max-lisp-chars 512) true)")).await.unwrap();
            assert!(matches!(limit(&conn,"mind000a","call0002","deep").await.unwrap(), ToolResult::Unchanged));
            kernel.shutdown().await.unwrap();
        }).await;
    }
}
