use super::is_separator;
use crate::Value;
use std::fmt::Write;

enum Part<'a> {
    Form(&'a Value),
    Punctuation(char),
}

// r[impl reader.roundtrip]
// r[impl reader.generated-symbol]
// r[impl reader.host-repr]
// r[impl host.names]
pub fn print(value: &Value) -> String {
    let mut rendered = String::new();
    let mut pending = vec![Part::Form(value)];
    while let Some(part) = pending.pop() {
        match part {
            Part::Punctuation(c) => rendered.push(c),
            Part::Form(Value::Number(number)) => write!(rendered, "{number}").unwrap(),
            Part::Form(Value::Symbol(name)) => {
                if let Some(name) = name.strip_prefix('\0') {
                    tagged(&mut rendered, "generated-symbol", name);
                } else if name.is_empty()
                    || name.chars().any(|c| is_separator(c) || c.is_control())
                    || name.parse::<f64>().is_ok()
                {
                    delimited(&mut rendered, name, '|');
                } else {
                    rendered.push_str(name);
                }
            }
            Part::Form(Value::String(text)) => delimited(&mut rendered, text, '"'),
            Part::Form(Value::List(items)) => {
                rendered.push('(');
                schedule(&mut pending, items.iter(), ')');
            }
            Part::Form(Value::Map(items)) => {
                rendered.push('{');
                let entries = items.iter().flat_map(|(key, value)| [key, value]);
                schedule(&mut pending, entries, '}');
            }
            Part::Form(Value::Native(name, _) | Value::PreviewNative(name, _)) => {
                tagged(&mut rendered, "native", name)
            }
            Part::Form(Value::Source(form)) => pending.push(Part::Form(form)),
            Part::Form(Value::External(name, _) | Value::Settling(name, _)) => {
                tagged(&mut rendered, "external", name)
            }
            Part::Form(Value::Volatile(_)) => rendered.push_str("(volatile)"),
            Part::Form(Value::Function(_)) => rendered.push_str("(function)"),
        }
    }
    rendered
}

fn schedule<'a>(
    pending: &mut Vec<Part<'a>>,
    forms: impl DoubleEndedIterator<Item = &'a Value>,
    closing: char,
) {
    pending.push(Part::Punctuation(closing));
    let mut forms = forms.rev().peekable();
    while let Some(form) = forms.next() {
        pending.push(Part::Form(form));
        if forms.peek().is_some() {
            pending.push(Part::Punctuation(' '));
        }
    }
}

fn tagged(out: &mut String, tag: &str, name: &str) {
    out.push('(');
    out.push_str(tag);
    out.push(' ');
    delimited(out, name, '"');
    out.push(')');
}

// r[impl reader.escapes]
fn delimited(out: &mut String, text: &str, delimiter: char) {
    out.push(delimiter);
    for c in text.chars() {
        match c {
            c if c == delimiter => {
                out.push('\\');
                out.push(c);
            }
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => write!(out, "\\u{{{:x}}}", u32::from(c)).unwrap(),
            c => out.push(c),
        }
    }
    out.push(delimiter);
}
