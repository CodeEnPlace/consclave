use clave_lang::{Scope, Value, evaluate, read};

// r[verify function.arguments]
// r[verify function.partial]
// r[verify function.capture]
// r[verify function.defaults]
#[test]
fn partial_call_keeps_lexical_arguments_and_defers_optional_defaults() {
    let form = read("((((fn (x) (fn (a b (c x)) c)) 9) 1) 2)").unwrap();
    let (_, result) = futures::executor::block_on(evaluate(Scope::default(), &form)).unwrap();
    assert_eq!(result, Value::num(9.));
}

// r[verify inspect.effects]
#[test]
fn inspection_follows_rebindings_and_never_runs_an_external() {
    let forms = [
        (
            "(do (let f (fn () (let x 1) x)) (clave/is-pure f))",
            "false",
        ),
        (
            "(do (let f (fn () (let x 1) x)) (clave/is-unwindable f))",
            "true",
        ),
        ("(clave/is-unwindable (do (let x 1) x))", "true"),
        ("(clave/is-pure unknown)", "false"),
        (
            "(do (let ok (fn () 1) f (fn () (ok))) (let ok (fn () (let x 1))) (clave/is-pure f))",
            "false",
        ),
        (
            "(do (let safe (fn () 1) f (fn (unknown) (let safe unknown) (safe))) (clave/is-unwindable f))",
            "false",
        ),
    ];
    for (source, want) in forms {
        let (_, v) =
            futures::executor::block_on(evaluate(Scope::default(), &read(source).unwrap()))
                .unwrap();
        assert_eq!(v, Value::sym(want), "{source}");
    }
}

// r[verify form.macro]
// r[verify function.partial]
// r[verify form.quasiquote]
#[test]
fn partial_macros_keep_operands_unevaluated_and_templates_splice_in_order() {
    let form =
        read("(do (let m (macro (a b) '42) p (m missing)) (let xs '(2 3)) `(,(p missing) ,@xs))")
            .unwrap();
    let (_, v) = futures::executor::block_on(evaluate(Scope::default(), &form)).unwrap();
    assert_eq!(
        v,
        Value::list([Value::num(42.), Value::num(2.), Value::num(3.)])
    );
}

// r[verify value.persistence]
// r[verify eval.transaction]
// r[verify scope.root]
// r[verify scope.let-value]
// r[verify scope.shadow]
// r[verify form.do]
#[test]
fn binding_groups_run_in_order_and_keep_local_bindings_lexical() {
    use futures::executor::block_on;
    let (scope, v) = block_on(evaluate(
        Scope::default(),
        &read("(do (let x 1) (let y x z y))").unwrap(),
    ))
    .unwrap();
    assert_eq!(v, read("{y 1 z 1}").unwrap());
    let (_, v) = block_on(evaluate(
        scope.clone(),
        &read("((fn () (let x 9) (if false missing x)))").unwrap(),
    ))
    .unwrap();
    assert_eq!(v, Value::num(9.));
    assert_eq!(scope.lookup("x"), Some(&Value::num(1.)));
    assert!(
        block_on(evaluate(
            scope.clone(),
            &read("(do (let x 2) (let a 0 a 1))").unwrap()
        ))
        .is_err()
    );
    let (_, v) = block_on(evaluate(scope, &read("(do (let x 3) x)").unwrap())).unwrap();
    assert_eq!(v, Value::num(3.));
}

// r[verify function.operands]
#[test]
fn calls_use_current_globals_captured_locals_and_the_callers_operand_order() {
    use futures::executor::block_on;
    for (source, want) in [
        // r[verify function.late]
        ("(do (let x 7 f (fn (a b) x)) (f (let x 12) x))", "12"),
        ("(do (let x 7 f (fn (a b) b)) (f (let x 12) x))", "12"),
        (
            "(do (let x 3 f ((fn () (let x 1) (fn () x)))) ((fn () (let x 2) (f))))",
            "1",
        ),
        // r[verify function.body]
        // r[verify eval.namespace]
        // r[verify form.bindings]
        ("(do (let f (fn (x) (let y x) y) alias f) (alias 5))", "5"),
        // r[verify function.parameters]
        // r[verify eval.apply]
        ("(apply (fn (a (b a) & xs) xs) 1 '(2 3 4))", "(3 4)"),
        // r[verify function.defaults]
        ("((fn (a (b a) (c b)) c) 42)", "42"),
        ("((fn ((x missing)) x) 6)", "6"),
        // r[verify eval.eval]
        ("((fn () (let x 2) (eval 'x)))", "2"),
        // r[verify eval.macro-scope]
        (
            "(do (let m ((fn () (let f (fn () 'x)) (macro () (f))))) ((fn () (let x 4) (m))))",
            "4",
        ),
        // r[verify form.if]
        // r[verify value.boolean]
        // r[verify form.quote]
        ("(if () 'yes missing)", "yes"),
        // r[verify form.do]
        ("(do)", "()"),
    ] {
        let (_, v) = block_on(evaluate(Scope::default(), &read(source).unwrap())).unwrap();
        assert_eq!(v, read(want).unwrap(), "{source}");
    }
}

