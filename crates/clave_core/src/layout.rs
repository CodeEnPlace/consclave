//! Layout of a reader form. The source writer has already distinguished data from expressions.
use crate::{Value, print, read};
use pretty::{Arena, DocAllocator, DocBuilder};
use std::borrow::Cow;

type Doc<'a> = DocBuilder<'a, Arena<'a>>;

// r[impl writer.layout]
pub(crate) fn render(form: &Value, width: usize) -> String {
    let arena = Arena::new();
    document(&arena, form, true).pretty(width).to_string()
}

/// Lay out a printed reply without interpreting it as executable source.
pub fn format_reply(text: &str, width: usize) -> Cow<'_, str> {
    if text.len() <= width {
        return Cow::Borrowed(text);
    }
    let Ok(form) = read(text) else {
        return Cow::Borrowed(text);
    };
    // Distinct opaque values can print as identical map keys. Reading such a map loses entries.
    if print(&form) != text {
        return Cow::Borrowed(text);
    }
    let arena = Arena::new();
    Cow::Owned(document(&arena, &form, false).pretty(width).to_string())
}

fn document<'a>(arena: &'a Arena<'a>, value: &Value, source: bool) -> Doc<'a> {
    match value {
        Value::Map(entries) => {
            let pairs = entries.iter().map(|(k, v)| pair(arena, k, v, source));
            arena
                .intersperse(pairs, arena.line())
                .nest(1)
                .braces()
                .group()
        }
        Value::List(items) => {
            let mut items = items.iter().peekable();
            let Some(head) = items.next() else {
                return arena.text("()");
            };
            if !source && matches!(head, Value::List(_) | Value::Map(_)) {
                let children = std::iter::once(head)
                    .chain(items)
                    .map(|item| document(arena, item, source));
                return arena
                    .intersperse(children, arena.line())
                    .align()
                    .parens()
                    .group();
            }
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
            if source
                && let Some(prefix) = prefix
                && items.len() == 1
            {
                let child = items.next().unwrap();
                // The reader consumes ,@ as one token. Keep a following @ symbol distinct.
                if prefix != "," || !matches!(child, Value::Symbol(s) if s.starts_with('@')) {
                    return arena.text(prefix).append(document(arena, child, source));
                }
                return arena
                    .text("(unquote ")
                    .append(document(arena, child, source))
                    .append(")");
            }

            let mut header = document(arena, head, source);
            if matches!(name, "fn" | "macro")
                && let Some(params) = items.next()
            {
                header = header
                    .append(arena.line().append(document(arena, params, source)).nest(2))
                    .group();
            }
            if !source && matches!(head, Value::String(_)) {
                while let Some(atom) =
                    items.next_if(|v| !matches!(v, Value::List(_) | Value::Map(_)))
                {
                    header =
                        header.append(arena.line().append(document(arena, atom, source)).nest(2));
                }
                header = header.group();
            }
            let mut tail = arena.nil();
            while let Some(item) = items.next() {
                let entry = if name == "let"
                    && let Some(init) = items.next()
                {
                    pair(arena, item, init, source)
                } else {
                    document(arena, item, source)
                };
                tail = tail.append(arena.line()).append(entry);
            }
            header.append(tail.nest(2)).parens().group()
        }
        atom => arena.text(print(atom)),
    }
}

fn pair<'a>(arena: &'a Arena<'a>, key: &Value, value: &Value, source: bool) -> Doc<'a> {
    document(arena, key, source)
        .append(arena.line().append(document(arena, value, source)).nest(2))
        .group()
}

#[cfg(test)]
mod tests {
    use super::render;
    use crate::read;

    // r[verify cli.run-color]
    #[test]
    fn terminal_replies_keep_map_pairs_and_printed_values() {
        let reply = "(ok {name (quote bob) score 12})";
        assert_eq!(
            super::format_reply(reply, 24),
            "(ok\n  {name (quote bob)\n   score 12})"
        );
        assert_eq!(super::format_reply(reply, 80), reply);
        let opaque_keys = "{(function) 1 (function) 2}";
        assert_eq!(super::format_reply(opaque_keys, 12), opaque_keys);
    }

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
