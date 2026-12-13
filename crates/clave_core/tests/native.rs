use clave_core::{Scope, Value, eval::run, print};
use futures::executor::block_on;

// r[verify builtin.logic]
// r[verify primitive.logic]
#[test]
fn logic_uses_symbols_and_value_order() {
    for (source, expected) in [
        (
            "(list (nand true true) (nand true false) (nand false false))",
            "(false true true)",
        ),
        (
            "(list (<= 1 2) (<= 2 1) (<= 1 1) (<= (list 1) (list 1 2)))",
            "(true false true true)",
        ),
        (
            "(list (type-of 1) (type-of true) (type-of \"s\") (type-of (list)) (type-of {}) (type-of *) (type-of (fn () 1)))",
            "(number symbol string list map native function)",
        ),
    ] {
        let (_, value) = block_on(run(Scope::initial(), source)).expect(source);
        assert_eq!(print(&value), expected, "{source}");
    }
}

// r[verify builtin.number]
// r[verify primitive.number]
// r[verify error.result]
#[test]
fn arithmetic_handles_invalid_division_as_data() {
    let (_, value) = block_on(run(
        Scope::initial(),
        "(list (- 10 3) (* 2 3) (floor -1.2) (/ 7 2) (/ 1 0) (/ 0 -0))",
    ))
    .expect("arithmetic");
    assert_eq!(
        print(&value),
        "(7 6 -2 (ok 3.5) (error \"division by zero\") (error \"division by zero\"))",
    );
}

// r[verify builtin.collection]
// r[verify primitive.list]
#[test]
fn lists_support_prepend_and_empty_rest() {
    let (_, value) = block_on(run(
        Scope::initial(),
        "(list (list) (cons 1 (list 2 3)) (first (list 1 2)) (rest (list 1 2)) (rest (list)))",
    ))
    .expect("list operations");
    assert_eq!(print(&value), "(() (1 2 3) 1 (2) ())");
}

// r[verify builtin.collection]
// r[verify primitive.collection]
// r[verify value.persistence]
#[test]
fn maps_return_persistent_versions_and_ordered_keys() {
    let (_, value) = block_on(run(
        Scope::initial(),
        "((fn (original) (list (get original (quote x)) (get original (quote z)) (set original (quote x) 9) (del original (quote y)) (del original (quote z)) (keys original) original)) {y 2 x 1})",
    ))
    .expect("map operations");
    assert_eq!(
        print(&value),
        "((ok 1) (error \"key not found\") {x 9 y 2} {x 1} {x 1 y 2} (x y) {x 1 y 2})",
    );
}

// r[verify primitive.collection]
#[test]
fn lists_support_zero_based_indexing_and_persistent_updates() {
    let (_, value) = block_on(run(
        Scope::initial(),
        "((fn (original) (list (get original 1) (get original 3) (get original -1) (get original 0.5) (set original 0 9) (del original 1) (keys original) original)) (list 1 2 3))",
    ))
    .expect("indexed list operations");
    assert_eq!(
        print(&value),
        "((ok 2) (error \"list index out of range\") (error \"list index out of range\") (error \"list index out of range\") (9 2 3) (1 3) (0 1 2) (1 2 3))",
    );
}

// r[verify builtin.text]
// r[verify primitive.text]
#[test]
fn text_converts_unicode_scalars_and_arbitrary_symbol_names() {
    for (source, expected) in [
        (r#"(string->list "Aλ🙂")"#, "(65 955 128578)"),
        (r#"(list->string (list 65 955 128578))"#, r#"(ok "Aλ🙂")"#),
        (r#"(list->string (list))"#, r#"(ok "")"#),
        (
            r#"(list (list->string (list 55296)) (list->string (list 1114112)) (list->string (list 0.5)) (list->string (list "A")))"#,
            r#"((error "invalid Unicode scalar value") (error "invalid Unicode scalar value") (error "invalid Unicode scalar value") (error "invalid Unicode scalar value"))"#,
        ),
        (
            r#"(symbol->string (string->symbol "space name"))"#,
            r#""space name""#,
        ),
    ] {
        let (_, value) = block_on(run(Scope::initial(), source)).expect(source);
        assert_eq!(print(&value), expected, "{source}");
    }
}

// r[verify builtin.meta]
// r[verify primitive.serialization]
#[test]
fn serialization_returns_a_tagged_read_and_direct_print() {
    let (_, value) = block_on(run(
        Scope::initial(),
        r#"(list (read "(1 2)") (print (list 1 2)))"#,
    ))
    .expect("valid read and print");
    assert_eq!(print(&value), r#"((ok (1 2)) "(1 2)")"#);

    for source in [r#"(read "(")"#, r#"(read "1 2")"#] {
        let (_, value) = block_on(run(Scope::initial(), source)).expect(source);
        let Value::List(parts) = value else {
            panic!("read must return a result list")
        };
        assert_eq!(parts.len(), 2);
        assert!(matches!(&parts[0], Value::Symbol(tag) if tag == "error"));
        assert!(matches!(&parts[1], Value::String(reason) if !reason.is_empty()));
    }
}

// r[verify host.native]
// r[verify primitive.operands]
#[test]
fn native_operands_thread_the_caller_scope_in_source_order() {
    let (scope, value) = block_on(run(Scope::initial(), "(first (rest (list (let x 7) x)))"))
        .expect("native operands");
    assert_eq!(print(&value), "7");

    let (_, value) = block_on(run(scope, "x")).expect("committed operand binding");
    assert_eq!(print(&value), "7");
}

// r[verify error.abort]
// r[verify primitive.operands]
// r[verify primitive.list]
// r[verify primitive.collection]
// r[verify primitive.text]
#[test]
fn native_arity_and_type_faults_abort() {
    for (source, operation) in [
        (r#"(nand "a" true)"#, "nand"),
        (r#"(nand false "a")"#, "nand"),
        ("(* 1)", "*"),
        ("(first (list))", "first"),
        (
            "(first missing extra)",
            "first: expected 1 operand(s), got 2",
        ),
        ("(get (list 1) true)", "get"),
        ("(set (list 1) 1 2)", "set"),
        ("(del (list 1) -1)", "del"),
        (
            "(string->symbol (first (rest (list->string (list 0 97)))))",
            "string->symbol: reserved symbol name",
        ),
    ] {
        let result = block_on(run(Scope::initial(), source));
        assert!(
            matches!(result, Err(reason) if reason.contains(operation)),
            "{source}"
        );
    }
}
