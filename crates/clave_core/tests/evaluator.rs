use clave_core::{Scope, Value, eval::run, print};
use futures::executor::block_on;
use std::{cell::Cell, rc::Rc};

// r[verify scope.root]
// r[verify scope.let-value]
// r[verify scope.shadow]
// r[verify value.persistence]
// r[verify error.abort]
// r[verify eval.transaction]
#[test]
fn evaluation_keeps_earlier_roots_and_discards_failed_changes() {
    block_on(async {
        let original = Scope::initial();
        let (bound, map) = run(original.clone(), "(let x 1)").await.unwrap();
        let Value::Map(map) = map else {
            panic!("let must return a map")
        };
        assert_eq!(map.get(&Value::sym("x")), Some(&Value::num(1.0)));
        let (rebound, _) = run(bound.clone(), "(let x 2)").await.unwrap();
        assert_eq!(run(rebound, "x").await.unwrap().1, Value::num(2.0));
        assert_eq!(run(bound.clone(), "x").await.unwrap().1, Value::num(1.0));
        assert!(run(original, "x").await.is_err());

        let before = bound.clone();
        assert!(
            run(bound.clone(), "(list (let y 2) missing)")
                .await
                .is_err()
        );
        assert!(run(bound.clone(), "y").await.is_err());
        let (after, local) = run(bound, "((fn () (let x 5)))").await.unwrap();
        assert!(before.same_root(&after));
        assert_eq!(print(&local), "{x 5}");
        assert_eq!(run(after, "x").await.unwrap().1, Value::num(1.0));
        assert!(run(before, "(let a 1 a 2)").await.is_err());
    });
}

// r[verify scope.recursion]
// r[verify scope.forward]
// r[verify function.late]
// r[verify function.capture]
// r[verify form.bindings]
// r[verify eval.forward-context]
#[test]
fn recursive_groups_prioritize_siblings_and_closures_keep_lexical_locals() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), "(let b 1 read-global (fn () b))")
            .await
            .unwrap();
        let (scope, _) = run(scope, "(let a b b 7 pair (fn () (list a b)))")
            .await
            .unwrap();
        assert_eq!(
            print(&run(scope.clone(), "(pair)").await.unwrap().1),
            "(7 7)"
        );
        assert_eq!(
            run(scope.clone(), "(read-global)").await.unwrap().1,
            Value::num(7.0)
        );
        assert_eq!(
            print(
                &run(
                    scope.clone(),
                    "((fn () (let f (fn (x) (g x)) g (fn (x) (list x b)) b 9) (f 3)))"
                )
                .await
                .unwrap()
                .1
            ),
            "(3 9)"
        );
        assert_eq!(
            run(scope.clone(), "(((fn () (let f (fn () g) g 8) f)))")
                .await
                .unwrap()
                .1,
            Value::num(8.0)
        );
        assert_eq!(
            run(scope.clone(), "((fn (z) (let a ((fn (z) b) 99) b z) a) 4)")
                .await
                .unwrap()
                .1,
            Value::num(4.0)
        );
        assert!(run(scope.clone(), "(let a b b a)").await.is_err());
        assert!(
            run(scope, "((fn () (let a (f) f (fn () a))))")
                .await
                .is_err()
        );
    });
}

// r[verify eval.namespace]
// r[verify function.operands]
// r[verify function.arguments]
// r[verify function.parameters]
// r[verify function.defaults]
// r[verify function.partial]
// r[verify function.excess]
// r[verify function.body]
// r[verify eval.parameter-validation]
#[test]
fn operands_thread_caller_bindings_and_defaults_run_in_order() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), "(let f (fn (x y (z y) & rest) (let v z) (list y v rest)) x 1 unary (fn (x) (fn (y) y)))").await.unwrap();
        let (scope, value) = run(scope, "(f (let x 7) x)").await.unwrap();
        assert_eq!(print(&value), "(7 7 ())");
        assert_eq!(run(scope.clone(), "x").await.unwrap().1, Value::num(7.0));
        assert!(run(scope.clone(), "v").await.is_err());
        assert_eq!(
            print(&run(scope.clone(), "((f 1) 2 3 4 5)").await.unwrap().1),
            "(2 3 (4 5))"
        );
        assert_eq!(
            print(&run(scope.clone(), "(f 1 2)").await.unwrap().1),
            "(2 2 ())"
        );
        assert_eq!(
            run(scope.clone(), "((unary 1) 2)").await.unwrap().1,
            Value::num(2.0)
        );
        assert!(run(scope.clone(), "(unary 1 2)").await.is_err());
        assert!(run(scope.clone(), "(fn ((x 1) y) x)").await.is_err());
        assert!(run(scope.clone(), "(macro (x x) x)").await.is_err());
        assert!(run(scope, "(fn (& rest x) x)").await.is_err());
    });
}

