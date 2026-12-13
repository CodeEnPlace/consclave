use clave_core::{Outcome, Resolver, Scope, Value, print, read};
use futures::future::LocalBoxFuture;
use std::rc::Rc;

// r[verify reader.form]
#[test]
fn reads_exactly_one_form_with_surrounding_comments() {
    assert_eq!(
        print(&read("; ignored\r\n\u{2003}(one ; ignored\rtwo) ; end").unwrap()),
        "(one two)"
    );
    assert_eq!(
        read("(α }").unwrap_err(),
        "unexpected closing delimiter at byte 4"
    );

    for invalid in [
        "",
        "; just a comment",
        "one two",
        "(){}",
        "' ; no operand",
        ")",
        "}",
    ] {
        assert!(read(invalid).is_err(), "{invalid:?}");
    }
}

// r[verify reader.depth]
#[test]
fn rejects_excessive_nesting_before_running_out_of_stack() {
    let limit = format!("{}x{}", "(".repeat(256), ")".repeat(256));
    assert_eq!(print(&read(&limit).unwrap()), limit);
    for input in [
        format!("{}x{}", "(".repeat(16_384), ")".repeat(16_384)),
        format!("{}x", "'".repeat(16_384)),
    ] {
        assert!(read(&input).unwrap_err().contains("nesting limit"));
    }
}

