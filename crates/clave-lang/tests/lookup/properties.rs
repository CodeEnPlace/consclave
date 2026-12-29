//! Changing operand shape can change the result of a call, never the binding selected by its name.
use crate::{
    Error, NativeEffect::Pure, Primitive, Scope, Value, arbitrary::plain_value, evaluate, read,
};
use futures::{FutureExt, executor::block_on};
use proptest::prelude::*;

// r[verify eval.namespace]
fn call(head: Value, args: impl IntoIterator<Item = Value>) -> Value {
    Value::list(std::iter::once(head).chain(args))
}

// r[verify form.quote]
fn quoted(value: Value) -> Value {
    call(Value::sym("quote"), [value])
}

// r[verify eval.namespace]
static CALLBACK: Primitive = Primitive::function("callback", Pure, |_, args| {
    async move { Ok(Value::list(args)) }.boxed()
});

// r[verify eval.namespace]
fn operands(name: &str, arity: usize, sample: &Value, wrong_shape: bool) -> (Vec<Value>, bool) {
    let mut args = vec![quoted(sample.clone()); arity];
    let valid = match name {
        "quote" => arity == 1,
        "if" => arity == 3,
        "begin" => true,
        "map" => {
            if arity > 0 {
                args[0] = read("(fn (x) x)").unwrap();
            }
            if arity > 1 {
                args[1] = quoted(Value::list([sample.clone()]));
            }
            arity == 2
        }
        "fn" => {
            if arity > 0 {
                args[0] = if wrong_shape {
                    Value::sym("bad-parameters")
                } else {
                    Value::list([])
                };
            }
            arity >= 2 && !wrong_shape
        }
        "apply" => {
            if arity > 0 {
                args[0] = read("(fn (& xs) xs)").unwrap();
            }
            if arity > 1 {
                args[arity - 1] = if wrong_shape {
                    Value::num(0.)
                } else {
                    quoted(Value::list([]))
                };
            }
            arity >= 2 && !wrong_shape
        }
        _ => unreachable!(),
    };
    (args, valid)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 128, ..ProptestConfig::default() })]

    // r[verify eval.namespace]
    // r[verify value.variants]
    #[test]
    fn value_lookup_preserves_runtime_values_and_their_aliases(
        global in any::<Value>(), local in any::<Value>(), replacement in any::<Value>()
    ) {
        let mut scope = Scope::default();
        scope.bind_global("target", global.clone()).unwrap();
        let (_, original) = block_on(evaluate(scope.clone(), &Value::sym("target"))).unwrap();
        prop_assert_eq!(original, global);
        scope.locals.insert("target".into(), local.clone());
        let (mut scope, _) = block_on(evaluate(scope, &read("(let alias target)").unwrap())).unwrap();
        scope.locals.insert("target".into(), replacement.clone());
        let (_, selected) = block_on(evaluate(scope.clone(), &Value::sym("target"))).unwrap();
        let (_, alias) = block_on(evaluate(scope, &Value::sym("alias"))).unwrap();
        prop_assert_eq!(selected, replacement);
        prop_assert_eq!(alias, local);
    }

    // r[verify eval.namespace]
    // r[verify inspect.effects]
    #[test]
    fn reserved_calls_ignore_same_named_accepting_bindings(
        name in prop::sample::select(vec!["quote", "if", "map", "fn", "apply", "begin"]),
        sample in plain_value(), wrong_shape in any::<bool>(),
    ) {
        let clean = Scope::default();
        let (_, trap) = block_on(evaluate(clean.clone(), &read("(macro (& args) 123)").unwrap())).unwrap();
        let mut scope = clean.clone();
        scope.bind_global(name, trap.clone()).unwrap();
        scope.locals.insert(name.into(), trap);
        let (_, primitive) = block_on(evaluate(scope.clone(), &Value::sym(name))).unwrap();
        prop_assert!(matches!(&primitive, Value::Native(def) if def.name == name));
        scope.bind_global("alias", primitive).unwrap();

        // Hold both scopes and names fixed while crossing each arity boundary.
        for arity in 0..=5 {
            let (args, valid) = operands(name, arity, &sample, wrong_shape);
            let reference = call(Value::sym(name), args.clone());
            let expected = block_on(evaluate(clean.clone(), &reference)).map(|(_, v)| v);
            prop_assert_eq!(expected.is_ok(), valid, "unexpected reference result for {:?}", reference);
            for spelling in [name, "alias"] {
                let form = call(Value::sym(spelling), args.clone());
                let result = block_on(evaluate(scope.clone(), &form)).map(|(_, v)| v);
                if name == "fn" && valid {
                    // Separate evaluations allocate distinct closures. Compare the bodies by calling them.
                    let result = result?;
                    prop_assert!(matches!(result, Value::Function { .. }), "{}", spelling);
                    let (_, value) = block_on(evaluate(scope.clone(), &call(result, [])))?;
                    prop_assert_eq!(value, sample.clone());
                } else {
                    prop_assert_eq!(&result, &expected, "spelling {}, arity {}", spelling, arity);
                }
                for predicate in ["clave/is-pure", "clave/is-unwindable"] {
                    let inspect = call(Value::sym(predicate), [form.clone()]);
                    let reference_inspect = call(Value::sym(predicate), [reference.clone()]);
                    let (_, actual) = block_on(evaluate(scope.clone(), &inspect)).unwrap();
                    let (_, expected) = block_on(evaluate(clean.clone(), &reference_inspect)).unwrap();
                    prop_assert_eq!(actual, expected, "{:?}", inspect);
                }
            }
        }
    }

    // r[verify eval.namespace]
    // r[verify function.partial]
    #[test]
    fn ordinary_names_select_nearest_native_callable_closure_or_data(
        values in prop::collection::vec(plain_value(), 2..6),
        at_local in any::<bool>(), required in 1usize..4, optional in 0usize..3,
    ) {
        let max_arity = (required + optional + 1).max(values.len());
        let values: Vec<_> = values.into_iter().cycle().take(max_arity).collect();
        let quoted_values: Vec<_> = values.iter().cloned().map(quoted).collect();
        let base = Scope::default();
        let (_, variadic) = block_on(evaluate(base.clone(), &read("(fn (& xs) xs)").unwrap())).unwrap();
        let mut params: Vec<_> = (0..required).map(|i| Value::sym(format!("arg{i}"))).collect();
        for i in 0..optional {
            params.push(Value::list([Value::sym(format!("opt{i}")), quoted(values[0].clone())]));
        }
        let fixed_definition = call(Value::sym("fn"), [Value::list(params), Value::sym("arg0")]);
        let (_, fixed) = block_on(evaluate(base.clone(), &fixed_definition)).unwrap();
        let (_, mac) = block_on(evaluate(base.clone(), &read("(macro (& ignored) 47)").unwrap())).unwrap();
        for binding in [Value::Native(&CALLBACK), variadic, fixed.clone(), mac, values[0].clone()] {
            let mut scope = base.clone();
            if at_local {
                scope.bind_global("target", fixed.clone()).unwrap();
                scope.locals.insert("target".into(), binding.clone());
            } else {
                scope.bind_global("target", binding.clone()).unwrap();
            }
            let (_, alias) = block_on(evaluate(scope.clone(), &Value::sym("target"))).unwrap();
            prop_assert_eq!(&alias, &binding);
            scope.bind_global("alias", alias).unwrap();
            let capture = read("((fn (target) (fn () target)) alias)").unwrap();
            let (_, closure) = block_on(evaluate(scope.clone(), &capture)).unwrap();
            let mut caller = scope.clone();
            caller.locals.insert("target".into(), Value::sym("caller-shadow"));
            let (_, captured) = block_on(evaluate(caller, &call(closure, []))).unwrap();
            prop_assert_eq!(&captured, &binding);
            for arity in 0..=values.len() {
                for name in ["target", "alias"] {
                    let form = call(Value::sym(name), quoted_values[..arity].iter().cloned());
                    let result = block_on(evaluate(scope.clone(), &form)).map(|(_, v)| v);
                    match &binding {
                        Value::Native(_) => prop_assert_eq!(result, Ok(Value::list(values[..arity].to_owned()))),
                        Value::Function { is_macro: true, .. } => prop_assert_eq!(result, Ok(Value::num(47.))),
                        Value::Function { .. } if binding == fixed => match arity {
                            n if n < required => {
                                let partial = result?;
                                prop_assert!(matches!(partial, Value::Function { .. }), "expected a partial");
                                let rest = quoted_values[arity..required].iter().cloned();
                                let (_, value) = block_on(evaluate(scope.clone(), &call(partial, rest))).unwrap();
                                prop_assert_eq!(&value, &values[0]);
                            }
                            n if n <= required + optional => prop_assert_eq!(result, Ok(values[0].clone())),
                            _ => prop_assert!(matches!(result, Err(Error::InvalidArguments(_)))),
                        },
                        Value::Function { .. } => prop_assert_eq!(result, Ok(Value::list(values[..arity].to_owned()))),
                        _ => prop_assert!(matches!(result, Err(Error::TypeMismatch(_)))),
                    }
                }
            }
        }
    }
}
