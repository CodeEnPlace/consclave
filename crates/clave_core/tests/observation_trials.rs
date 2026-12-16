use clave_core::{
    Fault, Sample, Scope, SettlingSource, Value,
    eval::{recorded, run},
    read,
};
use futures::{
    FutureExt,
    channel::oneshot,
    executor::block_on,
    future::{LocalBoxFuture, Shared},
};
use std::{cell::Cell, rc::Rc};

struct Flag {
    current: Cell<bool>,
    completion: Shared<LocalBoxFuture<'static, Result<Value, Fault>>>,
}

impl SettlingSource for Flag {
    fn sample(&self) -> Result<Sample, Fault> {
        Ok(Sample {
            value: Value::sym(if self.current.get() { "true" } else { "false" }),
            volatile: self.completion.peek().is_none(),
        })
    }

    fn settled(&self) -> LocalBoxFuture<'static, Result<Value, Fault>> {
        self.completion.clone().boxed_local()
    }
}

fn flag() -> (Rc<Flag>, oneshot::Sender<Result<Value, Fault>>) {
    let (tx, rx) = oneshot::channel::<Result<Value, Fault>>();
    (
        Rc::new(Flag {
            current: Cell::new(false),
            completion: async move { rx.await.unwrap() }.boxed_local().shared(),
        }),
        tx,
    )
}

// r[verify peek.dependencies] r[verify observation.cache]
#[test]
fn forward_initializer_follows_provisional_branch_and_retains_sampled_locals() {
    block_on(async {
        let (flag, finish) = flag();
        let reads = Rc::new(Cell::new(0));
        let count = reads.clone();
        let scope = Scope::initial()
            .with_binding("flag", Value::Settling("flag".into(), flag.clone()))
            .unwrap()
            .with_binding(
                "clock",
                Value::External(
                    "clock".into(),
                    Rc::new(move |_| {
                        count.set(count.get() + 1);
                        let tick = count.get();
                        async move { Ok(Value::num(tick as f64)) }.boxed_local()
                    }),
                ),
            )
            .unwrap();
        let source = Value::source(read("((fn () (let tick clock mark (gensym) chosen later later ((fn () (cond (flag 11) (true 22))))) (list tick mark chosen)))").unwrap());
        let scope = scope.with_binding("entry", source.clone()).unwrap();
        let mut task = recorded(scope.clone(), source);
        assert!(futures::poll!(&mut task).is_pending());
        let mut marker = None;
        for (current, expected) in [(false, 22.), (true, 11.), (false, 22.)] {
            flag.current.set(current);
            let (_, sample) = run(scope.clone(), "(peek entry)").await.unwrap();
            let Value::List(values) = sample else {
                panic!("expected list, got {sample:?}")
            };
            assert_eq!(values[0], Value::num(1.));
            assert_eq!(values[2], Value::num(expected));
            assert_eq!(marker.get_or_insert_with(|| values[1].clone()), &values[1]);
        }
        finish.send(Ok(Value::sym("false"))).unwrap();
        let (_, final_value) = task.await.unwrap();
        assert_eq!(
            final_value,
            Value::list([Value::num(1.), marker.unwrap(), Value::num(22.)])
        );
        assert_eq!(reads.get(), 1);
    });
}

// r[verify peek.dependencies] r[verify observation.preview]
#[test]
fn pending_selector_keeps_nested_effect_residual_and_propagates_late_fault() {
    block_on(async {
        let (flag, finish) = flag();
        let source = Value::source(read("(list (cond (flag (list (gensym))) (true 42)))").unwrap());
        let scope = Scope::initial()
            .with_binding("entry", source.clone())
            .unwrap()
            .with_binding("flag", Value::Settling("flag".into(), flag.clone()))
            .unwrap();
        let mut task = recorded(scope.clone(), source);
        assert!(futures::poll!(&mut task).is_pending());
        assert_eq!(
            run(scope.clone(), "(peek entry)").await.unwrap().1,
            read("(42)").unwrap()
        );
        flag.current.set(true);
        let (_, preview) = run(scope.clone(), "(peek entry)").await.unwrap();
        finish.send(Err("source failed".into())).unwrap();
        assert_eq!(task.await.err().as_deref(), Some("source failed"));
        assert_eq!(
            run(scope, "(peek entry)").await.err().as_deref(),
            Some("source failed")
        );
        assert_eq!(preview, read("(list (list (gensym)))").unwrap());
    });
}

#[test]
fn constructed_syntax_accepts_quoted_forms_at_every_syntax_position() {
    block_on(async {
        let scope = Scope::initial();
        for (source, expected) in [
            ("(quasiquote (1 (unquote-splicing '(2 3))))", "(1 2 3)"),
            ("((fn () (eval (list 'let 'x 1)) x))", "1"),
            (
                "((eval (list 'fn (list 'a (list 'b 'a) '& 'rest) 'b)) 7)",
                "7",
            ),
            ("((eval (list 'macro '(n) 'n)) 22)", "22"),
            ("(eval (list 'cond '(false 1) '(true 2)))", "2"),
            ("(eval (list 'quote 'x))", "x"),
            ("(eval (first (rest (read \"(* 2 3)\"))))", "6"),
        ] {
            let result = run(scope.clone(), source).await.map(|(_, v)| v);
            assert_eq!(result, Ok(read(expected).unwrap()), "{source}");
        }
    });
}

#[test]
fn symbols_in_a_read_registry_map_keep_global_bindings_alive() {
    block_on(async {
        let (scope, _) = run(
            Scope::initial(),
            "(let keep 7 clave-gc-keep (first (rest (read \"{keep keep}\"))))",
        )
        .await
        .unwrap();
        let (scope, _) = run(scope, "(gc)").await.unwrap();
        assert_eq!(run(scope, "keep").await.unwrap().1, Value::num(7.));
    });
}

// r[verify observation.identity]
#[test]
fn computed_lists_share_identity_across_bindings_and_fresh_edits_do_not() {
    block_on(async {
        let (scope, _) = run(Scope::initial(), clave_core::PRELUDE).await.unwrap();
        let (scope, _) = run(
            scope,
            "(let form (list 'gensym) alias form edited (set form 0 'gensym))",
        )
        .await
        .unwrap();
        let (_, result) = run(scope, "(list (= (eval form) (eval alias)) (= (eval form) (eval (list 'gensym))) (= (eval form) (eval edited)))").await.unwrap();
        assert_eq!(result, read("(true false false)").unwrap());
    });
}

#[test]
fn dynamic_symbol_alias_reuses_its_recorded_external_read() {
    block_on(async {
        let count = Rc::new(Cell::new(0));
        let reads = count.clone();
        let scope = Scope::initial()
            .with_binding(
                "clock",
                Value::External(
                    "clock".into(),
                    Rc::new(move |_| {
                        reads.set(reads.get() + 1);
                        let n = reads.get();
                        async move { Ok(Value::num(n as f64)) }.boxed_local()
                    }),
                ),
            )
            .unwrap();
        let (scope, _) = run(scope, "(let code (string->symbol \"clock\") alias code)")
            .await
            .unwrap();
        assert_eq!(
            run(
                scope,
                "(list (eval code) (eval alias) (eval (string->symbol \"clock\")))"
            )
            .await
            .unwrap()
            .1,
            read("(1 1 2)").unwrap()
        );
    });
}
