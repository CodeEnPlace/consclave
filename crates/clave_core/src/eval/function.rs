use super::{Scope, Step, evaluate, fresh_id, retention::Relink, scope::Locals};
use crate::{Fault, Value};
use im::Vector;
use std::{collections::HashSet, rc::Rc};

// r[impl value.variants]
// r[impl function.capture]
#[derive(Clone)]
pub struct Function {
    id: u64,
    signature: Rc<Signature>,
    body: Vector<Value>,
    pub(super) locals: Locals,
    pub(super) supplied: Vector<Value>,
    is_macro: bool,
}

impl Function {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn is_macro(&self) -> bool {
        self.is_macro
    }

    pub(super) fn relink(&self, relink: &mut Relink<'_>) -> Option<Self> {
        let body = relink.list(&self.body);
        let supplied = relink.list(&self.supplied);
        let mut locals = None;
        for (index, frame) in self.locals.iter().enumerate() {
            if let Some(frame) = frame.relink(relink) {
                locals
                    .get_or_insert_with(|| self.locals.clone())
                    .set(index, frame);
            }
        }
        let mut signature = None;
        for (index, (_, default)) in self.signature.optional.iter().enumerate() {
            if let Some(default) = relink.value(default) {
                signature
                    .get_or_insert_with(|| self.signature.as_ref().clone())
                    .optional[index]
                    .1 = default;
            }
        }
        if body.is_none() && supplied.is_none() && locals.is_none() && signature.is_none() {
            return None;
        }
        Some(Self {
            body: body.unwrap_or_else(|| self.body.clone()),
            supplied: supplied.unwrap_or_else(|| self.supplied.clone()),
            locals: locals.unwrap_or_else(|| self.locals.clone()),
            signature: signature
                .map(Rc::new)
                .unwrap_or_else(|| self.signature.clone()),
            ..self.clone()
        })
    }

    pub(super) fn trace(&self, work: &mut Vec<Value>) {
        work.extend(self.body.iter().cloned());
        work.extend(self.supplied.iter().cloned());
        work.extend(self.signature.optional.iter().map(|(_, form)| form.clone()));
        for frame in &self.locals {
            frame.bindings.trace(work);
        }
    }
}

#[derive(Clone, Default)]
struct Signature {
    required: Vec<String>,
    optional: Vec<(String, Value)>,
    rest: Option<String>,
}

fn parameter_name(value: &Value) -> Result<&str, Fault> {
    match value {
        Value::Symbol(name) if name != "&" => Ok(name),
        _ => Err("expected a parameter name".into()),
    }
}

// r[impl function.arguments]
// r[impl function.parameters]
// r[impl eval.parameter-validation]
fn signature(parameters: &Value) -> Result<Signature, Fault> {
    let Value::List(parameters) = parameters else {
        return Err("expected a parameter list".into());
    };
    let mut signature = Signature::default();
    let mut seen = HashSet::new();
    let mut parameters = parameters.iter();
    while let Some(parameter) = parameters.next() {
        let (name, default) = match parameter {
            Value::Symbol(marker) if marker == "&" => {
                let rest = parameters.next().ok_or("expected a rest parameter name")?;
                let name = parameter_name(rest)?;
                if parameters.next().is_some() || !seen.insert(name) {
                    return Err("invalid rest parameter".into());
                }
                signature.rest = Some(name.to_owned());
                break;
            }
            Value::List(pair) if pair.len() == 2 => {
                (parameter_name(&pair[0])?, Some(pair[1].clone()))
            }
            parameter => (parameter_name(parameter)?, None),
        };
        if !seen.insert(name) {
            return Err(format!("duplicate parameter {name}"));
        }
        if let Some(default) = default {
            signature.optional.push((name.to_owned(), default));
        } else if signature.optional.is_empty() {
            signature.required.push(name.to_owned());
        } else {
            return Err("required parameters must precede optional parameters".into());
        }
    }
    Ok(signature)
}

// r[impl form.bindings]
// r[impl form.macro]
pub(super) fn construct(scope: &Scope, forms: &[Value], is_macro: bool) -> Result<Value, Fault> {
    let [parameters, body @ ..] = forms else {
        return Err("expected parameters and a body".into());
    };
    if body.is_empty() {
        return Err("expected a function body".into());
    }
    Ok(Value::Function(Rc::new(Function {
        id: fresh_id(),
        signature: Rc::new(signature(parameters)?),
        body: body.iter().cloned().collect(),
        locals: scope.locals.clone(),
        supplied: Vector::new(),
        is_macro,
    })))
}

