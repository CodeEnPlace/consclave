use super::{check_selection, permit_child, restricted, tool_updates};
use clave_core::{Scope, Value, read};

// r[verify minds.model-ratchet]
#[test]
fn a_pending_child_receipt_cannot_outlive_a_human_demotion() {
    let id = Value::String("parent01".into());
    let child_id = Value::String("child001".into());
    let high = read(
        r#"{ "parent01" (("event001" "2026-01-01T00:00:00Z" configure
        {provider "openai" model "gpt-5.4-2026-03-05" thinking_level xhigh})) }"#,
    )
    .unwrap();
    let before = Scope::initial()
        .with_binding("minds", high.clone())
        .unwrap();
    let running = restricted(before.clone(), &id, true);
    let child = read(
        r#"(("event002" "2026-01-01T00:00:01Z" configure
        {provider "anthropic" model "claude-opus-4-7" thinking_level max}))"#,
    )
    .unwrap();
    permit_child(&running, &child_id, &child).unwrap();
    let Value::Map(minds) = high else {
        unreachable!()
    };
    let draft = running
        .with_binding("minds", Value::Map(minds.update(child_id, child)))
        .unwrap();
    assert!(tool_updates(&id, &before, &before, &draft, None).is_ok());

    let low = read(
        r#"{ "parent01" (("event001" "2026-01-01T00:00:00Z" configure
        {provider "openai" model "gpt-5.4-2026-03-05" thinking_level xhigh})
        ("event003" "2026-01-01T00:00:02Z" configure
        {provider "test" model "tool" thinking_level none})) }"#,
    )
    .unwrap();
    let latest = before.clone().with_binding("minds", low.clone()).unwrap();
    assert!(tool_updates(&id, &latest, &before, &draft, None).is_err());
    assert_eq!(latest.global("minds"), Some(low));
}

// r[verify minds.model-ratchet]
#[test]
fn human_promotion_applies_to_new_executions_only() {
    let id = Value::String("parent01".into());
    let low = read(
        r#"{ "parent01" (("event001" "2026-01-01T00:00:00Z" configure
        {provider "test" model "tool" thinking_level none})) }"#,
    )
    .unwrap();
    let initial = Scope::initial().with_binding("minds", low).unwrap();
    let running = restricted(initial.clone(), &id, true);
    let high = read(
        r#"{ "parent01" (("event001" "2026-01-01T00:00:00Z" configure
        {provider "test" model "tool" thinking_level none})
        ("event002" "2026-01-01T00:00:01Z" configure
        {provider "openai" model "gpt-5.4-2026-03-05" thinking_level xhigh})) }"#,
    )
    .unwrap();
    let latest = initial.clone().with_binding("minds", high).unwrap();
    let resumed = running.merge_updates(&initial, &latest);
    assert!(check_selection(&resumed, &id, "anthropic", "claude-opus-4-7", "max").is_err());
    let fresh = restricted(latest, &id, true);
    assert!(check_selection(&fresh, &id, "anthropic", "claude-opus-4-7", "max").is_ok());
}
