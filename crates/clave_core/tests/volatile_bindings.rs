use clave_core::{Fault, Outcome, Sample, Scope, SettlingSource, Value, eval, read};
use futures::{
    FutureExt,
    channel::oneshot,
    executor::block_on,
    future::{LocalBoxFuture, Shared},
};
use std::rc::Rc;

struct Output {
    partial: &'static str,
    done: Shared<LocalBoxFuture<'static, Result<Value, Fault>>>,
}

impl SettlingSource for Output {
    fn sample(&self) -> Result<Sample, Fault> {
        match self.done.peek() {
            Some(result) => result.clone().map(|value| Sample {
                value,
                volatile: false,
            }),
            None => Ok(Sample {
                value: Value::String(self.partial.into()),
                volatile: true,
            }),
        }
    }
    fn settled(&self) -> LocalBoxFuture<'static, Result<Value, Fault>> {
        self.done.clone().boxed_local()
    }
}

fn stream(partial: &'static str) -> (Value, oneshot::Sender<Result<Value, Fault>>) {
    let (tx, rx) = oneshot::channel();
    let done = async { rx.await.unwrap() }.boxed_local().shared();
    (
        Value::Settling(partial.into(), Rc::new(Output { partial, done })),
        tx,
    )
}

thread_local! {
    static STARTS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}
fn start(scope: Scope, args: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    async move {
        let Value::Symbol(key) = args[0].datum() else {
            panic!()
        };
        STARTS.with_borrow_mut(|starts| starts.push(key.clone()));
        let output = scope.global(key).unwrap();
        Ok((scope, output))
    }
    .boxed_local()
}

// r[verify volatile.binding] r[verify volatile.continuation] r[verify volatile.publication]
#[test]
fn top_level_concat_is_visible_while_each_native_runs_once_in_order() {
    block_on(async {
        let (a, finish_a) = stream("he");
        let (b, finish_b) = stream("wo");
        let scope = Scope::initial()
            .with_binding("left", a)
            .unwrap()
            .with_binding("right", b)
            .unwrap()
            .with_binding("start", Value::Native("start".into(), start))
            .unwrap();
        let (scope, _) = eval::run(scope, clave_core::PRELUDE).await.unwrap();
        STARTS.with_borrow_mut(Vec::clear);
        let form = read("(let x (string-append (start left) (start right)))").unwrap();
        let (scope, _) = eval::submit(scope, form)
            .now_or_never()
            .expect("publication waited for settlement")
            .unwrap();
        let mut normal = Box::pin(eval::run(scope.clone(), "x"));
        assert!(futures::poll!(&mut normal).is_pending());
        let partial = eval::run(scope.clone(), "(peek x)")
            .now_or_never()
            .unwrap()
            .unwrap()
            .1;
        let preview = clave_core::print(&partial);
        assert!(preview.contains("\"he\""), "{preview}");
        assert!(preview.contains("(start right)"), "{preview}");
        STARTS.with_borrow(|s| assert_eq!(s.as_slice(), ["left"]));
        finish_a.send(Ok(Value::String("hello, ".into()))).unwrap();
        assert!(futures::poll!(&mut normal).is_pending());
        assert_eq!(
            eval::run(scope.clone(), "(peek x)").await.unwrap().1,
            Value::String("hello, wo".into())
        );
        STARTS.with_borrow(|s| assert_eq!(s.as_slice(), ["left", "right"]));
        finish_b.send(Ok(Value::String("world!".into()))).unwrap();
        assert_eq!(
            normal.await.unwrap().1,
            Value::String("hello, world!".into())
        );
        assert_eq!(
            eval::run(scope, "(peek x)").await.unwrap().1,
            Value::String("hello, world!".into())
        );
        STARTS.with_borrow(|s| assert_eq!(s.as_slice(), ["left", "right"]));
    })
}

// r[verify volatile.alias] r[verify volatile.binding]
#[test]
fn pending_forward_alias_keeps_the_terminal_fault_after_rebinding() {
    block_on(async {
        let (input, finish) = stream("partial");
        let scope = Scope::initial().with_binding("input", input).unwrap();
        let (scope, _) = eval::submit(scope, read("(let y x x input)").unwrap())
            .now_or_never()
            .unwrap()
            .unwrap();
        let (scope, _) = eval::submit(scope, read("(let z y)").unwrap())
            .now_or_never()
            .unwrap()
            .unwrap();
        let (scope, _) = eval::submit(scope, read("(let x 42)").unwrap())
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(
            eval::run(scope.clone(), "(peek x)").await.unwrap().1,
            Value::num(42.)
        );
        assert_eq!(
            eval::run(scope.clone(), "(peek z)").await.unwrap().1,
            Value::String("partial".into())
        );
        finish.send(Err("boom".into())).unwrap();
        assert_eq!(
            eval::run(scope.clone(), "z").await.err().as_deref(),
            Some("boom")
        );
        assert_eq!(
            eval::run(scope.clone(), "(peek y)").await.err().as_deref(),
            Some("boom")
        );
        assert_eq!(eval::run(scope, "x").await.unwrap().1, Value::num(42.));
    })
}

