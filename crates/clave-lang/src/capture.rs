//! Specialize a callable's lexical references in its stored source. Runtime values are inserted directly;
//! a quoted symbol or list denotes an operand, including the original syntax supplied to a partial macro.
use crate::{Bindings, Object, Value};
use im::{OrdMap, OrdSet, Vector};

// r[impl function.capture]
// r[impl function.partial]
pub(crate) fn inline(
    parameters: &Vector<Value>,
    body: &Vector<Value>,
    captures: &Bindings,
) -> (Vector<Value>, Vector<Value>) {
    if captures.is_empty() {
        return (parameters.clone(), body.clone());
    }
    let specialize = |mirrors| {
        let mut env = Environment {
            available: captures.clone(),
            conditional: OrdSet::new(),
            mirrors,
        };
        let mut needed = Bindings::new();
        let params = env.parameters(parameters, &mut needed);
        let output = env.sequence(body.iter(), &mut needed);
        (params, output, needed)
    };
    let (mut params, mut output, mut needed) = specialize(OrdMap::new());
    if needed.is_empty() {
        return (params, output);
    }
    // A later formal can reuse a capture's name after earlier defaults have read and changed it.
    // Each reached let still binds the public name and returns its original binding map.
    let mut mirrors = OrdMap::new();
    for name in parameters
        .iter()
        .filter_map(parameter_name)
        .filter(|name| needed.contains_key(*name))
    {
        let mut fresh = format!("$capture:{name}");
        while parameters.iter().chain(body).any(|v| mentions(v, &fresh))
            || captures.contains_key(&fresh)
        {
            fresh.push('$');
        }
        mirrors.insert(name.to_owned(), fresh);
    }
    if !mirrors.is_empty() {
        (params, output, needed) = specialize(mirrors.clone());
    }

    // Conditional bindings must start in the same frame as optional defaults and the body. Forward
    // only supplied arguments; the inner procedure binds omitted defaults and runs each exactly once.
    let mut bound: Vector<_> = needed
        .keys()
        .map(|name| Value::sym(mirrors.get(name).unwrap_or(name)))
        .collect();
    bound.append(params.clone());
    let proc = Value::list(
        [Value::sym("proc"), Value::List(bound)]
            .into_iter()
            .chain(output),
    );
    let mut call: Vector<_> = [Value::sym("apply"), proc].into_iter().collect();
    call.extend(needed.values().map(literal));
    let required = params
        .iter()
        .take_while(|p| matches!(p,Value::Symbol(s) if s!="&"))
        .count();
    let mut forwarding: Vector<_> = (0..required)
        .map(|i| Value::sym(format!("$arg{i}")))
        .collect();
    call.extend(forwarding.iter().cloned());
    forwarding.push_back(Value::sym("&"));
    forwarding.push_back(Value::sym("$rest"));
    call.push_back(Value::sym("$rest"));
    (forwarding, Vector::unit(Value::List(call)))
}

// r[impl function.capture]
fn mentions(value: &Value, name: &str) -> bool {
    match value {
        Value::Symbol(s) => s == name,
        Value::List(xs) => xs.iter().any(|v| mentions(v, name)),
        Value::Map(map) => map
            .entries
            .iter()
            .any(|(k, v)| mentions(k, name) || mentions(v, name)),
        _ => false,
    }
}

// r[impl function.capture]
fn parameter_name(parameter: &Value) -> Option<&str> {
    match parameter {
        Value::Symbol(name) => Some(name),
        Value::List(pair) if pair.len() == 2 => parameter_name(&pair[0]),
        _ => None,
    }
}

// r[impl function.capture]
fn literal(value: &Value) -> Value {
    match value {
        Value::Symbol(s) if s != "true" && s != "false" => crate::source::quoted(value.clone()),
        Value::List(items) if !items.is_empty() && !value.is_procedure() => {
            crate::source::quoted(value.clone())
        }
        _ => value.clone(),
    }
}

// r[impl function.capture]
fn reserved(value: &Value) -> Option<&str> {
    let value = match value {
        Value::Symbol(name) => crate::stock(name)?,
        v => v,
    };
    match value {
        Value::Native(p) if p.syntax_rule().is_some() => Some(p.name),
        _ => None,
    }
}

// r[impl function.capture]
#[derive(Clone)]
struct Environment {
    available: Bindings,
    conditional: OrdSet<String>,
    mirrors: OrdMap<String, String>,
}

// r[impl function.capture]
impl Environment {
    // r[impl function.capture]
    fn shadow(&mut self, name: &str) {
        self.available.remove(name);
        self.conditional.remove(name);
    }

    // r[impl function.capture]
    fn merge(&mut self, left: &Self, right: &Self) {
        for name in self.available.clone().keys() {
            match (
                left.available.contains_key(name),
                right.available.contains_key(name),
            ) {
                (false, false) => self.shadow(name),
                (true, true)
                    if !left.conditional.contains(name) && !right.conditional.contains(name) => {}
                _ => {
                    self.conditional.insert(name.clone());
                }
            }
        }
    }

    // r[impl function.capture]
    fn parameters(&mut self, parameters: &Vector<Value>, needed: &mut Bindings) -> Vector<Value> {
        parameters
            .iter()
            .map(|param| {
                let rewritten = match param {
                    Value::List(pair) if pair.len() == 2 => {
                        // A caller supplying an optional argument skips the default, including its bindings.
                        let before = self.clone();
                        let mut default = before.clone();
                        let value = default.expr(&pair[1], needed);
                        self.merge(&before, &default);
                        Value::list([pair[0].clone(), value])
                    }
                    p => p.clone(),
                };
                if let Some(name) = parameter_name(param) {
                    self.mirrors.remove(name);
                    self.shadow(name);
                }
                rewritten
            })
            .collect()
    }

