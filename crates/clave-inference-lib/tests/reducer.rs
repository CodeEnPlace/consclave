//! Fetch only the substitutions the reducer recorded. Literal Lisp in tool output must stay data.
use clave_inference_lib::reducer::{Node, Reduction, printed_chars, reduce, reduce_with};
use clave_lang::{
    Object, Scope, Value, arbitrary::plain_value, evaluate, initial, print, read, source,
};
use futures::executor::block_on;
use proptest::prelude::*;

// r[verify minds.result-budget]
const ARCHIVE: &str = "minds/example/tool-results";

// r[verify minds.result-budget]
fn map(entries: impl IntoIterator<Item = (Value, Value)>) -> Value {
    Value::Map(Object {
        entries: entries.into_iter().collect(),
        ..Object::default()
    })
}

// r[verify minds.result-budget]
fn lookup(path: &[Value]) -> Value {
    source::tagged(
        "get-deep",
        [
            Value::sym(ARCHIVE),
            source::quoted(Value::list(
                [Value::String("call".into())]
                    .into_iter()
                    .chain(path.iter().cloned()),
            )),
        ],
    )
}

// r[verify minds.result-budget]
fn chars(value: &Value) -> usize {
    print(value).chars().count()
}

// r[verify minds.result-budget]
fn paths_at(value: &Value, depth: usize) -> Vec<Vec<Value>> {
    // r[verify minds.result-budget]
    fn visit(value: &Value, depth: usize, path: &mut Vec<Value>, paths: &mut Vec<Vec<Value>>) {
        if path.len() == depth {
            paths.push(path.clone());
            return;
        }
        let mut child = |key: Value, value: &Value| {
            path.push(key);
            visit(value, depth, path, paths);
            path.pop();
        };
        match value {
            Value::Map(map) => map
                .entries
                .iter()
                .for_each(|(key, value)| child(key.clone(), value)),
            Value::List(xs) => xs
                .iter()
                .enumerate()
                .for_each(|(i, value)| child(Value::num(i as f64), value)),
            _ => {}
        }
    }
    let mut found = Vec::new();
    visit(value, depth, &mut Vec::new(), &mut found);
    found
}

// A probe exposes each container's immediate slots and withholds oversized atoms.
// r[verify minds.result-budget]
async fn probe(scope: &Scope, path: Vec<Value>, limit: usize) -> Result<Node, clave_lang::Error> {
    let (_, value) = evaluate(scope.clone(), &lookup(&path)).await?;
    Ok(match value {
        Value::List(items) => Node::List(items.len()),
        Value::Map(map) => Node::Map(map.entries.keys().cloned().collect()),
        atom if chars(&atom) <= limit => Node::Value(atom),
        _ => Node::Oversized,
    })
}

