//! Static inspection of an operand or a resolved value. Each query computes only its requested property.
use crate::primitive::Mode;
use crate::{Primitive, Scope, Value};
use im::Vector;

// r[impl inspect.effects]
#[derive(Clone, Copy)]
pub(crate) enum Rule {
    Quote,
    Lambda,
    Literal,
    Unknown,
    Sequence,
    Bind,
    Lock,
    Apply,
    Traversal,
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
        Value::List(xs) if !xs.is_empty() => match crate::function::procedure(operand) {
            Ok(Some(_)) => Subject::Known(operand),
            Ok(None) => Subject::Call(xs),
            Err(_) => Subject::Unknown,
        },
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
impl<'a> Analysis<'a> {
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
    fn known_value(&self) -> Option<&'a Value> {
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
        let mut seen = Vec::new();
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
fn dispatch<'a>(scope: &'a Scope, xs: &'a Vector<Value>) -> Dispatch<'a> {
    let lookup = |value: &'a Value| match value {
        Value::Symbol(name) => scope.lookup(name),
        literal => Some(literal),
    };
    let target = xs.front().and_then(lookup);
    // A captured procedure can appear quoted in operator position. Resolve only a known literal quotation.
    let target = match target {
        Some(Value::List(quoted))
            if matches!(xs.front(), Some(Value::List(_)))
                && quoted.len() == 2
                && matches!(lookup(&quoted[0]), Some(Value::Native(p)) if matches!(p.syntax_rule(), Some(Rule::Quote))) =>
        {
            quoted.get(1)
        }
        other => other,
    };
    match target {
        Some(Value::Native(primitive)) if !primitive.accepts_form(xs) => Dispatch::Unknown,
        Some(Value::Native(primitive)) if let Some(rule) = primitive.syntax_rule() => {
            Dispatch::Syntax(rule)
        }
        Some(value @ (Value::Native(_) | Value::ExternalQuery(..))) => Dispatch::Callable(value),
        Some(proc) if proc.is_procedure() => Dispatch::Callable(proc),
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
        proc if proc.is_procedure() => proc.is_plain(),
        Value::List(items) => items.iter().all(plain_now),
        Value::Map(object) => object
            .entries
            .iter()
            .all(|(key, value)| plain_now(key) && plain_now(value)),
        value => value.is_plain(),
    }
}

// r[impl inspect.effects]
fn value_effect(scope: &Scope, value: &Value, seen: &mut Vec<Vector<Value>>) -> Effect {
    match value {
        Value::ExternalMutation(..) => UnknownOrIrreversible,
        Value::Native(primitive) => match primitive.syntax_rule() {
            Some(Rule::Quote | Rule::Lambda | Rule::Literal) => Pure,
            Some(Rule::Lock | Rule::Bind) => Unwindable,
            Some(_) => UnknownOrIrreversible,
            None if primitive.approved(scope) && primitive.mode != Mode::Expand => Pure,
            None => UnknownOrIrreversible,
        },
        Value::List(_) => match crate::function::procedure(value) {
            Err(_) => UnknownOrIrreversible,
            Ok(None) => Pure,
            Ok(Some(proc)) if proc.is_macro || seen.len() >= 128 => UnknownOrIrreversible,
            Ok(Some(proc)) => {
                if seen
                    .iter()
                    .any(|active| active.ptr_eq(proc.fields) || active == proc.fields)
                {
                    return Pure;
                }
                seen.push(proc.fields.clone());
                let mut local = scope.clone();
                local.locals.clear();
                let effect = body_effect(
                    &mut local,
                    proc.parameters,
                    proc.fields.iter().skip(2),
                    seen,
                );
                seen.pop();
                effect
            }
        },
        _ => Pure,
    }
}
// r[impl inspect.effects]
fn body_effect<'a>(
    scope: &mut Scope,
    params: &Vector<Value>,
    body: impl Iterator<Item = &'a Value>,
    seen: &mut Vec<Vector<Value>>,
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
    seen: &mut Vec<Vector<Value>>,
) -> Effect {
    forms
        .map(|form| expression(scope, form, seen))
        .max()
        .unwrap_or(Pure)
}
// r[impl inspect.effects]
fn expression(scope: &mut Scope, form: &Value, seen: &mut Vec<Vector<Value>>) -> Effect {
    match form {
        Value::List(xs) if !xs.is_empty() => match crate::function::procedure(form) {
            Ok(Some(_)) => Pure,
            Ok(None) => call_effect(scope, xs, seen, false),
            Err(_) => UnknownOrIrreversible,
        },
        _ => Pure,
    }
}

// r[impl inspect.effects]
fn call_effect(
    scope: &mut Scope,
    xs: &Vector<Value>,
    seen: &mut Vec<Vector<Value>>,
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
            body_effect(scope, parameters, xs.iter().skip(2), seen)
        }
        Dispatch::Syntax(Rule::Quote | Rule::Lambda | Rule::Literal) => Pure,
        Dispatch::Syntax(rule @ (Rule::Apply | Rule::Traversal)) => {
            let Some(target) = xs
                .get(1)
                .and_then(|form| analyze(scope, form).known_value())
            else {
                return UnknownOrIrreversible;
            };
            let effect = match target {
                Value::Native(p) if !indirect_operands(scope, p, rule, xs) => UnknownOrIrreversible,
                Value::Native(_) | Value::ExternalQuery(..) => value_effect(scope, target, seen),
                proc if proc.is_procedure() => value_effect(scope, proc, seen),
                _ => UnknownOrIrreversible,
            };
            effect.max(sequence(scope, args.skip(1), seen))
        }
        Dispatch::Syntax(Rule::Lock) => Unwindable,
        Dispatch::Syntax(Rule::Sequence) => sequence(scope, args, seen),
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

// r[impl inspect.effects]
// r[impl eval.apply]
// r[impl eval.list-traversal]
fn indirect_operands(scope: &Scope, target: &Primitive, rule: Rule, xs: &Vector<Value>) -> bool {
    if matches!(rule, Rule::Traversal) {
        let items = analyze(scope, &xs[2]).known_value();
        return match items {
            Some(Value::List(items)) if items.is_empty() => true,
            Some(Value::List(items)) => {
                target.check_arity(1).is_ok()
                    && (!target.has_syntax()
                        || items
                            .iter()
                            .all(|item| target.check_values(std::slice::from_ref(item)).is_ok()))
            }
            _ => target.check_arity(1).is_ok(),
        };
    }

    // A spread can only increase the number of prefix arguments.
    let prefix = xs.len() - 3;
    if !target.arity.allows_prefix(prefix) {
        return false;
    }
    let Some(Value::List(items)) = analyze(scope, &xs[xs.len() - 1]).known_value() else {
        return true;
    };
    if target.check_arity(prefix + items.len()).is_err() {
        return false;
    }
    if !target.has_syntax() {
        return true;
    }
    if prefix == 0 {
        return target.check_operands(items.iter()).is_ok();
    }
    let Some(mut values): Option<Vec<&Value>> = xs
        .iter()
        .skip(2)
        .take(prefix)
        .map(|arg| analyze(scope, arg).known_value())
        .collect()
    else {
        return true;
    };
    values.extend(items);
    target.check_operands(values.into_iter()).is_ok()
}
