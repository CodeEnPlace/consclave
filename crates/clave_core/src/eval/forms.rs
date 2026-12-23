use super::{Scope, Step, evaluate, function, with_evaluation_depth};
use crate::{Fault, Outcome, Value};
use futures::future::LocalBoxFuture;
use im::OrdMap;

// r[impl form.quote]
pub(super) fn quote(value: Value) -> Value {
    Value::list([Value::sym("quote"), value])
}

pub(super) enum SpecialForm {
    Peek,
    Quote,
    RestoreValue,
    Bindings,
    InspectPath,
    ReplacePath,
    Quasiquote,
    Cond,
    Let,
    Function,
    Macro,
    Gc,
}

impl SpecialForm {
    // r[impl error.control]
    pub(super) fn named(name: &str) -> Option<Self> {
        Some(match name {
            "peek" => Self::Peek,
            "quote" => Self::Quote,
            "clave/bindings" => Self::Bindings,
            "clave/inspect-path" => Self::InspectPath,
            "clave/replace-path" => Self::ReplacePath,
            "restore-value" => Self::RestoreValue,
            "quasiquote" => Self::Quasiquote,
            "cond" => Self::Cond,
            "let" => Self::Let,
            "fn" => Self::Function,
            "macro" => Self::Macro,
            "gc" => Self::Gc,
            _ => return None,
        })
    }

    pub(super) async fn run(self, scope: Scope, forms: &[Value]) -> Result<(Scope, Step), Fault> {
        match self {
            Self::Bindings if forms.is_empty() => {
                let root = scope.global_bindings();
                Ok((scope, Step::Return(root)))
            }
            Self::Bindings => Err("clave/bindings expects no operands".into()),
            Self::InspectPath => super::browse::inspect(scope, forms).map(returned),
            Self::ReplacePath => super::browse::replace(scope, forms).map(returned),
            Self::Peek => {
                let (_, source) =
                    super::observation::inspect(scope.clone(), unary("peek", forms)?).await?;
                let result = super::observation::peek(&scope, &source).await?;
                let sample = Box::pin(super::volatile::sample(result, scope.read_only)).await?;
                Ok((scope, Step::Return(sample)))
            }
            Self::RestoreValue => {
                let value = super::source::restore(&scope, forms)?;
                Ok((scope, Step::Return(value)))
            }
            Self::Quote => unary("quote", forms).map(|value| {
                (
                    scope,
                    Step::Return(match value {
                        Value::List(..) | Value::Symbol(..) => Value::source(value),
                        value => value,
                    }),
                )
            }),
            Self::Quasiquote => template(scope, unary("quasiquote", forms)?, 1)
                .await
                .map(returned),
            Self::Cond => condition(scope, forms).await,
            Self::Let => scope.bind_group(forms).await.map(returned),
            Self::Function | Self::Macro => {
                let value = function::construct(&scope, forms, matches!(self, Self::Macro))?;
                Ok((scope, Step::Return(value)))
            }
            Self::Gc if forms.is_empty() => scope.collect().map(returned),
            Self::Gc => Err("gc takes no operands".into()),
        }
    }
}

fn unary(name: &str, forms: &[Value]) -> Result<Value, Fault> {
    let [value] = forms else {
        return Err(format!("{name} expects one operand"));
    };
    Ok(value.clone())
}

fn returned((scope, value): (Scope, Value)) -> (Scope, Step) {
    (scope, Step::Return(value))
}

// r[impl form.cond]
// r[impl eval.conditions]
async fn condition(mut scope: Scope, branches: &[Value]) -> Result<(Scope, Step), Fault> {
    let clauses = branches
        .iter()
        .map(|branch| match branch.datum() {
            Value::List(pair) if pair.len() == 2 => Ok((&pair[0], &pair[1])),
            _ => Err("cond expects (condition expression) clauses"),
        })
        .collect::<Result<Vec<_>, _>>()?;
    for (test, expression) in clauses {
        let value;
        (scope, value) = evaluate(scope, test.clone()).await?;
        if !matches!(value.datum(), Value::Symbol(symbol) if symbol == "false") {
            return Ok((scope, Step::Evaluate(expression.clone())));
        }
    }
    Ok((scope, Step::Return(Value::list([]))))
}

fn operator(value: &Value) -> Option<&str> {
    match value.datum() {
        Value::List(list) => match list.front().map(Value::datum) {
            Some(Value::Symbol(symbol)) => Some(symbol),
            _ => None,
        },
        _ => None,
    }
}

fn template_operand(name: &str, value: &Value) -> Result<Value, Fault> {
    match value.datum() {
        Value::List(list) if list.len() == 2 => Ok(list[1].clone()),
        _ => Err(format!("{name} expects one operand")),
    }
}

// r[impl form.quasiquote]
// r[impl eval.quasiquote]
fn template(scope: Scope, value: Value, depth: usize) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(with_evaluation_depth(scope, move |mut scope| async move {
        match operator(&value) {
            Some("unquote") if depth == 1 => {
                return evaluate(scope, template_operand("unquote", &value)?).await;
            }
            Some("unquote-splicing") if depth == 1 => {
                return Err("unquote-splicing requires a list element".into());
            }
            Some(name @ ("quasiquote" | "unquote" | "unquote-splicing")) => {
                let depth = if name == "quasiquote" {
                    depth + 1
                } else {
                    depth - 1
                };
                let (scope, inner) =
                    template(scope, template_operand(name, &value)?, depth).await?;
                return Ok((scope, Value::list([Value::sym(name), inner])));
            }
            _ => {}
        }
        match value {
            Value::List(list) => {
                let mut values = Vec::new();
                for entry in list {
                    let value;
                    if depth == 1 && operator(&entry) == Some("unquote-splicing") {
                        (scope, value) =
                            evaluate(scope, template_operand("unquote-splicing", &entry)?).await?;
                        let Value::List(list) = value.into_datum() else {
                            return Err("unquote-splicing expects a list".into());
                        };
                        values.extend(list);
                    } else {
                        (scope, value) = template(scope, entry, depth).await?;
                        values.push(value);
                    }
                }
                Ok((scope, Value::list(values)))
            }
            Value::Map(map) => {
                let mut values = OrdMap::new();
                for (key, value) in map {
                    let (next, key) = template(scope, key, depth).await?;
                    let (next, value) = template(next, value, depth).await?;
                    scope = next;
                    values.insert(key, value);
                }
                Ok((scope, Value::Map(values)))
            }
            value => Ok((scope, value)),
        }
    }))
}