proptest! {
    // r[verify minds.result-budget]
    #[test]
    fn bounded_character_count_matches_the_canonical_printer(value in any::<Value>(), budget in 0usize..256) {
        let size = chars(&value);
        for limit in [size, size.saturating_sub(1), budget] {
            prop_assert_eq!(printed_chars(&value, limit), (size <= limit).then_some(size));
        }
    }

    // r[verify minds.result-budget]
    #[test]
    fn lookups_reconstruct_generated_values_using_the_archived_source(
        key in plain_value(), value in any::<Value>(), replacement in plain_value(),
        padding in 256usize..512, suffix in "[a-zA-Z]{1,16}",
    ) {
        let mut scope = Scope { globals: initial(), ..Scope::default() };
        scope.bind_global("answer", value).unwrap();
        let (_, archived) = block_on(evaluate(scope.clone(), &read("(uneval answer)").unwrap())).unwrap();
        let archived = read(&print(&archived)).unwrap();
        let literal = lookup(&[Value::num(0.)]);
        let nested = map([(key.clone(), Value::String(format!("{}{suffix}", "界".repeat(padding))))]);
        let original = Value::list([literal, nested, archived]);
        let call = Value::String("call".into());
        let archive = map([(call.clone(), original.clone())]);
        scope.bind_global(ARCHIVE, archive).unwrap();
        scope.bind_global("answer", replacement).unwrap();

        // Saving one character forces substitution while leaving room for the compound path.
        let limit = chars(&original) - 1;
        let Reduction::Fits { value: reduced, depth: Some(depth) } =
            reduce(&original, &Value::sym(ARCHIVE), &[call], limit) else {
            prop_assert!(false, "oversized string under the map key must be reducible");
            unreachable!();
        };
        prop_assert!(chars(&reduced) <= limit);
        prop_assert!(depth > 0);
        let paths = paths_at(&original, depth);
        prop_assert!(!paths.is_empty());

        let mut restored = reduced;
        for relative in &paths {
            let path = source::quoted(Value::list(relative.clone()));
            let (_, emitted) = block_on(evaluate(scope.clone(),
                &source::tagged("get-deep", [source::quoted(restored.clone()), path.clone()]))).unwrap();
            prop_assert_eq!(&emitted, &lookup(relative));
            let (_, fetched) = block_on(evaluate(scope.clone(), &read(&print(&emitted)).unwrap())).unwrap();
            let (_, rebuilt) = block_on(evaluate(scope.clone(),
                &source::tagged("set-deep", [source::quoted(restored), path, source::quoted(fetched)]))).unwrap();
            restored = rebuilt;
        }
        prop_assert_eq!(restored, original);
    }

    // r[verify minds.result-budget]
    #[test]
    fn exact_printed_limit_retains_every_value_and_smaller_budgets_bound_every_fit(
        value in any::<Value>(), limit in 0usize..256
    ) {
        let archived = read(&print(&source::uneval(&value).unwrap())).unwrap();
        let root = Value::sym(ARCHIVE);
        let base = [Value::String("call".into())];
        let size = chars(&archived);
        let Reduction::Fits {value: exact, depth} = reduce(&archived, &root, &base, size) else {
            prop_assert!(false, "equality at the limit is a fit");
            unreachable!();
        };
        prop_assert_eq!(&exact, &archived);
        prop_assert_eq!(depth, None);
        // Enumerate each possible level using ordinary Lisp collection updates as the oracle.
        let scope = Scope { globals: initial(), ..Scope::default() };
        let mut deepest = (size <= limit).then(|| (None, archived.clone()));
        if deepest.is_none() {
            for depth in 1.. {
                let paths = paths_at(&archived, depth);
                if paths.is_empty() { break; }
                let mut candidate = archived.clone();
                for path in paths {
                    let replacement = lookup(&path);
                    let update = source::tagged("set-deep", [
                        source::quoted(candidate), source::quoted(Value::list(path)), source::quoted(replacement)
                    ]);
                    candidate = block_on(evaluate(scope.clone(), &update)).unwrap().1;
                }
                if chars(&candidate) <= limit {
                    deepest = Some((Some(depth), candidate));
                }
            }
        }
        let mut scope = scope;
        scope.bind_global(ARCHIVE, map([(base[0].clone(), archived.clone())])).unwrap();
        let reduced = reduce(&archived, &root, &base, limit);
        let projected = block_on(reduce_with(&root, &base, limit,
            |path, budget| probe(&scope, path, budget))).unwrap();
        prop_assert_eq!(&reduced, &projected);
        match reduced {
            Reduction::Fits { value, depth } => prop_assert_eq!(Some((depth, value)), deepest),
            Reduction::Blocked => prop_assert!(deepest.is_none()),
        }
    }

    // r[verify minds.result-budget]
    #[test]
    fn printed_references_fetch_original_runtime_identity_and_foreign_locks(
        generated in any::<Value>(), captured in plain_value(), replacement in plain_value(), key in any::<[u8; 8]>()
    ) {
        let mut scope = Scope { globals: initial(), ..Scope::default() };
        scope.bind_global("captured", captured).unwrap();
        let (_, closure) = block_on(evaluate(scope.clone(), &read("((fn (x) (fn () x)) captured)").unwrap())).unwrap();
        let owner = "3cdc9878de08c355da26249bc1461dd4160d248acc39b309b24087983af49783".parse().unwrap();
        let key = Value::Blob(key);
        let mut locked = Object::default();
        locked.entries.insert(key.clone(), closure.clone());
        locked.owners.insert(key, owner);
        let originals = vec![Value::String("🦀".repeat(1024)), generated, Value::Map(locked), closure];
        let call = Value::String("call".into());
        let expected: Vec<_> = (0..originals.len()).map(|i| lookup(&[Value::num(i as f64)])).collect();
        let limit = chars(&Value::list(expected.clone()));
        scope.bind_global(ARCHIVE, map([(call.clone(), Value::list(originals.clone()))])).unwrap();
        scope.bind_global("captured", replacement).unwrap();
        let result = block_on(reduce_with(&Value::sym(ARCHIVE), &[call], limit,
            |path, budget| probe(&scope, path, budget))).unwrap();
        let Reduction::Fits { value: Value::List(refs), depth: Some(1) } = result else {
            prop_assert!(false, "expected one lookup per top-level slot"); unreachable!()
        };
        prop_assert_eq!(refs.len(), originals.len());
        for ((emitted, form), original) in refs.iter().zip(expected).zip(originals) {
            prop_assert_eq!(emitted, &form);
            let (_, actual) = block_on(evaluate(scope.clone(), &read(&print(emitted)).unwrap())).unwrap();
            prop_assert_eq!(actual, original);
        }
    }

}