    // r[impl function.capture]
    fn sequence<'a>(
        &mut self,
        forms: impl Iterator<Item = &'a Value>,
        needed: &mut Bindings,
    ) -> Vector<Value> {
        forms.map(|form| self.expr(form, needed)).collect()
    }

    // r[impl function.capture]
    fn expr(&mut self, value: &Value, needed: &mut Bindings) -> Value {
        if self.available.is_empty() && self.mirrors.is_empty() {
            return value.clone();
        }
        let forms = match value {
            Value::Symbol(name)
                if name != "true" && name != "false" && reserved(value).is_none() =>
            {
                if let Some(v) = self.available.get(name) {
                    if self.conditional.contains(name) {
                        needed.insert(name.clone(), v.clone());
                        if let Some(mirror) = self.mirrors.get(name) {
                            return Value::sym(mirror);
                        }
                    } else {
                        return literal(v);
                    }
                }
                return value.clone();
            }
            Value::List(xs) if !xs.is_empty() => xs,
            _ => return value.clone(),
        };
        if matches!(forms.front(), Some(Value::Symbol(s)) if s == "proc" || s == "macro-proc") {
            return value.clone();
        }
        let head = self.expr(&forms[0], needed);
        let mut out = Vector::unit(head.clone());
        match reserved(&head) {
            Some("quote" | "lock" | "unlock" | "clave/locked-by") => {
                out.extend(forms.iter().skip(1).cloned())
            }
            Some("quasiquote") if forms.len() == 2 => {
                out.push_back(self.template(&forms[1], 1, needed))
            }
            Some("fn" | "macro") if let Some(Value::List(params)) = forms.get(1) => {
                let definite = self
                    .available
                    .iter()
                    .filter(|(k, _)| !self.conditional.contains(*k))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let body = forms.iter().skip(2).cloned().collect();
                let (params, body) = inline(params, &body, &definite);
                // An unresolved conditional belongs to the enclosing activation. Conditional bindings
                // introduced inside this nested callable instead live in its own specialized frame.
                let mut outer = self.clone();
                for name in definite.keys() {
                    outer.available.remove(name);
                    outer.mirrors.remove(name);
                }
                out.push_back(Value::List(outer.parameters(&params, needed)));
                out.append(outer.sequence(body.iter(), needed));
            }
            Some("let") => {
                let mut updates = Vector::unit(Value::sym("let"));
                let mut iter = forms.iter().skip(1);
                while let Some(key) = iter.next() {
                    out.push_back(key.clone());
                    if let Some(init) = iter.next() {
                        out.push_back(self.expr(init, needed));
                        if let Value::Symbol(name) = key {
                            if let Some(mirror) = self.mirrors.get(name) {
                                updates.push_back(Value::sym(mirror));
                                updates.push_back(key.clone());
                            }
                            self.shadow(name)
                        }
                    }
                }
                if updates.len() > 1 {
                    let first = Value::list([
                        Value::sym("proc"),
                        Value::list([Value::sym("value"), Value::sym("ignored")]),
                        Value::sym("value"),
                    ]);
                    return Value::list([first, Value::List(out), Value::List(updates)]);
                }
            }
            Some("if") if forms.len() == 4 => {
                out.push_back(self.expr(&forms[1], needed));
                let mut yes = self.clone();
                let mut no = self.clone();
                out.push_back(yes.expr(&forms[2], needed));
                out.push_back(no.expr(&forms[3], needed));
                self.merge(&yes, &no);
            }
            Some(
                "peek"
                | "clave/is-pure"
                | "clave/is-unwindable"
                | "clave/is-plain"
                | "clave/is-external"
                | "clave/is-volatile",
            ) => {
                out.append(self.clone().sequence(forms.iter().skip(1), needed));
            }
            Some("do") => out.append(self.sequence(forms.iter().skip(1), needed)),
            _ => {
                // The operator may be rebound to a macro that skips some or all of its operands.
                let before = self.clone();
                let mut reached = before.clone();
                out.append(reached.sequence(forms.iter().skip(1), needed));
                self.merge(&before, &reached);
            }
        }
        Value::List(out)
    }

    // r[impl form.quasiquote]
    // r[impl function.capture]
    fn template(&mut self, value: &Value, level: usize, needed: &mut Bindings) -> Value {
        match value {
            Value::List(xs) => {
                if xs.len() == 2
                    && let Value::Symbol(op) = &xs[0]
                {
                    let nested = match op.as_str() {
                        "quasiquote" => Some(level + 1),
                        "unquote" | "unquote-splicing" => Some(level - 1),
                        _ => None,
                    };
                    if let Some(depth) = nested {
                        let arg = if depth == 0 {
                            self.expr(&xs[1], needed)
                        } else {
                            self.template(&xs[1], depth, needed)
                        };
                        return Value::list([xs[0].clone(), arg]);
                    }
                }
                Value::list(xs.iter().map(|v| self.template(v, level, needed)))
            }
            Value::Map(obj) => {
                let mut out = Object::default();
                for (key, value) in &obj.entries {
                    let rewritten = self.template(key, level, needed);
                    if let Some(owner) = obj.owners.get(key) {
                        out.owners.insert(rewritten.clone(), *owner);
                    }
                    out.entries
                        .insert(rewritten, self.template(value, level, needed));
                }
                Value::Map(out)
            }
            v => v.clone(),
        }
    }
}
