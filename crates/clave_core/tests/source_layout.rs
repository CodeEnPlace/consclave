use clave_core::{Scope, eval::run, read, write_source_with_width};
use futures::executor::block_on;

// r[verify writer.layout]
#[test]
fn flat_and_indented_source_reload_the_same_nested_data() {
    let value = read(r#"{alpha (a b c) beta ("one two" "three four")}"#).unwrap();
    let flat = write_source_with_width(&value, 120).unwrap();
    assert!(!flat.contains('\n'));
    let narrow = write_source_with_width(&value, 18).unwrap();
    assert!(narrow.contains("\n "), "{narrow}");
    assert_eq!(narrow, write_source_with_width(&value, 18).unwrap());
    assert!(narrow.lines().all(|line| line.trim_end() == line));
    for source in [flat, narrow] {
        let (_, loaded) = block_on(run(Scope::initial(), &source)).unwrap();
        assert_eq!(loaded, value);
    }
}

// r[verify writer.closures] r[verify writer.layout]
#[test]
fn plain_lambdas_print_as_readable_executable_source() {
    block_on(async {
        let scope = Scope::initial();
        let (_, callable) = run(scope.clone(), "(fn (x) (list x x))").await.unwrap();
        let source = write_source_with_width(&callable, 14).unwrap();
        assert_eq!(source, "(fn (x)\n  (list x x))");
        let (_, result) = run(scope, &format!("({source} 7)")).await.unwrap();
        assert_eq!(result, read("(7 7)").unwrap());
    });
}
