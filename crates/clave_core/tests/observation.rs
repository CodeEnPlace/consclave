use clave_core::{Fault, Sample, Scope, SettlingSource, Value, eval, read};
use futures::{
    FutureExt,
    channel::oneshot,
    executor::block_on,
    future::{LocalBoxFuture, Shared},
};
use std::{cell::Cell, rc::Rc};

struct Output {
    current: Cell<i32>,
    done: Shared<LocalBoxFuture<'static, Result<Value, Fault>>>,
}
impl SettlingSource for Output {
    fn sample(&self) -> Result<Sample, Fault> {
        Ok(Sample {
            value: Value::num(self.current.get() as f64),
            volatile: true,
        })
    }
    fn settled(&self) -> LocalBoxFuture<'static, Result<Value, Fault>> {
        self.done.clone().boxed_local()
    }
}

// r[verify peek.source] r[verify peek.observation] r[verify peek.dependencies]
// r[verify observation.cache] r[verify observation.preview] r[verify observation.identity]
#[test]
fn peek_preserves_clocks_tracks_branches_and_never_starts_following_effects() {
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let output = Rc::new(Output {
            current: Cell::new(1),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let reads = Rc::new(Cell::new(0));
        let counter = reads.clone();
        let clock = Value::External(
            "clock".into(),
            Rc::new(move |_| {
                let now = counter.get() + 1;
                counter.set(now);
                async move { Ok(Value::num(now as f64)) }.boxed_local()
            }),
        );
        let source=Value::source(read("(list (f) (f) (cond ((<= progress 1) (list 9 progress)) (true (list 8 progress))) clock)").unwrap());
        let scope = Scope::initial()
            .with_binding(
                "progress",
                Value::Settling("progress".into(), output.clone()),
            )
            .unwrap()
            .with_binding("clock", clock)
            .unwrap()
            .with_binding("entry", source.clone())
            .unwrap();
        let (scope, _) = eval::run(scope, "(let f (fn () clock))").await.unwrap();
        let mut call = eval::recorded(scope.clone(), source);
        assert!(futures::poll!(&mut call).is_pending());
        for (sample, expected) in [(1, "(list 1 2 (9 1) clock)"), (3, "(list 1 2 (8 3) clock)")] {
            output.current.set(sample);
            let (_, preview) = eval::run(scope.clone(), "(peek entry)").await.unwrap();
            assert_eq!(preview, read(expected).unwrap());
            assert_eq!(reads.get(), 2);
        }
        finish.send(Value::num(7.)).unwrap();
        let (_, final_value) = call.await.unwrap();
        assert_eq!(final_value, read("(1 2 (8 7) 3)").unwrap());
        assert_eq!(
            eval::run(scope, "(peek entry)").await.unwrap().1,
            final_value
        );
    })
}

// r[verify eval.fresh]
#[test]
fn fresh_evaluation_samples_an_external_on_each_call() {
    block_on(async {
        let calls = Rc::new(Cell::new(0));
        let count = calls.clone();
        let scope = Scope::initial()
            .with_binding(
                "clock",
                Value::External(
                    "clock".into(),
                    Rc::new(move |_| {
                        let n = count.get() + 1;
                        count.set(n);
                        async move { Ok(Value::num(n as f64)) }.boxed_local()
                    }),
                ),
            )
            .unwrap();
        let source = Value::source(Value::sym("clock"));
        for expected in [1., 2.] {
            assert_eq!(
                eval::evaluate(scope.clone(), source.clone())
                    .await
                    .unwrap()
                    .1,
                Value::num(expected)
            );
        }
        let changed = scope.with_binding("x", Value::num(1.)).unwrap();
        assert_eq!(
            eval::evaluate(changed, source).await.unwrap().1,
            Value::num(3.)
        );
    });
}