// r[verify minds.result-budget]
#[test]
fn each_depth_reduces_together_and_preserves_the_original_map_keys() {
    let root = Value::sym(ARCHIVE);
    let base = [Value::String("call".into())];
    let key = Value::list([Value::sym("get-deep"), Value::String("λ".into())]);
    let paths = [
        vec![Value::num(0.), key.clone()],
        vec![Value::num(1.), Value::num(0.)],
        vec![Value::num(1.), Value::num(1.)],
    ];
    let text = Value::String("界\n".repeat(512));
    let original = Value::list([
        map([(key.clone(), text.clone())]),
        Value::list([text, Value::num(1.)]),
    ]);
    let expected = Value::list([
        map([(key, lookup(&paths[0]))]),
        Value::list([lookup(&paths[1]), lookup(&paths[2])]),
    ]);
    for limit in [chars(&original) - 1, chars(&expected)] {
        let Reduction::Fits { value, depth } = reduce(&original, &root, &base, limit) else {
            panic!("the entire sibling depth fits");
        };
        assert_eq!(value, expected);
        assert_eq!(depth, Some(2));
    }
    // A tighter budget needs both shallower references.
    let expected = Value::list([lookup(&[Value::num(0.)]), lookup(&[Value::num(1.)])]);
    let Reduction::Fits { value, depth } = reduce(&original, &root, &base, chars(&expected)) else {
        panic!("the shallow frontier fits");
    };
    assert_eq!(value, expected);
    assert_eq!(depth, Some(1));
}

// r[verify minds.result-budget]
#[test]
fn tiny_budgets_and_oversized_keys_or_scalar_roots_can_be_blocked() {
    let root = Value::sym(ARCHIVE);
    let base = [Value::String("call".into())];
    let unicode = Value::String("🦀".repeat(10));
    assert_eq!(chars(&unicode), 12);
    assert!(matches!(
        reduce(&unicode, &root, &base, 12),
        Reduction::Fits { .. }
    ));
    let unshrinkable = map([(unicode.clone(), Value::num(0.))]);
    for value in [unicode, unshrinkable, Value::list([])] {
        for limit in [0, 1, chars(&value) - 1] {
            assert!(matches!(
                reduce(&value, &root, &base, limit),
                Reduction::Blocked
            ));
        }
    }
}

