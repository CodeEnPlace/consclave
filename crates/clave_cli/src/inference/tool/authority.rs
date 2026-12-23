//! A mind's committed configuration is its ceiling. Only host-generated births can add an ID.
//! Each restricted publication compares against the live root, so pruning history cannot reset authority.
use super::super::{ready_minds, symbol, text};
use clave_core::{
    Scope, Value,
    model_catalog::{ModelConfig, SandboxRank},
};
use std::{cell::RefCell, collections::BTreeMap};

struct Execution {
    owner: Value,
    initial: Option<SandboxRank>,
    births: Option<RefCell<BTreeMap<Value, Value>>>,
}

pub(in crate::inference) fn restricted(scope: Scope, owner: &Value, can_spawn: bool) -> Scope {
    let initial = live_rank(&scope, owner);
    scope.with_execution_context(Execution {
        owner: owner.clone(),
        initial,
        births: can_spawn.then(RefCell::default),
    })
}

fn execution(scope: &Scope) -> Option<&Execution> {
    scope.execution_context::<Execution>()
}

pub(in crate::inference) fn owner(scope: &Scope) -> Option<&Value> {
    Some(&execution(scope)?.owner)
}

// Inspect only authority-relevant fields. In particular, never demand volatile stream or tool results.
// A dynamic envelope could normalize into a different event at snapshot time and must fail closed.
fn configurations(history: Option<&Value>) -> Result<Vec<(&Value, Option<ModelConfig>)>, String> {
    let Some(history) = history else {
        return Ok(vec![]);
    };
    let Value::List(events) = history.datum() else {
        return Err("model authority requires a concrete mind history".into());
    };
    let mut out = Vec::new();
    let (mut p, mut m, mut l) = (None, None, None);
    for e in events.iter() {
        let Value::List(fields) = e.datum() else {
            if dynamic(e) {
                return Err("dynamic mind event envelope".into());
            }
            continue;
        };
        let Some(kind) = fields.get(2) else { continue };
        if dynamic(kind) {
            return Err("dynamic mind event kind".into());
        }
        if symbol(kind) != Some("configure") {
            continue;
        }
        let Some(Value::Map(data)) = fields.get(3).map(Value::datum) else {
            return Err("invalid configuration event".into());
        };
        for key in data.keys() {
            if dynamic(key) {
                return Err("dynamic configuration key".into());
            }
        }
        if let Some(v) = data.get(&Value::sym("provider")) {
            p = Some(text(v).ok_or("invalid configuration provider")?);
        }
        if let Some(v) = data.get(&Value::sym("model")) {
            m = Some(text(v).ok_or("invalid configuration model")?);
        }
        if let Some(v) = data.get(&Value::sym("thinking_level")) {
            l = Some(symbol(v).ok_or("invalid configuration thinking level")?);
        }
        let tuple = p
            .zip(m)
            .zip(l)
            .and_then(|((p, m), l)| ModelConfig::lookup(p, m, l));
        out.push((e, tuple));
    }
    Ok(out)
}

fn dynamic(value: &Value) -> bool {
    matches!(
        value.datum(),
        Value::Volatile(_) | Value::External(..) | Value::Settling(..)
    )
}

fn rank(history: Option<&Value>) -> Option<SandboxRank> {
    configurations(history)
        .ok()?
        .last()?
        .1
        .map(ModelConfig::rank)
}

fn live_rank(scope: &Scope, id: &Value) -> Option<SandboxRank> {
    rank(ready_minds(scope)?.get(id))
}

fn permitted(requested: Option<SandboxRank>, ceiling: Option<SandboxRank>) -> Result<(), String> {
    if requested
        .zip(ceiling)
        .is_some_and(|(requested, max)| requested <= max)
    {
        Ok(())
    } else {
        Err("model rank exceeds mind authority or is unranked".into())
    }
}

// r[impl minds.model-ratchet]
pub(in crate::inference) fn check_selection(
    scope: &Scope,
    id: &Value,
    provider: &str,
    model: &str,
    level: &str,
) -> Result<(), String> {
    let Some(ctx) = execution(scope) else {
        return Ok(());
    };
    if id != &ctx.owner {
        return Err("a mind tool may only edit its own history".into());
    }
    let limit = live_rank(scope, id).min(ctx.initial);
    permitted(
        ModelConfig::lookup(provider, model, level).map(ModelConfig::rank),
        limit,
    )
}

pub(in crate::inference) fn permit_child(
    scope: &Scope,
    id: &Value,
    history: &Value,
) -> Result<(), String> {
    let ctx = execution(scope).ok_or("no current mind")?;
    let receipts = ctx
        .births
        .as_ref()
        .ok_or("only a mind tool may spawn a child")?;
    permitted(
        rank(Some(history)),
        live_rank(scope, &ctx.owner).min(ctx.initial),
    )?;
    receipts.borrow_mut().insert(id.clone(), history.clone());
    Ok(())
}

