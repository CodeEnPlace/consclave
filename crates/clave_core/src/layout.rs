//! Layout of a reader form. The source writer has already distinguished data from expressions.
use crate::{Value, print};
use pretty::{Arena, DocAllocator, DocBuilder};

type Doc<'a> = DocBuilder<'a, Arena<'a>>;

// r[impl writer.layout]
pub(crate) fn render(form: &Value, width: usize) -> String {
    let arena = Arena::new();
    document(&arena, form).pretty(width).to_string()
}

fn document<'a>(arena: &'a Arena<'a>, value: &Value) -> Doc<'a> {
    match value {
        Value::Map(entries) => {
            let pairs = entries.iter().map(|(k, v)| pair(arena, k, v));
            arena
                .intersperse(pairs, arena.line())
                .nest(1)
                .braces()
                .group()
        }
        Value::List(items) => {
            let mut items = items.iter();
            let Some(head) = items.next() else {
                return arena.text("()");
            };
            let name = match head {
                Value::Symbol(s) => s.as_str(),
                _ => "",
            };
            let prefix = match name {
                "quote" => Some("'"),
                "quasiquote" => Some("`"),
                "unquote" => Some(","),
                "unquote-splicing" => Some(",@"),
                _ => None,
            };
            if let Some(prefix) = prefix
                && items.len() == 1
            {
                let child = items.next().unwrap();
                // The reader consumes ,@ as one token. Keep a following @ symbol distinct.
                if prefix != "," || !matches!(child, Value::Symbol(s) if s.starts_with('@')) {
                    return arena.text(prefix).append(document(arena, child));
                }
                return arena
                    .text("(unquote ")
                    .append(document(arena, child))
                    .append(")");
            }

            let mut header = document(arena, head);
            if matches!(name, "fn" | "macro")
                && let Some(params) = items.next()
            {
                header = header
                    .append(arena.line().append(document(arena, params)).nest(2))
                    .group();
            }
            let mut tail = arena.nil();
            while let Some(item) = items.next() {
                let entry = if name == "let"
                    && let Some(init) = items.next()
                {
                    pair(arena, item, init)
                } else {
                    document(arena, item)
                };
                tail = tail.append(arena.line()).append(entry);
            }
            header.append(tail.nest(2)).parens().group()
        }
        atom => arena.text(print(atom)),
    }
}

fn pair<'a>(arena: &'a Arena<'a>, key: &Value, value: &Value) -> Doc<'a> {
    document(arena, key)
        .append(arena.line().append(document(arena, value)).nest(2))
        .group()
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::read;

    // r[verify writer.layout]
    #[test]
    fn broken_functions_keep_the_parameter_list_with_the_operator() {
        let form = read("(fn (x) (first x) (last x))").unwrap();
        assert_eq!(render(&form, 16), "(fn (x)\n  (first x)\n  (last x))");
        assert_eq!(render(&form, 80), "(fn (x) (first x) (last x))");
    }

    // r[verify writer.layout]
    #[test]
    fn break_bindings_as_pairs_and_keep_escaped_tokens_whole() {
        let form = read(r#"(let a "a long string" b (quote |42|))"#).unwrap();
        let source = render(&form, 12);
        assert_eq!(source, "(let\n  a\n    \"a long string\"\n  b '|42|)");
        assert_eq!(read(&source).unwrap(), form);
        let comma = read("(unquote @x)").unwrap();
        assert_eq!(read(&render(&comma, 1)).unwrap(), comma);
    }
}
