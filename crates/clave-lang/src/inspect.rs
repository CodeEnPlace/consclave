//! Inspect syntax and the current bindings. No evaluation or host calls take place.
use crate::{Scope, Value, forms::Analysis, primitive::Mode};
use im::Vector;
use std::collections::HashSet;

// r[impl inspect.effects]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Pure,
    Unwindable,
    UnknownOrIrreversible,
}
use Effect::*;

// r[impl value.predicate-inspection]
// r[impl value.predicates]
pub(crate) fn predicate(scope: &Scope, test: &str, form: &Value) -> Value {
    let value = match form {
        Value::Symbol(s) if s != "true" && s != "false" => scope.lookup(s),
        Value::List(xs) if xs.front() == Some(&Value::sym("quote")) && xs.len() == 2 => xs.get(1),
        Value::List(xs) if !xs.is_empty() => None,
        _ => Some(form),
    };
    let yes = match test {
        "clave/is-plain" => value.is_some_and(plain_now),
        "clave/is-volatile" => value.is_some_and(Value::is_volatile),
        "clave/is-external" => value.is_some_and(Value::is_external),
        _ => {
            let mut seen = HashSet::new();
            let effect = match (form, value) {
                (Value::List(xs), _)
                    if crate::forms::resolve(xs).is_some_and(|s| s.primitive.name == "fn") =>
                {
                    match xs.get(1) {
                        Some(Value::List(params)) => body_effect(
                            &mut scope.clone(),
                            params,
                            &xs.iter().skip(2).cloned().collect(),
                            &mut seen,
                        ),
                        _ => UnknownOrIrreversible,
                    }
                }
                (Value::List(_), _) => expression(&mut scope.clone(), form, &mut seen),
                (_, Some(v)) => value_effect(scope, v, &mut seen),
                (_, None) => UnknownOrIrreversible,
            };
            effect
                <= if test == "clave/is-pure" {
                    Pure
                } else {
                    Unwindable
                }
        }
    };
    Value::sym(if yes { "true" } else { "false" })
}

// r[impl value.predicates]
/// Inspection may look through settled calls. The wire still requires a materialized plain value.
fn plain_now(value: &Value) -> bool {
    match value {
        Value::Volatile(call) => {
            call.finished() && matches!(call.sample(), Ok(Some(v)) if v.is_plain())
        }
        Value::List(items) => items.iter().all(plain_now),
        Value::Map(object) => object
            .entries
            .iter()
            .all(|(key, value)| plain_now(key) && plain_now(value)),
        value => value.is_plain(),
    }
}

// r[impl inspect.effects]
pub(crate) fn pure_callable(scope: &Scope, value: &Value) -> bool {
    value_effect(scope, value, &mut HashSet::new()) == Pure
}

// r[impl inspect.effects]
fn value_effect(scope: &Scope, value: &Value, seen: &mut HashSet<u64>) -> Effect {
    match value {
        Value::ExternalMutation(..) => UnknownOrIrreversible,
        Value::Native(primitive)
            if !primitive.approved(scope) || primitive.mode == Mode::Expand =>
        {
            UnknownOrIrreversible
        }
        Value::Function { is_macro: true, .. } => UnknownOrIrreversible,
        Value::Function {
            id,
            body,
            captures,
            parameters,
            ..
        } => {
            if seen.len() >= 128 {
                return UnknownOrIrreversible;
            }
            if !seen.insert(*id) {
                return Pure;
            }
            let mut local = scope.clone();
            local.locals = captures.clone();
            let effect = body_effect(&mut local, parameters, body, seen);
            seen.remove(id);
            effect
        }
        _ => Pure,
    }
}
// r[impl inspect.effects]
fn body_effect(
    scope: &mut Scope,
    params: &Vector<Value>,
    body: &Vector<Value>,
    seen: &mut HashSet<u64>,
) -> Effect {
    let mut effect = Pure;
    for param in params {
        let name = match param {
            Value::Symbol(s) => s,
            Value::List(xs) if xs.len() == 2 => {
                effect = effect.max(expression(scope, &xs[1], seen));
                let Value::Symbol(s) = &xs[0] else {
                    return UnknownOrIrreversible;
                };
                s
            }
            _ => return UnknownOrIrreversible,
        };
        scope.locals.insert(name.clone(), Value::sym("unknown"));
    }
    effect.max(sequence(scope, body.iter(), seen))
}
// r[impl inspect.effects]
fn sequence<'a>(
    scope: &mut Scope,
    forms: impl Iterator<Item = &'a Value>,
    seen: &mut HashSet<u64>,
) -> Effect {
    forms
        .map(|form| expression(scope, form, seen))
        .max()
        .unwrap_or(Pure)
}
// r[impl inspect.effects]
fn expression(scope: &mut Scope, form: &Value, seen: &mut HashSet<u64>) -> Effect {
    let Value::List(xs) = form else { return Pure };
    let Some(head) = xs.front() else { return Pure };
    let Value::Symbol(tag) = head else {
        return UnknownOrIrreversible;
    };
    let args = xs.iter().skip(1);
    match crate::forms::resolve(xs).map(|syntax| syntax.analysis) {
        Some(Analysis::Literal) => Pure,
        Some(Analysis::Unknown) => UnknownOrIrreversible,
        Some(Analysis::Apply) => {
            let Some(Value::Symbol(target)) = xs.get(1) else {
                return UnknownOrIrreversible;
            };
            let Some(call) = scope.lookup(target) else {
                return UnknownOrIrreversible;
            };
            let effect = match call {
                Value::Function { .. } | Value::Native(..) | Value::ExternalQuery(..) => {
                    value_effect(scope, call, seen)
                }
                _ => UnknownOrIrreversible,
            };
            effect.max(sequence(scope, args.skip(1), seen))
        }
        Some(Analysis::Lock) => Unwindable,
        Some(Analysis::Sequence) => sequence(scope, args, seen),
        Some(Analysis::Local) => sequence(&mut scope.clone(), args, seen),
        Some(Analysis::Bind) => {
            let mut effect = Unwindable;
            let mut args = args;
            while let Some(key) = args.next() {
                let (Value::Symbol(name), Some(init)) = (key, args.next()) else {
                    return UnknownOrIrreversible;
                };
                effect = effect.max(expression(scope, init, seen));
                // Unknown initializers mask inherited bindings, including an outer pure function of the same name.
                scope.locals.insert(name.clone(), Value::sym("unknown"));
            }
            effect
        }
        _ => {
            let call = match scope.lookup(tag) {
                Some(
                    v @ (Value::Native(..) | Value::ExternalQuery(..) | Value::Function { .. }),
                ) => value_effect(scope, v, seen),
                _ => UnknownOrIrreversible,
            };
            call.max(sequence(scope, args, seen))
        }
    }
}
