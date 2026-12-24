use clave_lang::{Error, Scope, evaluate, read};

#[test]
fn reader_reports_utf8_byte_offsets() {
    assert!(matches!(read("λ )"), Err(Error::Syntax { offset: 3, .. })));
}

#[test]
fn evaluator_preserves_the_unbound_name() {
    let form = read("missing").unwrap();
    let result = futures::executor::block_on(evaluate(Scope::default(), &form));
    assert!(matches!(result, Err(Error::UnboundSymbol(name)) if name == "missing"));
}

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
            admin: None,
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
    assert!(matches!(
        result,
        Err(Error::ReadOnly("global binding in read-only evaluation"))
    ));
}
