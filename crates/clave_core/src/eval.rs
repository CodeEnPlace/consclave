//! Persistent evaluation with a trampoline for calls in tail position.

mod observation;
pub use observation::{inspect, recorded, submit_recorded, submit_recorded_cancellable};
mod volatile;
pub use volatile::{Invocation, Publisher, settle, submit};
mod browse;
mod forms;
mod function;
mod meta;
mod retention;
mod scope;
mod source;
pub use source::{RevisionEncoder, load_source, write_source, write_source_with_width};

pub(crate) use meta::meta_bindings;
pub use {function::Function, scope::Scope};

use crate::{Fault, Outcome, Value};
use futures::future::LocalBoxFuture;
use std::{
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
};

fn fresh_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .expect("Clave identities exhausted")
}

// r[impl query.read-only]
pub async fn query(root: Scope, form: Value) -> Result<Value, Fault> {
    let mut scope = root.isolated();
    scope.registry = root.registry;
    scope.read_only = true;
    let (_, value) = evaluate(scope, form).await?;
    settle(value).await
}

pub async fn run(scope: Scope, source: &str) -> Outcome {
    run_form(scope, crate::read(source)?).await
}

/// Evaluate a constructed form with the same settlement and write collection as a source submission.
pub async fn run_form(scope: Scope, form: Value) -> Outcome {
    volatile::terminal(scope, form, submit).await
}

// r[impl error.abort]
// r[impl eval.transaction]
// r[impl value.persistence]
pub fn evaluate(scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    evaluate_result(scope, form, Demand::Ordinary)
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Demand {
    Ordinary,
    OuterHandle,
}

// Only tail results inherit the requested demand. Computing a key or a branch condition still evaluates normally.
pub(crate) fn evaluate_result(
    scope: Scope,
    form: Value,
    demand: Demand,
) -> LocalBoxFuture<'static, Outcome> {
    if scope.cursor.is_some() {
        return Box::pin(observation::occurrence(scope, form, demand));
    }
    plain(scope, form, demand)
}

fn plain(scope: Scope, form: Value, demand: Demand) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(with_evaluation_depth(scope, move |scope| {
        drive(scope, Step::Evaluate(form), demand)
    }))
}

// r[impl limits.evaluation-depth]
async fn with_evaluation_depth<F>(mut scope: Scope, operation: impl FnOnce(Scope) -> F) -> Outcome
where
    F: Future<Output = Outcome>,
{
    // Debug builds and host workers may have only a 2 MiB thread stack.
    const LIMIT: u8 = 32;
    let depth = scope.evaluation_depth;
    if depth >= LIMIT {
        return Err("evaluation nesting limit exceeded".into());
    }
    scope.evaluation_depth = depth + 1;
    let (mut scope, value) = Box::pin(operation(scope)).await?;
    scope.evaluation_depth = depth;
    Ok((scope, value))
}

enum Step {
    Evaluate(Value),
    Call {
        operator: Value,
        operands: Vec<Value>,
        evaluated: bool,
    },
    Return(Value),
}

