//! Persistent evaluation with a trampoline for calls in tail position.

mod observation;
pub use observation::{inspect, recorded};
mod forms;
mod function;
mod meta;
mod retention;
mod scope;
mod source;
pub use source::{load_source, write_source, write_source_with_width};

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

pub async fn run(scope: Scope, source: &str) -> Outcome {
    evaluate(scope, crate::read(source)?).await
}

// r[impl error.abort]
// r[impl eval.transaction]
// r[impl value.persistence]
pub fn evaluate(scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    if scope.cursor.is_some() {
        return Box::pin(observation::occurrence(scope, form));
    }
    if let Value::List(list) = &form
        && (std::rc::Rc::strong_count(&list.identity) > 1
            || std::rc::Rc::weak_count(&list.identity) > 0)
    {
        return plain(scope, form.identify_code());
    }
    plain(scope, form)
}

fn plain(scope: Scope, form: Value) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(with_evaluation_depth(scope, move |scope| {
        drive(scope, Step::Evaluate(form))
    }))
}

// r[impl limits.evaluation-depth]
async fn with_evaluation_depth<F>(mut scope: Scope, operation: impl FnOnce(Scope) -> F) -> Outcome
where
    F: Future<Output = Outcome>,
{
    // Debug builds and host workers may have only a 2 MiB thread stack.
    const LIMIT: usize = 32;
    let depth = scope.evaluation_depth;
    if depth >= LIMIT {
        return Err("evaluation nesting limit exceeded".into());
    }
    scope.evaluation_depth = depth + 1;
    let (mut scope, value) = operation(scope).await?;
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
async fn drive(scope: Scope, step: Step) -> Outcome {
    let mut writers = Vec::new();
    let result = trampoline(scope, step, &mut writers).await;
    for writer in writers {
        writer.finish(&result);
    }
    result
}
async fn trampoline(
    mut scope: Scope,
    mut step: Step,
    writers: &mut Vec<observation::Writer>,
) -> Outcome {
    // A tail call can discard its frame, keeping the original continuation's locals.
    let mut caller = None;
    let mut expansions = 0;
    loop {
        if let Step::Evaluate(Value::Source(form)) = step {
            if scope.cursor.as_ref().is_some_and(|c| c.preview)
                || (std::rc::Rc::strong_count(&form) == 1
                    && std::rc::Rc::strong_count(&form.identity) == 1
                    && std::rc::Rc::weak_count(&form.identity) == 0)
            {
                step = Step::Evaluate(form.value.clone());
            } else {
                match observation::lookup(scope.clone(), &form).await {
                    observation::Lookup::Hit(result) => {
                        let (next, value) = result?;
                        scope = next;
                        step = Step::Return(value);
                    }
                    observation::Lookup::Miss(writer) => {
                        writers.push(writer);
                        step = Step::Evaluate(form.value.clone());
                    }
                }
            }
        }
        if let Step::Evaluate(form) = &step
            && let Some(cursor) = &scope.cursor
        {
            if cursor.preview {
                if !cursor.tail(form) {
                    return Ok((scope, Value::list([])));
                }
            } else {
                cursor.checkpoint(&scope, form, &caller)
            }
        }
        (scope, step) = match step {
            Step::Evaluate(Value::Symbol(name)) => {
                let (scope, value) = scope.lookup(&name).await?;
                let value = value.ok_or_else(|| format!("unbound symbol {name}"))?;
                let value = resolve_external(&scope, value).await?;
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
                        && cursor.preview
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
                let value = resolve_external(&scope, value).await?;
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
                        for writer in writers.iter_mut().rev().take_while(|w| w.caller.is_none()) {
                            writer.caller = Some(locals.clone());
                        }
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
                    // r[impl host.native]
                    let forms = if evaluated {
                        operands.into_iter().map(forms::quote).collect()
                    } else {
                        operands
                    };
                    if let Some(cursor) = &scope.cursor
                        && cursor.preview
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
                    (scope, Step::Return(value))
                }
            }
            Step::Call { .. } => return Err("operator is not a function".into()),
            Step::Return(value) => {
                for writer in writers.drain(..) {
                    writer.finish(&Ok((scope.clone(), value.clone())));
                }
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
async fn resolve_external(scope: &Scope, value: Value) -> Result<Value, Fault> {
    match value {
        Value::Settling(_, source) => {
            let sample = source.sample()?;
            if !sample.volatile || scope.cursor.as_ref().is_some_and(|c| c.preview) {
                Ok(sample.value)
            } else {
                source.settled().await
            }
        }
        Value::External(_, resolver) => {
            if let Some(cursor) = &scope.cursor
                && cursor.preview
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