// r[verify host.binding]
// r[verify host.dereference]
// r[verify eval.external-fault]
#[test]
fn external_resolves_every_read_in_its_current_scope() {
    block_on(async {
        let reads = Rc::new(Cell::new(0));
        let source = Rc::clone(&reads);
        let scope = Scope::initial()
            .with_binding(
                "x",
                Value::External(
                    "x".into(),
                    Rc::new(move |_| {
                        source.set(source.get() + 1);
                        let count = source.get();
                        Box::pin(async move { Ok(Value::num(f64::from(count))) })
                    }),
                ),
            )
            .unwrap();
        assert_eq!(
            run(scope.clone(), "(quote x)").await.unwrap().1,
            Value::sym("x")
        );
        assert_eq!(reads.get(), 0);
        assert_eq!(
            print(&run(scope.clone(), "(list x x)").await.unwrap().1),
            "(1 2)"
        );
        let scope = scope
            .with_binding(
                "peek",
                Value::External(
                    "peek".into(),
                    Rc::new(|scope| Box::pin(async move { Ok(run(scope, "y").await?.1) })),
                ),
            )
            .unwrap();
        assert_eq!(
            run(scope.clone(), "((fn () (let y 9) peek))")
                .await
                .unwrap()
                .1,
            Value::num(9.0)
        );
        let scope = scope
            .with_binding(
                "failed",
                Value::External(
                    "failed".into(),
                    Rc::new(|_| Box::pin(async { Err("host offline".into()) })),
                ),
            )
            .unwrap();
        assert_eq!(
            run(scope.clone(), "(list (let y 2) failed)")
                .await
                .err()
                .as_deref(),
            Some("host offline")
        );
        assert!(run(scope, "y").await.is_err());
    });
}

// r[verify form.quote]
// r[verify form.quasiquote]
// r[verify form.cond]
// r[verify form.macro]
// r[verify value.boolean]
// r[verify eval.conditions]
// r[verify eval.quasiquote]
// r[verify eval.macro-scope]
// r[verify eval.macroexpand]
#[test]
fn macros_expand_raw_forms_into_caller_scope() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), "(let m (macro (x & rest) (quasiquote (list (unquote x) (unquote-splicing rest) local))))").await.unwrap();
        assert_eq!(
            print(
                &run(scope.clone(), "((fn (local) (m 1 2 3)) 4)")
                    .await
                    .unwrap()
                    .1
            ),
            "(1 2 3 4)"
        );
        assert_eq!(
            print(
                &run(scope.clone(), "(macroexpand (quote (m unresolved)))")
                    .await
                    .unwrap()
                    .1
            ),
            "(list unresolved local)"
        );
        assert_eq!(
            print(
                &run(
                    scope.clone(),
                    "(quasiquote (quasiquote ((unquote missing))))"
                )
                .await
                .unwrap()
                .1
            ),
            "(quasiquote ((unquote missing)))"
        );
        assert_eq!(
            run(
                scope.clone(),
                "(cond (false unresolved) (true (quote chosen)) (unresolved unresolved))"
            )
            .await
            .unwrap()
            .1,
            Value::sym("chosen")
        );
        assert_eq!(
            run(scope.clone(), "(cond (false unresolved))")
                .await
                .unwrap()
                .1,
            Value::list([])
        );
        assert!(
            run(scope.clone(), "(quasiquote (unquote-splicing (list 1)))")
                .await
                .is_err()
        );
        assert!(
            run(scope.clone(), "(quasiquote ((unquote-splicing 1)))")
                .await
                .is_err()
        );
        let (scope, _) = run(
            scope,
            "(let quote (macro (form) 9) repeat (macro () '(repeat)) partial (macro (x y (z y)) (list 'quote (list x y z))))",
        )
        .await
        .unwrap();
        assert_eq!(
            print(
                &run(scope.clone(), "(macroexpand (quote (quote unbound)))")
                    .await
                    .unwrap()
                    .1
            ),
            "(quote unbound)"
        );
        assert_eq!(
            print(
                &run(scope.clone(), "((partial missing) another)")
                    .await
                    .unwrap()
                    .1
            ),
            "(missing another another)"
        );
        assert!(run(scope.clone(), "(repeat)").await.is_err());
        assert!(run(scope, "(macroexpand '(repeat))").await.is_err());
    });
}