// r[impl eval.namespace]
// r[impl function.tail]
// r[impl eval.tail-positions]
// r[impl eval.fresh]
async fn drive(mut scope: Scope, mut step: Step, demand: Demand) -> Outcome {
    // A tail call can discard its frame, keeping the original continuation's locals.
    let mut caller = None;
    let mut expansions = 0;
    let mut quantum = 0u8;
    loop {
        // Let the host poll deadlines even when a tail loop never reads an External.
        quantum = quantum.wrapping_add(1);
        if quantum == 0 {
            let mut yielded = false;
            std::future::poll_fn(|cx| {
                if std::mem::replace(&mut yielded, true) {
                    std::task::Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    std::task::Poll::Pending
                }
            })
            .await;
        }
        if let Step::Evaluate(Value::Source(form)) = step {
            step = Step::Evaluate(form.value.clone().into_datum());
        }
        if let Step::Evaluate(form) = &step
            && let Some(cursor) = &scope.cursor
        {
            if cursor.is_preview() {
                if !cursor.tail(form) {
                    return Ok((scope, Value::list([])));
                }
            } else {
                cursor.save_continuation(&scope, form, &caller)
            }
        }
        (scope, step) = match step {
            Step::Evaluate(Value::Symbol(name)) => {
                let (mut scope, value) = scope.lookup(&name).await?;
                let value = value.ok_or_else(|| format!("unbound symbol {name}"))?;
                let value = resolve_external(&mut scope, value, demand).await?;
                (scope, Step::Return(value))
            }
            Step::Evaluate(Value::List(mut forms)) if !forms.is_empty() => {
                let head = forms.pop_front().unwrap();
                let operands: Vec<_> = forms.into_iter().collect();
                if let Value::Symbol(name) = head.datum()
                    && let Some(special) = forms::SpecialForm::named(name)
                {
                    special.run(scope, &operands).await?
                } else {
                    let (scope, operator) = evaluate(scope, head).await?;
                    if let Some(cursor) = &scope.cursor
                        && cursor.is_preview()
                    {
                        cursor.operands()
                    }
                    (
                        scope,
                        Step::Call {
                            operator,
                            operands,
                            evaluated: false,
                        },
                    )
                }
            }
            Step::Evaluate(value) => {
                let value = resolve_external(&mut scope, value, demand).await?;
                (scope, Step::Return(value))
            }
            Step::Call {
                operator: Value::Function(function),
                operands,
                ..
            } if function.is_macro() => {
                meta::count_expansion(&mut expansions)?;
                function::expand(scope, function, operands).await?
            }
            Step::Call {
                operator: Value::Function(function),
                operands,
                evaluated,
            } => {
                expansions = 0;
                let (scope, arguments) = if evaluated {
                    (scope, operands)
                } else {
                    evaluate_operands(scope, operands).await?
                };
                match function::prepare(scope, function, arguments).await? {
                    function::Call::Partial(scope, value) => (scope, Step::Return(value)),
                    function::Call::Body {
                        scope,
                        locals,
                        form,
                    } => {
                        caller.get_or_insert(locals);
                        (scope, Step::Evaluate(form))
                    }
                }
            }
            Step::Call {
                operator: operator @ (Value::Native(..) | Value::PreviewNative(..)),
                operands,
                evaluated,
            } => {
                let preview_safe = matches!(operator, Value::PreviewNative(..));
                let (Value::Native(_, native) | Value::PreviewNative(_, native)) = operator else {
                    unreachable!()
                };
                if let Some(control) = meta::control(native) {
                    meta::dispatch(scope, control, operands, evaluated).await?
                } else {
                    if scope.read_only && !preview_safe && !meta::query_safe(native) {
                        return Err("query cannot invoke an effectful native".into());
                    }
                    // r[impl host.native]
                    let forms = if evaluated {
                        operands.into_iter().map(forms::quote).collect()
                    } else {
                        operands
                    };
                    if let Some(cursor) = &scope.cursor
                        && cursor.is_preview()
                        && !preview_safe
                    {
                        let cursor = cursor.clone();
                        let mut preview = scope;
                        while let Some(demanded) = cursor.next_demanded() {
                            (preview, _) = evaluate(preview, demanded).await?;
                        }
                        cursor.block();
                        return Ok((preview, Value::list([])));
                    }
                    let forms = match &scope.cursor {
                        Some(cursor) if !preview_safe => cursor.native_args(forms),
                        _ => forms,
                    };
                    let (scope, value) = native(scope, forms).await?;
                    if demand == Demand::Ordinary
                        && matches!(value, Value::Settling(..) | Value::Volatile(_))
                    {
                        if let Some(cursor) = &scope.cursor
                            && !cursor.is_preview()
                        {
                            cursor.save_continuation(&scope, &value, &caller);
                        }
                        (scope, Step::Evaluate(value))
                    } else {
                        (scope, Step::Return(value))
                    }
                }
            }
            Step::Call { .. } => return Err("operator is not a function".into()),
            Step::Return(value) => {
                if let Some(locals) = caller {
                    scope.locals = locals;
                }
                return Ok((scope, value));
            }
        };
    }
}

// r[impl host.binding]
// r[impl host.dereference]
// r[impl eval.external-fault]
// r[impl peek.observation]
async fn resolve_external(scope: &mut Scope, value: Value, demand: Demand) -> Result<Value, Fault> {
    if demand == Demand::OuterHandle {
        return Ok(value);
    }
    match value {
        Value::Volatile(job) => job.read(scope).await,
        Value::Settling(_, source) => {
            let sample = source.sample()?;
            if scope.cursor.as_ref().is_some_and(|c| c.is_preview()) {
                volatile::refresh_preview(scope);
                Ok(sample.value)
            } else if !sample.volatile {
                Ok(sample.value)
            } else {
                volatile::wait(scope, source.settled()).await
            }
        }
        Value::External(_, resolver) => {
            if scope.read_only && !scope.permits_reader(&resolver) {
                return Err("query cannot read an opaque External".into());
            }
            if let Some(cursor) = &scope.cursor
                && cursor.is_preview()
            {
                cursor.block();
                return Ok(Value::list([]));
            }
            resolver(scope.clone()).await
        }
        value => Ok(value),
    }
}

// r[impl function.operands]
async fn evaluate_operands(
    mut scope: Scope,
    forms: Vec<Value>,
) -> Result<(Scope, Vec<Value>), Fault> {
    let mut values = Vec::with_capacity(forms.len());
    for form in forms {
        let value;
        (scope, value) = evaluate(scope, form).await?;
        values.push(value);
    }
    Ok((scope, values))
}