// r[verify eval.parameter-validation]
// r[verify function.excess]
// r[verify eval.quasiquote]
#[test]
fn malformed_parameters_excess_arguments_and_splices_fault() {
    for source in [
        "(fn (x x) x)",
        "(macro ((x 1) y) y)",
        "(fn (& x y) y)",
        "(fn ((x)) x)",
        "(fn ())",
        "((fn (x) (fn (y) y)) 1 2)",
        "(apply (fn (x) x) 3)",
        "`(,@3)",
        "`,@'(1)",
        "(quasiquote (unquote x y))",
    ] {
        assert!(
            futures::executor::block_on(evaluate(Scope::default(), &read(source).unwrap()))
                .is_err(),
            "{source}"
        );
    }
    let form = read("((fn () (let x 1) `{`(,x) ,x}))").unwrap();
    let (_, v) = futures::executor::block_on(evaluate(Scope::default(), &form)).unwrap();
    assert_eq!(v, read("{(quasiquote ((unquote x))) 1}").unwrap());
}

// r[verify eval.fresh]
#[test]
fn evaluating_stored_function_syntax_reproduces_its_structural_value() {
    use futures::executor::block_on;
    let form = read("(let code '(fn () 1) f (eval code) alias f g (eval code))").unwrap();
    let (scope, _) = block_on(evaluate(Scope::default(), &form)).unwrap();
    assert_eq!(scope.lookup("f"), scope.lookup("alias"));
    assert_eq!(scope.lookup("f"), scope.lookup("g"));
}

// r[verify form.do]
#[test]
fn do_publishes_to_the_current_frame_and_a_lambda_confines_its_bindings() {
    let (scope, result) = futures::executor::block_on(evaluate(
        Scope::default(),
        &read("(do (let x 1) (let seen ((fn () (do (let x 2) x)))) x)").unwrap(),
    ))
    .unwrap();
    assert_eq!(result, Value::num(1.));
    assert_eq!(scope.lookup("x"), Some(&Value::num(1.)));
    assert_eq!(scope.lookup("seen"), Some(&Value::num(2.)));
    assert!(clave_lang::stock("begin").is_none());
}

// r[verify volatile.demand]
// r[verify value.plain]
// r[verify eval.uneval]
// r[verify function.capture]
#[test]
fn inspecting_a_procedure_or_calling_an_unrelated_branch_leaves_its_capture_undemanded() {
    // r[verify volatile.demand]
    struct Capture(bool);
    // r[verify volatile.demand]
    impl clave_lang::Pending for Capture {
        // r[verify volatile.alias]
        fn id(&self) -> u64 {
            u64::from(self.0)
        }
        // r[verify value.volatile]
        fn finished(&self) -> bool {
            self.0
        }
        // r[verify volatile.demand]
        fn sample(&self) -> Result<Option<Value>, clave_lang::Error> {
            Ok(self.0.then(|| Value::num(12.)))
        }
        // r[verify volatile.demand]
        fn read(
            &self,
            _: bool,
        ) -> futures::future::BoxFuture<'static, Result<Value, clave_lang::Error>> {
            panic!("inspect or call demanded an embedded capture")
        }
    }
    for settled in [false, true] {
        let mut scope = Scope {
            globals: clave_lang::initial(),
            ..Scope::default()
        };
        scope
            .bind_global(
                "pending",
                Value::Volatile(std::sync::Arc::new(Capture(settled))),
            )
            .unwrap();
        let (scope, _) = futures::executor::block_on(evaluate(
            scope,
            &read("(let f ((fn (x) (fn (take) (if take x 7))) pending))").unwrap(),
        ))
        .unwrap();
        for (source, expected) in [
            ("(f false)", Value::num(7.)),
            ("(uneval f)", scope.lookup("f").unwrap().clone()),
            ("(clave/is-plain f)", Value::sym("false")),
            (
                "(clave/is-volatile f)",
                Value::sym(if settled { "false" } else { "true" }),
            ),
        ] {
            let (_, actual) =
                futures::executor::block_on(evaluate(scope.clone(), &read(source).unwrap()))
                    .unwrap();
            assert_eq!(actual, expected, "{source}");
        }
    }
}