pub(super) enum Call {
    Partial(Scope, Value),
    Body {
        scope: Scope,
        locals: Locals,
        form: Value,
    },
}

// r[impl function.defaults]
// r[impl function.partial]
// r[impl function.excess]
// r[impl function.body]
// r[impl function.late]
pub(super) async fn prepare(
    mut scope: Scope,
    function: Rc<Function>,
    arguments: Vec<Value>,
) -> Result<Call, Fault> {
    let signature = &function.signature;
    let arity = function.supplied.len() + arguments.len();
    if arity < signature.required.len() {
        let mut supplied = function.supplied.clone();
        supplied.extend(arguments);
        return Ok(Call::Partial(
            scope,
            Value::Function(Rc::new(Function {
                id: fresh_id(),
                signature: function.signature.clone(),
                body: function.body.clone(),
                locals: function.locals.clone(),
                supplied,
                is_macro: function.is_macro,
            })),
        ));
    }
    if signature.rest.is_none() && arity > signature.required.len() + signature.optional.len() {
        return Err("too many arguments".into());
    }

    let locals = std::mem::replace(&mut scope.locals, function.locals.clone());
    scope.push_frame();
    let mut arguments = function.supplied.iter().cloned().chain(arguments);
    for name in &signature.required {
        scope.bind_local(name, arguments.next().unwrap())?;
    }
    for (name, default) in &signature.optional {
        let value = if let Some(argument) = arguments.next() {
            argument
        } else {
            let value;
            (scope, value) = evaluate(scope, default.clone()).await?;
            value
        };
        scope.bind_local(name, value)?;
    }
    if let Some(name) = &signature.rest {
        scope.bind_local(name, Value::list(arguments))?;
    }
    let mut forms = function.body.iter();
    let form = forms
        .next_back()
        .expect("function body must contain a form");
    for form in forms {
        (scope, _) = evaluate(scope, form.clone()).await?;
    }
    Ok(Call::Body {
        scope,
        locals,
        form: form.clone(),
    })
}

// r[impl eval.macro-scope]
pub(super) async fn expand(
    scope: Scope,
    function: Rc<Function>,
    operands: Vec<Value>,
) -> Result<(Scope, Step), Fault> {
    match prepare(scope, function, operands).await? {
        Call::Partial(scope, value) => Ok((scope, Step::Return(value))),
        Call::Body {
            scope,
            locals,
            form,
        } => {
            let (mut scope, expanded) = evaluate(scope, form).await?;
            scope.locals = locals;
            Ok((scope, Step::Evaluate(expanded)))
        }
    }
}

impl Function {
    pub(super) fn source_form(&self) -> Value {
        let mut parameters: Vec<_> = self.signature.required.iter().map(Value::sym).collect();
        parameters.extend(
            self.signature
                .optional
                .iter()
                .map(|(name, default)| Value::list([Value::sym(name), default.clone()])),
        );
        if let Some(rest) = &self.signature.rest {
            parameters.extend([Value::sym("&"), Value::sym(rest)]);
        }
        Value::list(
            [
                Value::sym(if self.is_macro { "macro" } else { "fn" }),
                Value::list(parameters),
            ]
            .into_iter()
            .chain(self.body.iter().cloned()),
        )
    }

    pub(super) fn from_source(
        code: Value,
        locals: Locals,
        supplied: Vector<Value>,
        id: u64,
    ) -> Result<Value, Fault> {
        let Value::List(forms) = code else {
            return Err("expected function source".into());
        };
        let mut forms = forms.into_iter();
        let is_macro = match forms.next() {
            Some(Value::Symbol(name)) if name == "fn" => false,
            Some(Value::Symbol(name)) if name == "macro" => true,
            _ => return Err("expected fn or macro".into()),
        };
        let signature = signature(&forms.next().ok_or("expected parameters")?)?;
        let body: Vector<_> = forms.collect();
        if body.is_empty() || !supplied.is_empty() && supplied.len() >= signature.required.len() {
            return Err("invalid saved function".into());
        }
        Ok(Value::Function(Rc::new(Self {
            id,
            signature: Rc::new(signature),
            body,
            locals,
            supplied,
            is_macro,
        })))
    }
}
