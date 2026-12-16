use clave_core::{Outcome, Scope, Value, eval::run, print};
use futures::{executor::block_on, future::LocalBoxFuture};

fn identity(scope: Scope, _: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async move { Ok((scope, Value::list([]))) })
}

// r[verify writer.host-symbol]
#[test]
fn host_installation_names_the_handle_and_a_clave_alias_preserves_that_name() {
    block_on(async {
        let scope = Scope::initial()
            .with_binding("host callback", Value::Native("internal".into(), identity))
            .unwrap();
        let (scope, _) = run(scope, "(let alias |host callback|)").await.unwrap();
        let (_, alias) = run(scope, "alias").await.unwrap();
        assert_eq!(print(&alias), r#"(native "host callback")"#);
    });
}

// r[verify writer.host-symbol]
#[test]
fn source_rebinds_to_the_destination_callback_even_with_different_internal_names() {
    use clave_core::{Resolver, load_source, write_source};
    use std::{cell::Cell, rc::Rc};

    fn install(counter: Rc<Cell<u32>>, sample: f64) -> Scope {
        let resolver: Resolver = Rc::new(move |_| {
            counter.set(counter.get() + 1);
            Box::pin(async move { Ok(Value::num(sample)) })
        });
        Scope::initial()
            .with_binding("wall clock", Value::External("backend".into(), resolver))
            .unwrap()
    }

    let source_reads = Rc::new(Cell::new(0));
    let target_reads = Rc::new(Cell::new(0));
    let source = install(source_reads.clone(), 1.0);
    let target = install(target_reads.clone(), 2.0);
    let handle = load_source(&source, "|wall clock|").unwrap();
    let saved = write_source(&handle).unwrap();
    assert_eq!(saved, "|wall clock|");
    let copy = load_source(&target, &saved).unwrap();
    assert_eq!(source_reads.get(), 0);
    assert_eq!(target_reads.get(), 0);
    let Value::External(_, sample) = copy else {
        panic!("expected the restored host handle")
    };
    assert_eq!(block_on(sample(target)).unwrap(), Value::num(2.0));
    assert_eq!(source_reads.get(), 0);
    assert_eq!(target_reads.get(), 1);
}

// r[verify observation.identity]
#[test]
fn a_source_alias_preserves_occurrence_and_structural_value() {
    use clave_core::{load_source, read, write_source};
    use std::rc::Rc;
    let value = read("(list 1 2)").unwrap();
    let source = Value::source(value.clone());
    let scope = Scope::initial()
        .with_binding("entry", source.clone())
        .unwrap();
    let (_, list) = block_on(run(
        scope.clone(),
        "((fn () (let alias entry) (list alias (first alias))))",
    ))
    .unwrap();
    let Value::List(items) = list else { panic!() };
    let (Value::Source(a), Value::Source(b)) = (&source, &items[0]) else {
        panic!()
    };
    assert!(Rc::ptr_eq(a, b));
    assert_eq!(items[1], Value::sym("list"));
    assert_eq!(source, value);
    let restored = load_source(&scope, &write_source(&source).unwrap()).unwrap();
    assert_eq!(restored, source);
    assert!(!matches!(restored, Value::Source(_)));
}

// r[verify observation.preview]
#[test]
fn preview_permission_belongs_to_each_host_value() {
    let scope = Scope::initial()
        .with_binding("floor", Value::Native("spoof".into(), identity))
        .unwrap()
        .with_binding(
            "safe",
            Value::PreviewNative("same callback".into(), identity),
        )
        .unwrap();
    let (scope, _) = block_on(run(scope, "(let a safe b floor)")).unwrap();
    assert!(matches!(scope.global("a"), Some(Value::PreviewNative(..))));
    assert!(matches!(scope.global("b"), Some(Value::Native(..))));
    assert!(matches!(scope.global("gensym"), Some(Value::Native(..))));
}