// r[verify builtin.meta]
// r[verify eval.apply]
// r[verify eval.eval]
// r[verify eval.gensym]
#[test]
fn meta_operations_keep_values_separate_from_forms() {
    block_on(async {
        let scope = Scope::initial();
        assert_eq!(
            print(
                &run(
                    scope.clone(),
                    "(apply list (quote (unbound (also unbound))))"
                )
                .await
                .unwrap()
                .1
            ),
            "(unbound (also unbound))"
        );
        assert_eq!(
            run(
                scope.clone(),
                "(apply (macro (x) x) (quote ((quote result))))"
            )
            .await
            .unwrap()
            .1,
            Value::sym("result")
        );
        assert_eq!(
            run(scope.clone(), "((fn (x) (eval (quote x))) 7)")
                .await
                .unwrap()
                .1,
            Value::num(7.0)
        );
        let (scope, first) = run(scope, "(gensym \"tmp\")").await.unwrap();
        let (_, second) = run(scope, "(gensym \"tmp\")").await.unwrap();
        assert!(
            matches!(&first, Value::Symbol(name) if name.starts_with('\0') && name.ends_with(":tmp"))
        );
        assert_ne!(first, second);
    });
}

// r[verify function.tail]
// r[verify eval.tail-positions]
#[test]
fn tail_calls_cross_mutual_recursion_apply_eval_and_macro_expansions() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), "(let invoke apply expand (macro (form) form) a (fn (n) (cond ((<= n 0) (quote done)) (true (expand (invoke b (list (- n 1))))))) b (fn (n) (eval (list (quote a) (- n 1)))))").await.unwrap();
        assert_eq!(run(scope, "(a 20000)").await.unwrap().1, Value::sym("done"));
    });
}

// r[verify gc.root]
// r[verify gc.trace]
// r[verify gc.map]
// r[verify eval.gc-registry]
#[test]
fn collection_follows_registry_keys_values_code_data_and_current_bindings() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), "(let clave-gc-keep {foo bar} foo (fn () old-dep) bar {data (another)} old-dep 1 new-dep 2 data 3 another 4 garbage 5 protected 6)").await.unwrap();
        let (scope, _) = run(scope, "(let foo ((fn (local) (fn () (eval local))) (quote new-dep)) clave-gc-keep {foo bar eval eval})").await.unwrap();
        let before = scope.clone();
        let (scope, _) = run(scope, "(gc)").await.unwrap();
        assert_eq!(
            run(scope.clone(), "(foo)").await.unwrap().1,
            Value::num(2.0)
        );
        assert_eq!(run(scope.clone(), "data").await.unwrap().1, Value::num(3.0));
        assert_eq!(
            run(scope.clone(), "another").await.unwrap().1,
            Value::num(4.0)
        );
        assert!(run(scope.clone(), "old-dep").await.is_err());
        assert!(run(scope.clone(), "garbage").await.is_err());
        assert!(run(scope.clone(), "protected").await.is_err());
        assert!(run(scope, "(let protected 7)").await.is_ok());
        assert_eq!(run(before, "garbage").await.unwrap().1, Value::num(5.0));
        let (invalid, _) = run(Scope::initial(), "(let clave-gc-keep 1)")
            .await
            .unwrap();
        assert!(run(invalid, "(gc)").await.is_err());
    });
}

