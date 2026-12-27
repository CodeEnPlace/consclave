//! The terminal's userspace: presentation and composer hooks installed into the kernel as Lisp.
//!
//! The client renders what these bindings return and nothing else, so what a row looks like is a state
//! decision an operator can rebind, not a decision compiled into the binary. Installation is therefore
//! idempotent. Existing operator definitions survive stock hook upgrades.
use clave_kernel_lib::wire::{self, Op};
use clave_lang::{Value, print, read};
use iroh::endpoint::Connection;

// r[impl minds.halt]
const ORIGINAL_HALT_FORM: &str = r#"(fn (mind)
    (if (get (get minds mind) 'can-halt false) true (get {} 'inferer-does-not-support-halt))
    (if (= (type-of (get (get minds mind) 'transcript)) 'list) true (get {} 'invalid-transcript))
    (let id (fresh-id) at (now-ms))
    `(begin
       (let minds (assoc minds ,mind (assoc
         (assoc (get minds ,mind) 'transcript (append (tui/transcript ,mind) (list ,id ,at 'halt {})))
         'halt ,id)))
       ,id))"#;

/// Install the stock hooks while preserving operator definitions.
///
/// r[tui.transport]: the forms are evaluated over the caller's own connection, so each binding is owned by
/// whoever started the terminal rather than by the kernel or by a mind.
// r[impl tui.transport]
// r[impl tui.inline-context]
// r[impl tui.discovery]
// r[impl tui.history-fork]
// r[impl tui.hand-output]
// r[impl tui.inference-events]
pub async fn install(connection: &Connection) -> Result<(), String> {
    use futures::{StreamExt, TryStreamExt, stream};
    let modern = evaluate(connection, Op::Query, "(clave/is-pure string->list)").await?
        == Value::sym("true");
    let mut bundled = vec![("minds".to_owned(), "(let minds {})".to_owned())];
    if modern {
        bundled.extend(definitions(include_str!("text.cl"))?);
    } else {
        bundled.extend(definitions(
            "(begin (let tui/join string-append) (let tui/prefix? string-prefix?)
            (let tui/output-lines (fn (text) (list text))) 'ok)",
        )?);
    }
    for source in [
        include_str!("tui.cl"),
        include_str!("context.cl"),
        include_str!("history.cl"),
        include_str!("tree.cl"),
        include_str!("halt.cl"),
    ] {
        bundled.extend(definitions(source)?);
    }
    let previous = definitions(include_str!("previous.cl"))?;
    // Probe only the bindings owned by the TUI. Return a plain marker even when the binding is a macro.
    let forms: Vec<_> = stream::iter(bundled)
        .map(|(name, form)| {
            let previous = &previous;
            async move {
                let probe = format!("(begin {name} true)");
                match evaluate(connection, Op::Query, &probe).await {
                    Err(error) if error == format!("unbound symbol {name}") => {
                        let install = if name == "minds" {
                            format!("(if (clave/is-pure minds) true (begin {form} true))")
                        } else {
                            form
                        };
                        Ok(Some(install))
                    }
                    Err(error) => Err(error),
                    Ok(_) => {
                        let mut old_forms = Vec::new();
                        if name == "tui/halt-form" {
                            old_forms.push(ORIGINAL_HALT_FORM.to_owned());
                        }
                        for (_, binding) in previous.iter().filter(|(n, _)| n == &name) {
                            let Value::List(parts) = read(binding)? else {
                                unreachable!()
                            };
                            old_forms.push(print(&parts[2]));
                        }
                        if old_forms.is_empty() {
                            return Ok(None);
                        }
                        let known = old_forms.iter().fold("false".to_owned(), |other, old| {
                            format!("(if (= source '{old}) true {other})")
                        });
                        Ok(Some(format!(
                            "(if ((fn (source) {known}) (uneval {name})) (begin {form} true) true)"
                        )))
                    }
                }
            }
        })
        .buffered(12)
        .try_filter_map(|v| async move { Ok(v) })
        .try_collect()
        .await?;
    if !forms.is_empty() {
        evaluate(
            connection,
            Op::Eval,
            &format!("(begin {} true)", forms.join(" ")),
        )
        .await?;
    }
    Ok(())
}

/// Each `(let name value)` of the bundled source, in order.
///
/// The file is one `(begin ...)` whose final form is a result marker, which is how the mail hooks are
/// written and read; anything else is a mistake in the bundle rather than something to work around.
// r[impl tui.transport]
fn definitions(source: &str) -> Result<Vec<(String, String)>, String> {
    let Value::List(forms) = read(source).map_err(|e| e.to_string())? else {
        return Err("expected one (begin ...) body of terminal definitions".into());
    };
    if forms.len() < 3 {
        return Err("terminal definitions are empty".into());
    }
    forms
        .iter()
        .skip(1)
        .take(forms.len() - 2)
        .map(|form| {
            let Value::List(binding) = form else {
                return Err(format!("expected (let name value), found {}", print(form)));
            };
            match (binding.front(), binding.get(1), binding.len()) {
                (Some(Value::Symbol(keyword)), Some(Value::Symbol(name)), 3)
                    if keyword == "let" =>
                {
                    Ok((name.to_string(), print(form)))
                }
                _ => Err(format!(
                    "expected (let name value) binding one name, found {}",
                    print(form)
                )),
            }
        })
        .collect()
}

// r[impl tui.transport]
async fn evaluate(connection: &Connection, op: Op, form: &str) -> Result<Value, String> {
    let bytes = wire::once(connection, op, form.as_bytes()).await?;
    read(std::str::from_utf8(&bytes).map_err(wire::message)?).map_err(wire::message)
}

// r[verify tui.transport]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify minds.halt]
    #[tokio::test(flavor = "current_thread")]
    async fn installation_upgrades_only_the_original_halt_form() {
        use clave_kernel_lib::Kernel;
        use iroh::{Endpoint, endpoint::presets};
        tokio::task::LocalSet::new().run_until(async {
            let state = tempfile::tempdir().unwrap();
            let kernel = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), state.path()).await.unwrap();
            let client = Endpoint::bind(presets::N0).await.unwrap();
            let connection = wire::connect(&client, kernel.addr()).await.unwrap();
            let original = format!("(begin (let tui/halt-form {ORIGINAL_HALT_FORM} minds {{\"aaaaaaaa\" {{transcript ()}}}}) true)");
            evaluate(&connection, Op::Eval, &original).await.unwrap();
            install(&connection).await.unwrap();
            evaluate(&connection, Op::Eval, r#"(tui/halt "aaaaaaaa")"#).await.unwrap();
            assert_eq!(evaluate(&connection, Op::Query, r#"(get (last (tui/transcript "aaaaaaaa")) 2)"#).await.unwrap(), Value::sym("terminate"));
            evaluate(&connection, Op::Eval, "(begin (let tui/halt-form (fn (mind) 'custom)) true)").await.unwrap();
            install(&connection).await.unwrap();
            assert_eq!(evaluate(&connection, Op::Query, "(tui/halt-form false)").await.unwrap(), Value::sym("custom"));
            kernel.shutdown().await.unwrap();
        }).await;
    }

    // r[verify tui.transport]
    #[test]
    fn the_bundle_is_a_sequence_of_single_named_definitions() {
        let bundled = definitions(include_str!("tui.cl")).unwrap();
        for hook in [
            "tui/sidebar",
            "tui/event-ids",
            "tui/render-event",
            "tui/send",
            "tui/inline-sexp-helper-completions",
        ] {
            assert!(bundled.iter().any(|(name, _)| name == hook), "{hook}");
        }
        for (name, _) in &bundled {
            assert!(name.starts_with("tui/"), "{name} is not a terminal binding");
        }
    }

    // r[verify tui.transport]
    #[test]
    fn a_malformed_bundle_is_reported_rather_than_partially_installed() {
        for (source, expected) in [
            ("(begin (let tui/a 1 tui/b 2) 'ok)", "binding one name"),
            ("(begin (tui/a) 'ok)", "expected (let name value)"),
            ("(begin 'ok)", "empty"),
            ("42", "expected one (begin ...)"),
        ] {
            let outcome = definitions(source);
            assert!(
                outcome.as_ref().err().is_some_and(|e| e.contains(expected)),
                "{source} gave {outcome:?}"
            );
        }
    }
}
