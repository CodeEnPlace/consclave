//! Archive layout is separate from the single-line wire printer.
use clave_lang::{Value, print};

// r[impl archive.dump]
fn atom(v: &Value) -> String {
    let rendered = print(v);
    if !matches!(v, Value::String(s) if s.contains('\n')) {
        return rendered;
    }
    let mut chars = rendered.chars();
    let mut text = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next().unwrap() {
                'n' => text.push('\n'),
                escaped => {
                    text.push('\\');
                    text.push(escaped);
                }
            }
        } else {
            text.push(c);
        }
    }
    text
}

// r[impl archive.dump]
fn layout(v: &Value, indent: usize, out: &mut String) {
    let (open, close, fields): (_, _, Vec<&Value>) = match v {
        Value::List(xs) => ('(', ')', xs.iter().collect()),
        Value::Map(m) => (
            '{',
            '}',
            m.entries.iter().flat_map(|(k, v)| [k, v]).collect(),
        ),
        _ => {
            out.push_str(&atom(v));
            return;
        }
    };
    let multiline = print(v).len().saturating_add(indent) > 88;
    out.push(open);
    for (i, child) in fields.iter().enumerate() {
        if i > 0 && multiline && (open == '(' || i.is_multiple_of(2)) {
            out.push('\n');
            out.extend(std::iter::repeat_n(' ', indent + 2));
        } else if i > 0 {
            out.push(' ');
        }
        layout(child, indent + 2, out);
    }
    out.push(close);
}

// r[impl archive.dump]
pub(super) fn script(forms: &[Value]) -> String {
    let mut text = "(do".to_owned();
    for form in forms {
        text.push_str("\n  ");
        layout(form, 2, &mut text);
    }
    text.push_str(")\n");
    text
}
