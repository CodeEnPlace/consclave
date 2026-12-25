use clave_lang::{Error, Scope, evaluate, read};

// r[verify reader.form]
#[test]
fn reader_reports_utf8_byte_offsets() {
    assert!(matches!(read("λ )"), Err(Error::Syntax { offset: 3, .. })));
}

// r[verify error.abort]
// r[verify eval.namespace]
#[test]
fn evaluator_preserves_the_unbound_name() {
    let form = read("missing").unwrap();
    let result = futures::executor::block_on(evaluate(Scope::default(), &form));
    assert!(matches!(result, Err(Error::UnboundSymbol(name)) if name == "missing"));
}

// r[verify locks.entries]
// r[verify error.abort]
#[test]
fn protected_bindings_report_the_authority_failure() {
    use clave_lang::{Authority, Object, Value};
    let owner = iroh_base::SecretKey::generate().public();
    let mut obj = Object::default();
    let key = Value::sym("owned");
    obj.set(key.clone(), Value::num(1.), Authority::default())
        .unwrap();
    obj.lock(
        std::slice::from_ref(&key),
        Authority {
            caller: Some(owner),
            ..Authority::default()
        },
        true,
    )
    .unwrap();
    assert_eq!(
        obj.set(key, Value::num(2.), Authority::default()),
        Err(Error::Locked(owner))
    );
    let scope = Scope {
        inspect: true,
        ..Scope::default()
    };
    let result = futures::executor::block_on(evaluate(scope, &read("(let x 1)").unwrap()));
    assert!(matches!(result, Err(Error::ReadOnly(_))));
}

// r[verify limits.evaluation-depth]
// r[verify error.abort]
#[test]
fn nesting_limit_returns_a_typed_fault() {
    // Isolate the language limit from the debug evaluator's host stack requirement.
    std::thread::Builder::new()
        .stack_size(clave_lang::Interpreter::STACK_BYTES)
        .spawn(|| {
            let source = format!("{}1{}", "(begin ".repeat(128), ")".repeat(128));
            let form = read(&source).unwrap();
            let result = futures::executor::block_on(evaluate(Scope::default(), &form));
            assert!(matches!(result, Err(Error::NestingLimit)));
            assert_eq!(
                String::from(Error::NestingLimit),
                "evaluation nesting limit exceeded"
            );
        })
        .unwrap()
        .join()
        .unwrap();
}
