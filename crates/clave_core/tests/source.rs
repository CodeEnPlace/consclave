use clave_core::{Scope, Session, Value, eval::run, load_source, print, write_source};
use futures::executor::block_on;
use std::{cell::Cell, rc::Rc};

// r[verify writer.source] r[verify writer.host-symbol]
#[test]
fn raw_host_names_and_literal_data_reload_in_a_fresh_scope() {
    let reads = Rc::new(Cell::new(0));
    let count = reads.clone();
    let clock = Value::External(
        "clock sample".into(),
        Rc::new(move |_| {
            count.set(count.get() + 1);
            Box::pin(async { Ok(Value::num(7.0)) })
        }),
    );
    let scope = Scope::initial()
        .with_binding("clock sample", clock.clone())
        .unwrap();
    let native = block_on(run(scope.clone(), "*")).unwrap().1;
    assert_eq!(write_source(&native).unwrap(), "*");
    assert_eq!(write_source(&clock).unwrap(), "|clock sample|");
    assert!(matches!(
        load_source(&scope, "|clock sample|").unwrap(),
        Value::External(..)
    ));
    let value = Value::list([
        Value::sym("missing"),
        clock.clone(),
        native,
        Value::Map([(clock, Value::sym("1"))].into_iter().collect()),
    ]);
    let text = write_source(&value).unwrap();
    assert_eq!(load_source(&scope, &text).unwrap(), value);
    assert_eq!(block_on(run(scope.clone(), &text)).unwrap().1, value);
    assert_eq!(reads.get(), 0);
    let (_, sample) = block_on(run(scope, "|clock sample|")).unwrap();
    assert_eq!(sample, Value::num(7.0));
    assert_eq!(reads.get(), 1);
}

// r[verify writer.closures] r[verify writer.identity]
#[test]
fn mutual_captures_partial_calls_and_macros_survive_reload() {
    block_on(async {
        let mut session = Session::default();
        let original = session.submit("((fn (n) (let f (fn (x) (cond ((<= x 0) n) (true (g (- x 1))))) g (fn (x) (cond ((<= x 0) global) (true (f (- x 1))))) p (fn (x y (z y) & r) (list n x y z r)) m (macro (x) (list 'quote (list n x)))) (list f f g (p 10) m)) 8)").await.unwrap();
        let text = write_source(&original).unwrap();
        let target = Scope::initial()
            .with_binding("global", Value::num(73.0))
            .unwrap();
        let Value::List(values) = load_source(&target, &text).unwrap() else {
            panic!()
        };
        assert_eq!(values[0], values[1]);
        assert_ne!(values[0], values[2]);
        let target = target
            .with_binding("f", values[0].clone())
            .unwrap()
            .with_binding("g", values[2].clone())
            .unwrap()
            .with_binding("p", values[3].clone())
            .unwrap()
            .with_binding("m", values[4].clone())
            .unwrap();
        let (_, result) = run(
            target,
            "(list (f 20) (f 19) (g 20) (p 11) (p 11 12 13) (m unknown))",
        )
        .await
        .unwrap();
        assert_eq!(
            print(&result),
            "(8 73 73 (8 10 11 11 ()) (8 10 11 12 (13)) (8 unknown))"
        );
    });
}

// r[verify writer.identity]
#[test]
fn gensyms_have_new_identities_with_the_original_aliases() {
    block_on(async {
        let mut session = Session::default();
        let original = session
            .submit("((fn (g) (list g g (gensym))) (gensym))")
            .await
            .unwrap();
        let Value::List(copy) =
            load_source(session.root(), &write_source(&original).unwrap()).unwrap()
        else {
            panic!()
        };
        assert_eq!(copy[0], copy[1]);
        assert_ne!(copy[0], copy[2]);
        let Value::List(original) = original else {
            panic!()
        };
        assert_ne!(copy[0], original[0]);
    });
}

// r[verify writer.source]
#[test]
fn invalid_graphs_return_language_errors() {
    for source in [
        "(restore-value ())",
        "(restore-value (42) ())",
        "(restore-value ((list (ref 1))) (ref 0))",
        "(restore-value ((list (ref 0))) (ref 0))",
        "(restore-value () (ref NaN))",
        "(restore-value () (ref -1))",
        "(restore-value ((map 'a)) (ref 0))",
        "(restore-value ((map 'a 1 'a 2)) (ref 0))",
        "(restore-value ((closure 0 '(fn () 0) ((1 2)) ())) (ref 0))",
        "(restore-value ((closure 0 '(fn () 0) (('x (ref 9))) ())) (ref 0))",
        "(restore-value ((closure 0 '(fn () 0) () (1))) (ref 0))",
        "(restore-value ((closure 0 '(fn () 0) () ()) (closure 0 '(fn () 0) () ())) (ref 0))",
        "(restore-value ((list missing)) (ref 0))",
    ] {
        assert!(load_source(&Scope::initial(), source).is_err(), "{source}");
        assert!(block_on(run(Scope::initial(), source)).is_err(), "{source}");
    }
}