#[test]
fn opaque_callback_exposes_only_arguments_it_demanded() {
    fn send(scope: Scope, forms: Vec<Value>) -> LocalBoxFuture<'static, clave_core::Outcome> {
        async move { eval::evaluate(scope, forms[0].clone()).await }.boxed_local()
    }
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let output = Rc::new(Output {
            current: Cell::new(9),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let source = Value::source(read("(send progress (gensym))").unwrap());
        let scope = Scope::initial()
            .with_binding("progress", Value::Settling("progress".into(), output))
            .unwrap()
            .with_binding("entry", source.clone())
            .unwrap()
            .with_binding("send", Value::Native("send".into(), send))
            .unwrap();
        let mut call = eval::recorded(scope.clone(), source);
        assert!(futures::poll!(&mut call).is_pending());
        assert_eq!(
            eval::run(scope, "(peek entry)").await.unwrap().1,
            read("(send 9 (gensym))").unwrap()
        );
        finish.send(Value::num(12.)).unwrap();
        assert_eq!(call.await.unwrap().1, Value::num(12.));
    })
}

// r[verify eval.fresh] r[verify observation.cache]
#[test]
fn peeks_preserve_a_recorded_result_while_each_explicit_eval_runs_fresh() {
    block_on(async {
        let source = Value::source(read("(list saved alias (eval code) (eval code))").unwrap());
        let scope = Scope::initial()
            .with_binding("entry", source.clone())
            .unwrap();
        let (scope, _) = eval::run(scope, "(let code '(gensym) saved (eval code) alias saved)")
            .await
            .unwrap();
        let (_, result) = eval::recorded(scope.clone(), source).await.unwrap();
        let Value::List(values) = &result else {
            panic!("expected a list")
        };
        assert_eq!(values[0], values[1]);
        assert_ne!(values[0], values[2]);
        assert_ne!(values[2], values[3]);
        let (_, ordinary) = eval::run(scope.clone(), "(eval entry)").await.unwrap();
        assert_ne!(result, ordinary);
        assert_eq!(eval::run(scope, "(peek entry)").await.unwrap().1, result);
    });
}

#[test]
fn preview_uses_the_actual_suspended_function_frame() {
    thread_local! {static FRAME:std::cell::RefCell<Option<Scope>>=const{std::cell::RefCell::new(None)};}
    fn observe(scope: Scope, args: Vec<Value>) -> LocalBoxFuture<'static, clave_core::Outcome> {
        FRAME.with_borrow_mut(|frame| match frame.as_ref() {
            Some(saved) => assert!(saved.same_bindings(&scope)),
            None => *frame = Some(scope.clone()),
        });
        async move { eval::evaluate(scope, args[0].clone()).await }.boxed_local()
    }
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let output = Rc::new(Output {
            current: Cell::new(4),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let source = Value::source(read("(f 1)").unwrap());
        let scope = Scope::initial()
            .with_binding("progress", Value::Settling("progress".into(), output))
            .unwrap()
            .with_binding("entry", source.clone())
            .unwrap()
            .with_binding("observe", Value::PreviewNative("observe".into(), observe))
            .unwrap();
        let (scope, _) = eval::run(scope, "(let f (fn (x) (observe progress)))")
            .await
            .unwrap();
        let mut call = eval::recorded(scope.clone(), source);
        assert!(futures::poll!(&mut call).is_pending());
        assert_eq!(
            eval::run(scope, "(peek entry)").await.unwrap().1,
            Value::num(4.)
        );
        finish.send(Value::num(5.)).unwrap();
        assert_eq!(call.await.unwrap().1, Value::num(5.));
    })
}

#[test]
fn identified_code_in_tail_position_keeps_the_trampoline() {
    block_on(async {
        let (scope, _) = eval::run(
            Scope::initial(),
            "(let code '(loop (- n 1)) loop (fn (n) (cond ((<= n 0) n) (true (eval code)))))",
        )
        .await
        .unwrap();
        assert_eq!(
            eval::run(scope, "(loop 10000)").await.unwrap().1,
            Value::num(0.)
        );
    })
}

#[test]
fn selectors_never_write_or_run_an_opaque_callback() {
    fn denied(_: Scope, _: Vec<Value>) -> LocalBoxFuture<'static, clave_core::Outcome> {
        panic!("preview dispatched an effect")
    }
    block_on(async {
        let scope = Scope::initial()
            .with_binding("deny", Value::Native("deny".into(), denied))
            .unwrap();
        let (scope, value) = eval::run(scope, "(peek (let leaked 7))").await.unwrap();
        assert!(
            matches!(value, Value::Map(map) if map.get(&Value::sym("leaked")) == Some(&Value::num(7.)))
        );
        assert!(scope.global("leaked").is_none());
        let (_, value) = eval::run(scope, "(peek (deny))").await.unwrap();
        assert_eq!(value, read("(deny)").unwrap());
    })
}