// r[verify eval.recursive-storage]
#[test]
fn dead_recursive_local_groups_release_captured_host_values() {
    block_on(async {
        let witness = Rc::new(());
        let weak = Rc::downgrade(&witness);
        let source = Value::External(
            "witness".into(),
            Rc::new(move |_| {
                let witness = witness.clone();
                Box::pin(async move {
                    drop(witness);
                    Ok(Value::num(0.0))
                })
            }),
        );
        let scope = Scope::initial()
            .with_binding("seed", Value::list([source]))
            .unwrap();
        let (scope, function) = run(scope, "((fn (held) (let recur ((fn () (let contained (fn () (list held recur))) (list contained)))) (first recur)) seed)").await.unwrap();
        let scope = scope.with_binding("check", function).unwrap();
        let (_, result) = run(scope, "(check)").await.unwrap();
        let Value::List(result) = result else {
            panic!("expected captured list")
        };
        assert!(matches!(result.front(), Some(Value::List(_))));
        drop(result);
        assert!(weak.upgrade().is_none());
    });
}

// r[verify value.variants]
// r[verify value.callable-order]
// r[verify reader.host-repr]
#[test]
fn user_functions_keep_creation_identity_across_clones() {
    block_on(async {
        let (scope, first) = run(Scope::initial(), "(fn (x) x)").await.unwrap();
        let (_, second) = run(scope, "(macro (x) x)").await.unwrap();
        assert_eq!(first, first.clone());
        assert!(first < second);
        assert_eq!(print(&first), "(function)");
        let (Value::Function(first), Value::Function(second)) = (first, second) else {
            panic!("expected callables")
        };
        assert!(!first.is_macro());
        assert!(second.is_macro());
    });
}

// r[verify eval.recursive-storage]
#[test]
fn local_recursive_storage_preserves_shared_collection_nodes() {
    use std::fmt::Write;
    let mut script = "((fn () (let x0 (fn () x40)".to_owned();
    for next in 1..=40 {
        let prev = next - 1;
        write!(&mut script, " x{next} (list x{prev} x{prev})").unwrap();
    }
    script.push_str(") x40))");
    let (_, result) = block_on(run(Scope::initial(), &script)).unwrap();
    let Value::List(result) = result else {
        panic!("expected shared collection")
    };
    let [Value::List(left), Value::List(right)] = &result.into_iter().collect::<Vec<_>>()[..]
    else {
        panic!("expected two lists")
    };
    assert!(left.ptr_eq(right));
}

// r[verify host.native]
// r[verify eval.apply]
#[test]
fn host_natives_receive_operand_forms() {
    fn inspect(
        scope: Scope,
        forms: Vec<Value>,
    ) -> futures::future::LocalBoxFuture<'static, clave_core::Outcome> {
        Box::pin(async move { Ok((scope, Value::list(forms))) })
    }
    block_on(async {
        let scope = Scope::initial()
            .with_binding("inspect", Value::Native("inspect".into(), inspect))
            .unwrap();
        assert_eq!(
            print(
                &run(scope.clone(), "(inspect unresolved (unavailable))")
                    .await
                    .unwrap()
                    .1
            ),
            "(unresolved (unavailable))"
        );
        assert_eq!(
            print(
                &run(scope, "(apply inspect '(unresolved (unavailable)))")
                    .await
                    .unwrap()
                    .1
            ),
            "((quote unresolved) (quote (unavailable)))"
        );
    });
}

// r[verify observation.identity]
#[test]
fn callee_bindings_have_distinct_versions_and_preserve_the_parent() {
    block_on(async {
        let seen = Rc::new(std::cell::RefCell::new(Vec::new()));
        let captures = seen.clone();
        let scope = Scope::initial()
            .with_binding(
                "capture",
                Value::External(
                    "capture".into(),
                    Rc::new(move |scope| {
                        captures.borrow_mut().push(scope);
                        Box::pin(async { Ok(Value::num(0.)) })
                    }),
                ),
            )
            .unwrap();
        let (scope, _) = run(
            scope,
            "(let inspect (fn (n) capture capture (let n 2) capture))",
        )
        .await
        .unwrap();
        let (after, _) = run(scope.clone(), "(list (inspect 1) (inspect 1))")
            .await
            .unwrap();
        let frames = seen.take();
        assert!(scope.same_bindings(&after));
        assert_eq!(frames.len(), 6);
        assert!(frames[0].same_bindings(&frames[1]));
        assert!(!frames[0].same_bindings(&frames[2]));
        assert!(!frames[0].same_bindings(&frames[3]));
        assert_eq!(run(frames[0].clone(), "n").await.unwrap().1, Value::num(1.));
        assert_eq!(run(frames[2].clone(), "n").await.unwrap().1, Value::num(2.));
    });
}