// r[verify reader.atoms]
// r[verify value.boolean]
#[test]
fn distinguishes_numbers_symbols_strings_and_booleans() {
    assert!(matches!(read("+1.5e2").unwrap(), Value::Number(n) if n.0 == 150.0));
    assert!(matches!(read(".5").unwrap(), Value::Number(n) if n.0 == 0.5));
    assert!(matches!(read("1.").unwrap(), Value::Number(n) if n.0 == 1.0));
    assert!(matches!(read("+INFINITY").unwrap(), Value::Number(n) if n.0 == f64::INFINITY));
    assert!(matches!(read("NaN").unwrap(), Value::Number(n) if n.0.is_nan()));
    assert!(matches!(read("-inf").unwrap(), Value::Number(n) if n.0 == f64::NEG_INFINITY));
    assert!(matches!(read("-").unwrap(), Value::Symbol(name) if name == "-"));
    assert!(matches!(read("true").unwrap(), Value::Symbol(name) if name == "true"));
    assert!(matches!(read("false").unwrap(), Value::Symbol(name) if name == "false"));
    assert!(matches!(read(r#""true""#).unwrap(), Value::String(s) if s == "true"));
    assert!(matches!(read("|150|").unwrap(), Value::Symbol(name) if name == "150"));
}

// r[verify reader.collection]
#[test]
fn reads_ordered_maps_and_lists_without_evaluation() {
    let source = r#"{key (+ 1 2) (nested) {x y} key another "key" "value"}"#;
    let Value::Map(map) = read(source).unwrap() else {
        panic!("expected a map");
    };
    assert_eq!(map.len(), 3);
    assert_eq!(
        print(&Value::Map(map)),
        r#"{key another "key" "value" (nested) {x y}}"#
    );
    assert_eq!(print(&read("{x (+ 1 2)}").unwrap()), "{x (+ 1 2)}");
    assert_eq!(print(&read("()").unwrap()), "()");
    assert_eq!(print(&read("{}").unwrap()), "{}");

    for invalid in [
        "(x",
        "{k v",
        "{key}",
        "(}",
        "{key value)",
        "{key value other}",
    ] {
        assert!(read(invalid).is_err(), "{invalid:?}");
    }
}

// r[verify reader.quote]
#[test]
fn expands_reader_abbreviations_to_ordinary_lists() {
    assert_eq!(print(&read("'key").unwrap()), "(quote key)");
    assert_eq!(
        print(&read("`(a ,b ,@c 'd `(,e))").unwrap()),
        "(quasiquote (a (unquote b) (unquote-splicing c) (quote d) (quasiquote ((unquote e)))))",
    );
    assert_eq!(
        print(&read(",@'xs").unwrap()),
        "(unquote-splicing (quote xs))"
    );
    assert!(read(",@").is_err());
}

// r[verify reader.escapes]
#[test]
fn escapes_and_decodes_delimited_strings_and_symbols() {
    assert!(matches!(
        read(r#""quotes: \" slash: \\ \n\r\t\0\u{1F600} ; |""#).unwrap(),
        Value::String(s) if s == "quotes: \" slash: \\ \n\r\t\0😀 ; |",
    ));
    assert!(matches!(
        read(r"|name with \| ; \n \u{3BB}|").unwrap(),
        Value::Symbol(s) if s == "name with | ; \n λ",
    ));
    for invalid in [
        "\"incomplete",
        "|incomplete",
        r#""\q""#,
        r"|\q|",
        r#""\u{D800}""#,
        r#""\u{110000}""#,
        r#""\u{+123}""#,
        r#""\u{}""#,
        r#""\u{12""#,
    ] {
        assert!(read(invalid).is_err(), "{invalid:?}");
    }
}

// r[verify reader.roundtrip]
#[test]
fn prints_round_trippable_data() {
    for name in [
        "", "42", "NaN", "INF", "\r\0", "|", "foo bar", " ,@", "λ;β", "词",
    ] {
        let rendered = print(&Value::sym(name));
        assert!(
            matches!(read(&rendered).unwrap(), Value::Symbol(s) if s == name),
            "{rendered}"
        );
    }
    for string in ["", "\0\u{7}\u{7f}\u{85}", "quotes: \" and \\", "λ😀\n\t\r"] {
        let rendered = print(&Value::String(string.to_owned()));
        assert!(
            matches!(read(&rendered).unwrap(), Value::String(s) if s == string),
            "{rendered}"
        );
    }
    for number in [
        0.,
        -0.,
        f64::MIN,
        f64::MAX,
        f64::MIN_POSITIVE,
        f64::INFINITY,
        f64::NAN,
    ] {
        let rendered = print(&Value::num(number));
        assert!(
            matches!(read(&rendered).unwrap(), Value::Number(n) if n.0.to_bits() == number.to_bits()),
            "{rendered}",
        );
    }
    let value = read(r#"{|1| {1 "map" |false| ((quote yes) "😀") } () ""}"#).unwrap();
    assert_eq!(read(&print(&value)).unwrap(), value);
}

// r[verify reader.generated-symbol]
#[test]
fn reserves_generated_symbol_names_and_prints_them_as_data() {
    assert!(read("\0id:name").is_err());
    assert!(read(r"|\0id:name|").is_err());
    assert!(read(r"|\u{0}id:name|").is_err());

    let rendered = print(&Value::sym("\0id:example\n"));
    assert_eq!(rendered, r#"(generated-symbol "id:example\n")"#);
    assert!(matches!(read(&rendered).unwrap(), Value::List(_)));
}

fn passthrough(scope: Scope, values: Vec<Value>) -> LocalBoxFuture<'static, Outcome> {
    Box::pin(async { Ok((scope, Value::list(values))) })
}

// r[verify host.names]
// r[verify reader.host-repr]
#[test]
fn prints_host_value_kinds_with_escaped_names_as_data() {
    let name = "a\"b\n";
    let resolver: Resolver = Rc::new(|_| Box::pin(async { Ok(Value::num(1.0)) }));
    let native = print(&Value::Native(name.to_owned(), passthrough));
    let external = print(&Value::External(name.to_owned(), resolver));

    assert_eq!(native, r#"(native "a\"b\n")"#);
    assert_eq!(external, r#"(external "a\"b\n")"#);
    assert!(matches!(read(&native).unwrap(), Value::List(_)));
    assert!(matches!(read(&external).unwrap(), Value::List(_)));
}