#[test]
fn opaque_callback_residual_uses_demanded_operand_identity() {
    fn custom(scope: Scope, args: Vec<Value>) -> LocalBoxFuture<'static, clave_core::Outcome> {
        async move {
            let (scope, _) = eval::evaluate(scope, args[1].clone()).await?;
            eval::evaluate(scope, args[2].clone()).await
        }
        .boxed_local()
    }
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let output = Rc::new(Output {
            current: Cell::new(9),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let source = Value::source(read("(custom clock clock progress)").unwrap());
        let clock = Value::External(
            "clock".into(),
            Rc::new(|_| async { Ok(Value::num(100.)) }.boxed_local()),
        );
        let scope = Scope::initial()
            .with_binding("clock", clock)
            .unwrap()
            .with_binding("progress", Value::Settling("progress".into(), output))
            .unwrap()
            .with_binding("entry", source.clone())
            .unwrap()
            .with_binding("custom", Value::Native("custom".into(), custom))
            .unwrap();
        let mut call = eval::recorded(scope.clone(), source);
        assert!(futures::poll!(&mut call).is_pending());
        assert_eq!(
            eval::run(scope, "(peek entry)").await.unwrap().1,
            read("(custom clock 100 9)").unwrap()
        );
        finish.send(Value::num(12.)).unwrap();
        assert_eq!(call.await.unwrap().1, Value::num(12.));
    })
}

#[test]
fn creating_and_reading_a_settling_handle_are_separate_occurrences() {
    thread_local! {static STARTS:Cell<usize>=const{Cell::new(0)};}
    fn start(scope: Scope, _: Vec<Value>) -> LocalBoxFuture<'static, clave_core::Outcome> {
        STARTS.set(STARTS.get() + 1);
        let handle = scope.global("output").unwrap();
        async move { Ok((scope, handle)) }.boxed_local()
    }
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let output = Rc::new(Output {
            current: Cell::new(4),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let source = Value::source(read("((fn () (let job (start)) job))").unwrap());
        let scope = Scope::initial()
            .with_binding("output", Value::Settling("output".into(), output))
            .unwrap()
            .with_binding("entry", source.clone())
            .unwrap()
            .with_binding("start", Value::Native("start".into(), start))
            .unwrap();
        let mut call = eval::recorded(scope.clone(), source);
        assert!(futures::poll!(&mut call).is_pending());
        assert_eq!(
            eval::run(scope, "(peek entry)").await.unwrap().1,
            Value::num(4.)
        );
        finish.send(Value::num(5.)).unwrap();
        assert_eq!(call.await.unwrap().1, Value::num(5.));
        assert_eq!(STARTS.get(), 1);
    })
}

#[test]
fn recorded_non_tail_recursion_aborts_with_a_fault() {
    block_on(async {
        let (scope, _) = eval::run(
            Scope::initial(),
            "(let loop (fn () (let next (loop)) next))",
        )
        .await
        .unwrap();
        let result = eval::recorded(scope, Value::source(read("(loop)").unwrap())).await;
        assert_eq!(
            result.err().as_deref(),
            Some("evaluation nesting limit exceeded")
        );
    })
}

// r[verify eval.fresh]
#[test]
fn evaluating_an_aliased_parsed_list_runs_fresh() {
    block_on(async {
        let scope = Scope::initial();
        let form = read("(gensym)").unwrap();
        let (_, first) = eval::evaluate(scope.clone(), form.clone()).await.unwrap();
        let (_, second) = eval::evaluate(scope.clone(), form).await.unwrap();
        assert_ne!(first, second);
        let (_, fresh) = eval::evaluate(scope, read("(gensym)").unwrap())
            .await
            .unwrap();
        assert_ne!(first, fresh);
    });
}