pub(super) fn verify_child(
    scope: &Scope,
    id: &Value,
    history: &Value,
    current_parent: Option<&Value>,
    next_parent: Option<&Value>,
) -> Result<(), String> {
    let ctx = execution(scope).ok_or("a mind tool may only edit its own history")?;
    if !ctx
        .births
        .as_ref()
        .is_some_and(|r| r.borrow().get(id) == Some(history))
    {
        return Err("a mind tool may only edit its own history or spawn a child".into());
    }
    let ceiling = rank(current_parent).min(rank(next_parent)).min(ctx.initial);
    permitted(rank(Some(history)), ceiling)
}

pub(super) fn verify_change(
    scope: &Scope,
    before: Option<&Value>,
    after: Option<&Value>,
) -> Result<(), String> {
    let old = configurations(before)?;
    let next = configurations(after)?;
    if old == next || next.is_empty() {
        return Ok(());
    }
    let previous = old.last().and_then(|(_, c)| *c).map(ModelConfig::rank);
    let mut ceiling = execution(scope).map_or(previous, |x| previous.min(x.initial));
    let common = old.iter().zip(&next).take_while(|(a, b)| a == b).count();
    for (_, config) in &next[common..] {
        let new = config.map(ModelConfig::rank);
        permitted(new, ceiling)?;
        ceiling = new;
    }
    // Removing the last configuration can expose a much older, higher-ranked model.
    permitted(
        next.last().and_then(|(_, c)| *c).map(ModelConfig::rank),
        ceiling,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use clave_core::{eval::Publisher, read};

    // r[verify minds.model-ratchet]
    #[test]
    fn partial_configurations_pruning_and_unranked_history_preserve_the_ceiling() {
        let scope = Scope::initial();
        let high = read(
            r#"(a t configure {model "claude-opus-4-7" provider "anthropic" thinking_level max})"#,
        )
        .unwrap();
        let low =
            read(r#"(b t configure {model "echo" provider "test" thinking_level none})"#).unwrap();
        let partial = read(r#"(c t configure {model "tool"})"#).unwrap();
        let top = Value::list([high.clone()]);
        let downgraded = Value::list([high.clone(), low.clone()]);
        let peer = Value::list([high.clone(), low.clone(), partial]);
        let unranked = Value::list([read(
            r#"(a t configure {model "unknown" provider "test" thinking_level none})"#,
        )
        .unwrap()]);
        let empty = Value::list([]);
        assert!(verify_change(&scope, Some(&top), Some(&downgraded)).is_ok());
        assert!(verify_change(&scope, Some(&downgraded), Some(&peer)).is_ok());
        assert!(verify_change(&scope, Some(&downgraded), Some(&top)).is_err());
        assert!(
            verify_change(
                &scope,
                Some(&downgraded),
                Some(&Value::list([low.clone(), high]))
            )
            .is_err()
        );
        assert!(verify_change(&scope, Some(&downgraded), Some(&empty)).is_ok());
        assert!(verify_change(&scope, Some(&empty), Some(&peer)).is_err());
        assert!(verify_change(&scope, Some(&unranked), Some(&top)).is_err());
        assert!(verify_change(&scope, Some(&unranked), Some(&unranked)).is_ok());
        assert!(verify_change(&scope, Some(&downgraded), Some(&unranked)).is_err());
    }

    // r[verify minds.model-ratchet]
    #[test]
    fn dynamic_authority_fields_are_refused_but_stream_payloads_remain_live() {
        let publisher = Publisher::new(Value::String("draft".into()));
        let volatile = publisher.value();
        let configure = Value::sym("configure");
        let make_event =
            |kind, body| Value::list([Value::sym("id"), Value::sym("time"), kind, body]);
        let baseline = Value::list([read(
            r#"(a t configure {provider "test" model "echo" thinking_level none})"#,
        )
        .unwrap()]);
        for event in [
            volatile.clone(),
            make_event(volatile.clone(), Value::list([])),
            make_event(configure.clone(), volatile.clone()),
            make_event(
                configure.clone(),
                Value::Map(im::ordmap! { Value::sym("model") => volatile.clone() }),
            ),
            make_event(
                configure,
                Value::Map(im::ordmap! { volatile.clone() => Value::sym("high") }),
            ),
        ] {
            let history = Value::list([event]);
            assert!(verify_change(&Scope::initial(), Some(&baseline), Some(&history)).is_err());
        }
        let history = Value::list([make_event(
            Value::sym("stream"),
            Value::Map(im::ordmap! {Value::sym("parts") => volatile}),
        )]);
        assert!(verify_change(&Scope::initial(), Some(&baseline), Some(&history)).is_ok());
    }
}
