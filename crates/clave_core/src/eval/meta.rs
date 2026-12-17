use super::{Scope, Step, drive, evaluate_operands, forms::SpecialForm, fresh_id, function};
use crate::{Fault, NativeFn, Outcome, Value};
use futures::future::LocalBoxFuture;
use std::ptr::fn_addr_eq;

// r[impl builtin.meta]
pub(crate) fn meta_bindings() -> Vec<(String, Value)> {
    [
        ("eval", eval as NativeFn),
        ("apply", apply as NativeFn),
        ("macroexpand", macroexpand as NativeFn),
        ("gensym", gensym as NativeFn),
    ]
    .into_iter()
    .map(|(name, native)| (name.to_owned(), Value::Native(name.to_owned(), native)))
    .collect()
}

pub(super) enum Control {
    Eval,
    Apply,
}

pub(super) fn query_safe(native: NativeFn) -> bool {
    fn_addr_eq(native, macroexpand as NativeFn) || fn_addr_eq(native, gensym as NativeFn)
}

pub(super) fn control(native: NativeFn) -> Option<Control> {
    // Aliases still target the evaluator's control operations. A host binding with the same name need not.
    if fn_addr_eq(native, eval as NativeFn) {
        Some(Control::Eval)
    } else if fn_addr_eq(native, apply as NativeFn) {
        Some(Control::Apply)
    } else {
        None
    }
}

// r[impl eval.eval]
// r[impl eval.apply]
pub(super) async fn dispatch(
    scope: Scope,
    control: Control,
    operands: Vec<Value>,
    evaluated: bool,
) -> Result<(Scope, Step), Fault> {
    match control {
        Control::Eval if operands.len() != 1 => return Err("eval expects one operand".into()),
        Control::Apply if operands.len() != 2 => return Err("apply expects two operands".into()),
        _ => {}
    }
    let (scope, mut values) = if evaluated {
        (scope, operands)
    } else {
        evaluate_operands(scope, operands).await?
    };
    let value = values.pop().unwrap();
    match control {
        Control::Eval => Ok((scope, Step::Evaluate(value))),
        Control::Apply => {
            let Value::List(operands) = value.into_datum() else {
                return Err("apply expects a list of arguments".into());
            };
            Ok((
                scope,
                Step::Call {
                    operator: values.pop().unwrap(),
                    operands: operands.into_iter().collect(),
                    evaluated: true,
                },
            ))
        }
    }
}

fn eval(scope: Scope, operands: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        let (scope, step) = dispatch(scope, Control::Eval, operands, false).await?;
        drive(scope, step, super::Demand::Ordinary).await
    })
}

fn apply(scope: Scope, operands: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        let (scope, step) = dispatch(scope, Control::Apply, operands, false).await?;
        drive(scope, step, super::Demand::Ordinary).await
    })
}

pub(super) fn count_expansion(expansions: &mut usize) -> Result<(), Fault> {
    const LIMIT: usize = 256;
    *expansions += 1;
    if *expansions > LIMIT {
        return Err(format!("macro expansion limit ({LIMIT}) exceeded"));
    }
    Ok(())
}

// r[impl eval.macroexpand]
fn macroexpand(scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        if forms.len() != 1 {
            return Err("macroexpand expects one operand".into());
        }
        let (mut scope, mut values) = evaluate_operands(scope, forms).await?;
        let mut form = values.pop().unwrap();
        let mut expansions = 0;
        while let Value::List(list) = form.datum() {
            let Some(Value::Symbol(name)) = list.front().map(Value::datum) else {
                break;
            };
            if SpecialForm::named(name).is_some() {
                break;
            }
            let operator;
            (scope, operator) = scope.lookup(name).await?;
            let Some(Value::Function(function)) = operator else {
                break;
            };
            if !function.is_macro() {
                break;
            }
            count_expansion(&mut expansions)?;
            let step;
            (scope, step) =
                function::expand(scope, function, list.iter().skip(1).cloned().collect()).await?;
            match step {
                Step::Evaluate(expanded) => form = expanded,
                Step::Return(partial) => return Ok((scope, partial)),
                Step::Call { .. } => unreachable!(),
            }
        }
        Ok((scope, form))
    })
}

// r[impl eval.gensym]
fn gensym(scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move {
        if forms.len() > 1 {
            return Err("gensym expects zero or one operand".into());
        }
        let (scope, values) = evaluate_operands(scope, forms).await?;
        let prefix = match values.as_slice() {
            [] => "g",
            [Value::String(prefix)] => prefix,
            _ => return Err("gensym expects a string prefix".into()),
        };
        Ok((scope, Value::sym(format!("\0{}:{prefix}", fresh_id()))))
    })
}