// r[verify eval.fresh] r[verify observation.history]
#[test]
fn recorded_retry_reuses_the_original_transition_while_ordinary_eval_runs_again() {
    block_on(async {
        let entry = Value::source(read("(cond ((let saved (gensym)) saved))").unwrap());
        let original = Scope::initial()
            .with_binding("entry", entry.clone())
            .unwrap();
        let (first_root, first) = eval::recorded(original.clone(), entry.clone())
            .await
            .unwrap();

        let (ordinary_root, ordinary) = eval::run(original.clone(), "(eval entry)").await.unwrap();
        assert_ne!(ordinary, first);
        assert_eq!(ordinary_root.global("saved"), Some(ordinary));

        let (retry_root, retry) = eval::recorded(original.clone(), entry.clone())
            .await
            .unwrap();
        assert_eq!(retry, first);
        assert!(retry_root.same_root(&first_root));
        assert_eq!(retry_root.global("saved"), Some(first.clone()));
        assert!(original.global("saved").is_none());

        let changed = original.with_binding("newer", Value::num(42.)).unwrap();
        let (new_root, fresh) = eval::recorded(changed, entry).await.unwrap();
        assert_ne!(fresh, first);
        assert_eq!(new_root.global("saved"), Some(fresh));
        assert_eq!(new_root.global("newer"), Some(Value::num(42.)));
        assert_eq!(eval::run(new_root, "(peek entry)").await.unwrap().1, first);
    });
}

// r[verify volatile.continuation] r[verify volatile.binding]
#[test]
fn delayed_global_reads_use_the_latest_root_in_previews_and_terminal_results() {
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let gate = Rc::new(Output {
            current: Cell::new(5),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let scope = Scope::initial()
            .with_binding("gate", Value::Settling("gate".into(), gate))
            .unwrap();
        let (scope, _) = eval::run(scope, "(let x 1)").await.unwrap();
        let latest = Rc::new(std::cell::RefCell::new(scope.clone()));
        let weak = Rc::downgrade(&latest);
        let scope =
            scope.with_current_root(Rc::new(move || weak.upgrade().map(|r| r.borrow().clone())));
        let (scope, _) = eval::submit(
            scope,
            read("(let a (list x gate x) b ((fn (saved) (list saved gate saved x)) x))").unwrap(),
        )
        .await
        .unwrap();
        let (scope, _) = eval::submit(scope, read("(let x 2 gate 88)").unwrap())
            .await
            .unwrap();
        latest.replace(scope.clone());
        assert_eq!(
            eval::run(scope.clone(), "(peek a)").await.unwrap().1,
            read("(1 5 2)").unwrap()
        );
        assert_eq!(
            eval::run(scope.clone(), "(peek b)").await.unwrap().1,
            read("(1 5 1 2)").unwrap()
        );
        finish.send(Value::num(7.)).unwrap();
        assert_eq!(
            eval::run(scope.clone(), "a").await.unwrap().1,
            read("(1 7 2)").unwrap()
        );
        assert_eq!(
            eval::run(scope, "b").await.unwrap().1,
            read("(1 7 1 2)").unwrap()
        );
    });
}

// r[verify volatile.demand] r[verify observation.history]
#[test]
fn terminal_entry_points_without_an_executor_keep_resumed_writes_and_independent_replies() {
    block_on(async {
        let (finish, rx) = oneshot::channel::<Value>();
        let output = Rc::new(Output {
            current: Cell::new(5),
            done: async move { rx.await.map_err(|e| e.to_string()) }
                .boxed_local()
                .shared(),
        });
        let scope = Scope::initial()
            .with_binding("gate", Value::Settling("gate".into(), output))
            .unwrap();
        let source = Value::source(read("(cond (gate (let reached 9)))").unwrap());
        let scope = scope.with_binding("entry", source.clone()).unwrap();
        for pending in [
            eval::run(scope.clone(), "((fn () (let ignored gate) 42))").boxed_local(),
            eval::recorded(
                scope.clone(),
                Value::source(read("((fn () (let ignored gate) 42))").unwrap()),
            ),
        ] {
            assert_eq!(
                pending
                    .now_or_never()
                    .expect("independent result waited")
                    .unwrap()
                    .1,
                Value::num(42.)
            );
        }
        let mut result = eval::recorded(scope.clone(), source.clone());
        assert!(futures::poll!(&mut result).is_pending());
        finish.send(Value::num(7.)).unwrap();
        assert_eq!(
            result.await.unwrap().0.global("reached"),
            Some(Value::num(9.))
        );
        assert_eq!(
            eval::recorded(scope, source)
                .await
                .unwrap()
                .0
                .global("reached"),
            Some(Value::num(9.))
        );
    });
}