// r[verify volatile.demand]
#[test]
fn an_independent_body_result_is_immediately_available() {
    block_on(async {
        let (input, _finish) = stream("unfinished");
        let (scope, _) = eval::run(
            Scope::initial().with_binding("input", input).unwrap(),
            clave_core::PRELUDE,
        )
        .await
        .unwrap();
        let (_, value) = eval::submit(scope, read("(do (let x input) 42)").unwrap())
            .now_or_never()
            .unwrap()
            .unwrap();
        assert_eq!(
            eval::settle(value).now_or_never().unwrap().unwrap(),
            Value::num(42.)
        );
    })
}

// r[verify volatile.demand]
#[test]
fn discarded_work_continues_after_the_independent_reply() {
    use futures::{executor::LocalPool, task::LocalSpawnExt};
    use std::cell::Cell;
    let mut pool = LocalPool::new();
    let spawner = pool.spawner();
    let (gate, finish) = stream("");
    let reached = Rc::new(Cell::new(0));
    let count = reached.clone();
    let observe = Value::External(
        "last".into(),
        Rc::new(move |_| {
            count.set(count.get() + 1);
            async { Ok(Value::num(9.)) }.boxed_local()
        }),
    );
    let scope = Scope::initial()
        .with_binding("gate", gate)
        .unwrap()
        .with_binding("last", observe)
        .unwrap();
    let scope = scope.with_driver(Rc::new(move |future| spawner.spawn_local(future).unwrap()));
    let (scope, _) = pool
        .run_until(eval::run(scope, clave_core::PRELUDE))
        .unwrap();
    let (_, value) = pool
        .run_until(eval::submit(
            scope,
            read("(do (let x (list gate last)) 42)").unwrap(),
        ))
        .unwrap();
    assert_eq!(
        pool.run_until(eval::settle(value)).unwrap(),
        Value::num(42.)
    );
    pool.run_until_stalled();
    assert_eq!(reached.get(), 0);
    finish.send(Ok(Value::num(1.))).unwrap();
    pool.run_until_stalled();
    assert_eq!(reached.get(), 1);
}

// r[verify eval.conditions] r[verify volatile.publication]
#[test]
fn selected_clause_retains_its_condition_binding() {
    block_on(async {
        let (input, finish) = stream("partial");
        let scope = Scope::initial().with_binding("input", input).unwrap();
        let (scope, result) = eval::submit(scope, read("(cond ((let x input) x))").unwrap())
            .await
            .unwrap();
        finish.send(Ok(Value::num(3.))).unwrap();
        assert_eq!(eval::settle(result).await.unwrap(), Value::num(3.));
        assert_eq!(eval::run(scope, "x").await.unwrap().1, Value::num(3.));
    })
}

// r[verify volatile.publication] r[verify eval.conditions]
#[test]
fn a_resumed_branch_publishes_its_binding_into_the_latest_root() {
    block_on(async {
        let (input, finish) = stream("partial");
        let scope = Scope::initial().with_binding("input", input).unwrap();
        let updates = Rc::new(std::cell::RefCell::new(Vec::new()));
        let writes = updates.clone();
        let scope = scope.with_updates(Rc::new(move |before, after| {
            writes.borrow_mut().push((before, after));
            Ok(())
        }));
        let (scope, pending) = eval::submit(scope, read("(cond (input (let y 4)))").unwrap())
            .now_or_never()
            .unwrap()
            .unwrap();
        let (mut scope, _) = eval::submit(scope, read("(let other 5)").unwrap())
            .await
            .unwrap();
        assert!(scope.global("y").is_none());
        finish.send(Ok(Value::num(1.))).unwrap();
        eval::settle(pending).await.unwrap();
        for (before, after) in updates.take() {
            scope = scope.merge_updates(&before, &after);
        }
        assert_eq!(scope.global("y"), Some(Value::num(4.)));
        assert_eq!(scope.global("other"), Some(Value::num(5.)));
    });
}

// r[verify peek.private-initializer]
#[test]
fn review_preview_leaves_forward_initializers_for_ordinary_evaluation() {
    block_on(async {
        let (scope, _) = eval::run(Scope::initial(), clave_core::PRELUDE)
            .await
            .unwrap();
        let (_, kind) = eval::run(
            scope.clone(),
            "(do (let a (peek b) b (gensym)) (type-of b))",
        )
        .await
        .unwrap();
        assert_eq!(kind, Value::sym("symbol"));
        let (_, effect) = eval::run(scope, "(cond ((let a (peek b) b (let effect 7)) effect))")
            .await
            .unwrap();
        assert_eq!(effect, Value::num(7.));
    });
}