// r[verify minds.result-budget]
#[test]
fn literal_lookups_outside_the_selected_depth_remain_ordinary_data() {
    let literal = lookup(&[Value::num(99.)]);
    let mut leaf = Value::String("large".repeat(300));
    let mut replacement = lookup(&[
        Value::num(1.),
        Value::num(0.),
        Value::num(0.),
        Value::num(0.),
        Value::num(0.),
    ]);
    for _ in 0..4 {
        leaf = Value::list([leaf]);
        replacement = Value::list([replacement]);
    }
    let original = Value::list([literal.clone(), leaf]);
    let expected = Value::list([literal, replacement]);
    let Reduction::Fits { value, depth } = reduce(
        &original,
        &Value::sym(ARCHIVE),
        &[Value::String("call".into())],
        chars(&expected),
    ) else {
        panic!("exact deepest frontier must fit");
    };
    assert_eq!(depth, Some(5));
    assert_eq!(value, expected);
}

// r[verify minds.result-budget]
#[test]
fn references_stop_before_keys_that_the_lisp_printer_cannot_reconstruct() {
    let mut locked = Object::default();
    let owner = "3cdc9878de08c355da26249bc1461dd4160d248acc39b309b24087983af49783"
        .parse()
        .unwrap();
    locked.entries.insert(Value::sym("item"), Value::num(1.));
    locked.owners.insert(Value::sym("item"), owner);
    let native = clave_lang::stock("+").unwrap().clone();

    for key in [Value::Map(locked), Value::list([native])] {
        assert_ne!(read(&print(&key)).unwrap(), key);
        let inner = map([(key, Value::String("x".repeat(1000)))]);
        let source = Value::list([inner.clone()]);
        let root = Value::sym(ARCHIVE);
        let base = [Value::String("call".into())];
        let Reduction::Fits { value, depth } = reduce(&source, &root, &base, chars(&source) - 1)
        else {
            panic!("the enclosing map has a readable index");
        };
        assert_eq!(depth, Some(1));
        assert_eq!(value, Value::list([lookup(&[Value::num(0.)])]));
        assert!(matches!(
            reduce(&inner, &root, &base, chars(&inner) - 1),
            Reduction::Blocked
        ));
    }
}

// r[verify minds.result-budget]
#[test]
fn reducing_inside_a_loaded_subtree_keeps_its_entry_owners() {
    let (_, closure) = block_on(evaluate(Scope::default(), &read("(fn () 42)").unwrap())).unwrap();
    let owner = "3cdc9878de08c355da26249bc1461dd4160d248acc39b309b24087983af49783"
        .parse()
        .unwrap();
    let mut original = Object::default();
    original.entries.insert(Value::sym("kept"), closure.clone());
    original.owners.insert(Value::sym("kept"), owner);
    let large = Value::String("多".repeat(1000));
    original
        .entries
        .insert(Value::sym("nested"), Value::list([large.clone()]));
    let reference = lookup(&[Value::num(0.), Value::sym("nested"), Value::num(0.)]);
    let mut preview = original.clone();
    if let Value::List(ref items) = closure {
        preview.entries.insert(
            Value::sym("kept"),
            Value::list(
                (0..items.len())
                    .map(|i| lookup(&[Value::num(0.), Value::sym("kept"), Value::num(i as f64)])),
            ),
        );
    }
    preview
        .entries
        .insert(Value::sym("nested"), Value::list([reference.clone()]));
    let expected = Value::list([Value::Map(preview)]);
    let call = Value::String("call".into());
    let root = Value::sym(ARCHIVE);
    let result = block_on(reduce_with(
        &root,
        std::slice::from_ref(&call),
        chars(&expected),
        |path, _| {
            let node = if path.is_empty() {
                Node::List(1)
            } else {
                assert_eq!(path, [Value::num(0.)]);
                Node::Value(Value::Map(original.clone()))
            };
            std::future::ready(Ok::<_, std::convert::Infallible>(node))
        },
    ))
    .unwrap();
    assert_eq!(
        result,
        Reduction::Fits {
            value: expected,
            depth: Some(3)
        }
    );
    let mut scope = Scope {
        globals: initial(),
        ..Scope::default()
    };
    scope
        .bind_global(ARCHIVE, map([(call, Value::list([Value::Map(original)]))]))
        .unwrap();
    assert_eq!(
        block_on(evaluate(scope, &read(&print(&reference)).unwrap()))
            .unwrap()
            .1,
        large
    );
}