// r[verify query.read-only]
#[test]
fn queries_reject_reached_writes_and_allow_pure_lexical_calculations() {
    futures::executor::block_on(async {
        use clave_core::{Scope, Value, eval, read};
        let (scope, _) = eval::run(Scope::initial(), clave_core::PRELUDE)
            .await
            .unwrap();
        let (scope, _) = eval::run(scope, "(let execute eval)").await.unwrap();
        for form in [
            "(let n 1)",
            "(execute '(let n 1))",
            "(apply execute '((let n 1)))",
            "(gc)",
            "(peek (let n 1))",
        ] {
            assert!(
                eval::query(scope.clone(), read(form).unwrap())
                    .await
                    .is_err(),
                "{form}"
            );
        }
        for form in [
            "(do (let x 2) (+ x 5))",
            "(cond (true 7) ((let x 1) x))",
            "(get-or {x 7} 'x 0)",
        ] {
            assert_eq!(
                eval::query(scope.clone(), read(form).unwrap())
                    .await
                    .unwrap(),
                Value::num(7.),
                "{form}"
            );
        }
        assert!(scope.global("n").is_none());
    });
}

// r[verify query.read-only]
#[test]
fn query_permissions_follow_the_callback_through_aliases() {
    use clave_core::{Scope, Value, eval, read};
    use std::rc::Rc;
    futures::executor::block_on(async {
        let blocked = Value::Native("effect".into(), |_, _| panic!("opaque callback ran"));
        let denied = Value::External("denied".into(), Rc::new(|_| panic!("opaque resolver ran")));
        let readable = Value::External(
            "reader".into(),
            Rc::new(|_| Box::pin(async { Ok(Value::num(7.)) })),
        );
        let scope = Scope::initial()
            .with_query_external("reader", readable.clone())
            .unwrap()
            .with_binding("copy", readable)
            .unwrap()
            .with_binding("denied", denied)
            .unwrap()
            .with_binding("effect", blocked)
            .unwrap();
        let (scope, _) = eval::run(scope, "(let alias effect write (macro () '(let x 1)))")
            .await
            .unwrap();
        for form in [
            "(write)",
            "(alias)",
            "(apply alias ())",
            "(peek (alias))",
            "denied",
        ] {
            assert!(
                eval::query(scope.clone(), read(form).unwrap())
                    .await
                    .is_err(),
                "{form}"
            );
        }
        assert_eq!(
            eval::query(scope, read("copy").unwrap()).await.unwrap(),
            Value::num(7.)
        );
    });
}

// r[verify query.read-only]
#[test]
fn query_checks_resumed_read_only_initializers_and_recorded_previews() {
    use clave_core::{Scope, Value, eval, read};
    use futures::FutureExt;
    futures::executor::block_on(async {
        let gate = eval::Publisher::new(Value::sym("true"));
        let scope = Scope::initial()
            .with_binding("gate", gate.value())
            .unwrap()
            .with_binding(
                "effect",
                Value::Native("effect".into(), |_, _| panic!("unexpected effect")),
            )
            .unwrap();
        let (scope, _) = eval::submit(scope, read("(let job (cond (gate (effect))))").unwrap())
            .await
            .unwrap();
        assert!(
            eval::query(scope.clone(), read("(peek job)").unwrap())
                .await
                .is_err()
        );
        let read = eval::query(
            scope,
            read("((fn () (let ignored (cond (gate (effect)))) 1))").unwrap(),
        );
        futures::pin_mut!(read);
        assert!(read.as_mut().now_or_never().is_none());
        gate.finish(Value::sym("true"));
        assert!(read.await.is_err());
    });
}