// r[verify writer.source]
#[test]
fn deeply_nested_shared_data_has_linear_size_readable_source() {
    let mut value = Value::String("leaf".into());
    for _ in 0..300 {
        value = Value::list([value.clone(), value]);
    }
    let source = write_source(&value).unwrap();
    assert!(source.len() < 30_000);
    let mut copy = load_source(&Scope::initial(), &source).unwrap();
    for _ in 0..300 {
        let Value::List(children) = copy else {
            panic!()
        };
        if let (Value::List(a), Value::List(b)) = (&children[0], &children[1]) {
            assert!(a.ptr_eq(b));
        }
        copy = children[0].clone();
    }
    assert_eq!(copy, Value::String("leaf".into()));
}

// r[verify writer.identity]
#[test]
fn observable_function_creation_order_survives_reverse_encounter_order() {
    block_on(async {
        let (_, functions) = run(
            Scope::initial(),
            "((fn (a b) (list b a)) (fn () 1) (fn () 2))",
        )
        .await
        .unwrap();
        let source = write_source(&functions).unwrap();
        let Value::List(fs) = load_source(&Scope::initial(), &source).unwrap() else {
            panic!()
        };
        assert!(fs[1] < fs[0]);
    });
}

// r[verify writer.identity]
#[test]
fn generated_symbol_map_key_order_survives_reverse_encounter_order() {
    block_on(async {
        let mut session = Session::default();
        let original = session
            .submit("((fn (a b c) (list c b a)) (gensym) (gensym) (gensym))")
            .await
            .unwrap();
        let Value::List(copy) =
            load_source(session.root(), &write_source(&original).unwrap()).unwrap()
        else {
            panic!()
        };
        let Value::List(original) = original else {
            panic!()
        };
        for i in 0..3 {
            for j in 0..3 {
                assert_eq!(original[i].cmp(&original[j]), copy[i].cmp(&copy[j]));
            }
        }
    });
}

// r[verify volatile.snapshot]
#[test]
fn faulted_aliases_round_trip_without_executing_code() {
    let fault = Value::Volatile(clave_core::eval::Invocation::failed("boom".into()));
    let scope = Scope::initial()
        .with_binding("x", fault.clone())
        .unwrap()
        .with_binding("y", fault)
        .unwrap();
    let restored = Scope::load_state(&Scope::initial(), &scope.write_state().unwrap()).unwrap();
    let (Some(Value::Volatile(x)), Some(Value::Volatile(y))) =
        (restored.global("x"), restored.global("y"))
    else {
        panic!("expected a restored fault")
    };
    assert!(std::rc::Rc::ptr_eq(&x, &y));
    assert_eq!(x.terminal().unwrap().unwrap_err(), "boom");
}

// r[verify volatile.snapshot]
#[test]
fn restart_interrupts_pending_work_and_a_settled_snapshot_restores_the_value() {
    use clave_core::{Sample, SettlingSource, eval};
    use futures::{
        FutureExt,
        channel::oneshot,
        future::{LocalBoxFuture, Shared},
    };
    struct Gate(Shared<LocalBoxFuture<'static, Result<Value, String>>>);
    impl SettlingSource for Gate {
        fn sample(&self) -> Result<Sample, String> {
            Ok(Sample {
                value: Value::num(2.),
                volatile: true,
            })
        }
        fn settled(&self) -> LocalBoxFuture<'static, Result<Value, String>> {
            self.0.clone().boxed_local()
        }
    }
    block_on(async {
        let (finish, receiver) = oneshot::channel();
        let gate = Gate(
            async move { receiver.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        );
        let initial = Scope::initial()
            .with_binding("gate", Value::Settling("gate".into(), Rc::new(gate)))
            .unwrap();
        let (scope, _) = eval::submit(initial.clone(), clave_core::read("(let x gate)").unwrap())
            .await
            .unwrap();
        let pending = Scope::load_state(&initial, &scope.write_state().unwrap()).unwrap();
        assert_eq!(
            eval::run(pending, "x").await.err().as_deref(),
            Some("volatile invocation interrupted by restart")
        );
        finish.send(Value::num(3.)).unwrap();
        assert_eq!(
            eval::run(scope.clone(), "x").await.unwrap().1,
            Value::num(3.)
        );
        let settled = Scope::load_state(&initial, &scope.write_state().unwrap()).unwrap();
        assert_eq!(settled.global("x"), Some(Value::num(3.)));
    });
}

#[test]
fn loading_legacy_predicates_preserves_custom_names_and_later_gc() {
    let host = clave_core::Scope::initial();
    let legacy = "{bindings {type-of type-of clave/is-number 42 clave-gc-keep {}}}";
    let root = clave_core::Scope::load_state(&host, legacy).unwrap();
    assert_eq!(
        root.global("clave/is-number"),
        Some(clave_core::Value::num(42.0))
    );
    assert!(root.global("clave/is-external").is_some());
    let (swept, _) = futures::executor::block_on(clave_core::eval::run(root, "(gc)")).unwrap();
    let restored = clave_core::Scope::load_state(&host, &swept.write_state().unwrap()).unwrap();
    assert!(restored.global("clave/is-external").is_none());
}
