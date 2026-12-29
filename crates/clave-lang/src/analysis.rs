//! Static inspection of an operand or a resolved value. Each query computes only its requested property.
use crate::{Scope, Value, primitive::Mode};
use im::Vector;
use std::collections::HashSet;

// r[impl inspect.effects]
#[derive(Clone, Copy)]
pub(crate) enum Rule {
    Quote,
    Lambda,
    Literal,
    Unknown,
    Sequence,
    Local,
    Bind,
    Lock,
    Apply,
}

// r[impl value.predicates]
#[derive(Clone, Copy)]
pub(crate) enum Property {
    Pure,
    Unwindable,
    Volatile,
    External,
    Plain,
}

// r[impl inspect.effects]
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Pure,
    Unwindable,
    UnknownOrIrreversible,
}
use Effect::*;

// r[impl value.predicate-inspection]
enum Subject<'a> {
    Known(&'a Value),
    Call(&'a Vector<Value>),
    Unknown,
}

// r[impl value.predicate-inspection]
pub(crate) struct Analysis<'a> {
    scope: &'a Scope,
    subject: Subject<'a>,
}

// r[impl value.predicate-inspection]
pub(crate) fn analyze<'a>(scope: &'a Scope, operand: &'a Value) -> Analysis<'a> {
    let subject = match operand {
        Value::Symbol(s) if s != "true" && s != "false" => {
            scope.lookup(s).map_or(Subject::Unknown, Subject::Known)
        }
        Value::List(xs) if !xs.is_empty() => Subject::Call(xs),
        _ => Subject::Known(operand),
    };
    Analysis { scope, subject }
}

// r[impl peek.dependencies]
pub(crate) fn inspect_value<'a>(scope: &'a Scope, value: &'a Value) -> Analysis<'a> {
    Analysis {
        scope,
        subject: Subject::Known(value),
    }
}

// r[impl value.predicate-inspection]
impl Analysis<'_> {
    // r[impl value.predicates]
    pub(crate) fn satisfies(&self, property: Property) -> bool {
        match property {
            Property::Pure => self.effect() == Pure,
            Property::Unwindable => self.effect() <= Unwindable,
            Property::Plain => self.known_value().is_some_and(plain_now),
            Property::External => self.known_value().is_some_and(Value::is_external),
            Property::Volatile => self.known_value().is_some_and(Value::is_volatile),
        }
    }

    // r[impl value.predicate-inspection]
    fn known_value(&self) -> Option<&Value> {
        match self.subject {
            Subject::Known(value) => Some(value),
            Subject::Call(xs)
                if matches!(dispatch(self.scope, xs), Dispatch::Syntax(Rule::Quote)) =>
            {
                xs.get(1)
            }
            _ => None,
        }
    }

    // r[impl inspect.effects]
    fn effect(&self) -> Effect {
        let mut seen = HashSet::new();
        match self.subject {
            Subject::Unknown => UnknownOrIrreversible,
            Subject::Known(value) => value_effect(self.scope, value, &mut seen),
            Subject::Call(xs) => call_effect(&mut self.scope.clone(), xs, &mut seen, true),
        }
    }
}

// r[impl eval.namespace]
enum Dispatch<'a> {
    Syntax(Rule),
    Callable(&'a Value),
    Unknown,
}

// r[impl eval.namespace]
fn dispatch<'a>(scope: &'a Scope, xs: &Vector<Value>) -> Dispatch<'a> {
    let Some(Value::Symbol(head)) = xs.front() else {
        return Dispatch::Unknown;
    };
    match scope.lookup(head) {
        Some(Value::Native(primitive)) if !primitive.accepts_form(xs) => Dispatch::Unknown,
        Some(Value::Native(primitive)) if let Some(rule) = primitive.syntax_rule() => {
            Dispatch::Syntax(rule)
        }
        Some(value @ (Value::Native(_) | Value::ExternalQuery(..) | Value::Function { .. })) => {
            Dispatch::Callable(value)
        }
        _ => Dispatch::Unknown,
    }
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
fn value_effect(scope: &Scope, value: &Value, seen: &mut HashSet<u64>) -> Effect {
    match value {
        Value::ExternalMutation(..) => UnknownOrIrreversible,
        Value::Native(primitive) => match primitive.syntax_rule() {
            Some(Rule::Quote | Rule::Lambda | Rule::Literal) => Pure,
            Some(Rule::Lock | Rule::Bind) => Unwindable,
            Some(_) => UnknownOrIrreversible,
            None if primitive.approved(scope) && primitive.mode != Mode::Expand => Pure,
            None => UnknownOrIrreversible,
        },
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
            let effect = body_effect(&mut local, parameters, body.iter(), seen);
            seen.remove(id);
            effect
        }
        _ => Pure,
    }
}
// r[impl inspect.effects]
fn body_effect<'a>(
    scope: &mut Scope,
    params: &Vector<Value>,
    body: impl Iterator<Item = &'a Value>,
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
    effect.max(sequence(scope, body, seen))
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
    match form {
        Value::List(xs) if !xs.is_empty() => call_effect(scope, xs, seen, false),
        _ => Pure,
    }
}

// r[impl inspect.effects]
fn call_effect(
    scope: &mut Scope,
    xs: &Vector<Value>,
    seen: &mut HashSet<u64>,
    inspecting_callable: bool,
) -> Effect {
    let args = xs.iter().skip(1);
    match dispatch(scope, xs) {
        Dispatch::Unknown | Dispatch::Syntax(Rule::Unknown) => UnknownOrIrreversible,
        // Inspecting a literal function reports its calling effect. Constructing it inside another call is pure.
        Dispatch::Syntax(Rule::Lambda) if inspecting_callable => {
            let Some(Value::List(parameters)) = xs.get(1) else {
                return UnknownOrIrreversible;
            };
            if crate::function::validate(parameters).is_err() {
                return UnknownOrIrreversible;
            }
            body_effect(scope, parameters, xs.iter().skip(2), seen)
        }
        Dispatch::Syntax(Rule::Quote | Rule::Lambda | Rule::Literal) => Pure,
        Dispatch::Syntax(Rule::Apply) => {
            let Some(Value::Symbol(target)) = xs.get(1) else {
                return UnknownOrIrreversible;
            };
            let effect = match scope.lookup(target) {
                Some(
                    value @ (Value::Function { .. } | Value::Native(..) | Value::ExternalQuery(..)),
                ) => value_effect(scope, value, seen),
                _ => UnknownOrIrreversible,
            };
            effect.max(sequence(scope, args.skip(1), seen))
        }
        Dispatch::Syntax(Rule::Lock) => Unwindable,
        Dispatch::Syntax(Rule::Sequence) => sequence(scope, args, seen),
        Dispatch::Syntax(Rule::Local) => sequence(&mut scope.clone(), args, seen),
        Dispatch::Syntax(Rule::Bind) => {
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
        Dispatch::Callable(value) => {
            let effect = value_effect(scope, value, seen);
            effect.max(sequence(scope, args, seen))
        }
    }
}
