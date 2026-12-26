//! UTF-8 byte ranges for inline editing, submission and completion.
use clave_lang::{Value, print, read};

// r[impl tui.inline-editor]
#[derive(Clone, Copy, PartialEq)]
enum Token {
    Space,
    Comment,
    String,
    Symbol,
    Number,
    Punctuation,
}

// r[impl tui.inline-editor]
fn separator(c: char) -> bool {
    c.is_whitespace() || "(){}'`,;\"|".contains(c)
}

// r[impl tui.inline-editor]
fn token(s: &str) -> (Token, usize) {
    let mut chars = s.char_indices();
    let (_, c) = chars.next().expect("token starts within source");
    let end = |pred: fn(char) -> bool| {
        s[c.len_utf8()..]
            .find(pred)
            .map_or(s.len(), |i| c.len_utf8() + i)
    };
    match c {
        '"' | '|' => {
            let mut escaped = false;
            let mut n = s.len();
            for (i, d) in chars {
                if !escaped && d == c {
                    n = i + 1;
                    break;
                }
                escaped = !escaped && d == '\\';
            }
            (
                if c == '"' {
                    Token::String
                } else {
                    Token::Symbol
                },
                n,
            )
        }
        ';' => (Token::Comment, end(|v| matches!(v, '\n' | '\r'))),
        c if c.is_whitespace() => (Token::Space, end(|v| !v.is_whitespace())),
        ',' if s.starts_with(",@") => (Token::Punctuation, 2),
        c if separator(c) => (Token::Punctuation, 1),
        _ => {
            let n = end(separator);
            (
                if s[..n].parse::<f64>().is_ok() {
                    Token::Number
                } else {
                    Token::Symbol
                },
                n,
            )
        }
    }
}

// r[impl tui.inline-editor]
#[derive(Debug, PartialEq)]
pub struct Expression {
    pub start: usize,
    pub end: usize,
    pub source: String,
    pub complete: bool,
}

// r[impl tui.inline-editor]
pub fn expressions(draft: &str) -> Vec<Expression> {
    let mut spans = Vec::new();
    let mut pos = 0;
    while let Some(open) = draft[pos..].find("((") {
        let start = pos + open;
        pos = start + 2;
        let mut closes = Vec::new();
        while pos < draft.len() && !(closes.is_empty() && draft[pos..].starts_with("))")) {
            let (_, n) = token(&draft[pos..]);
            match &draft[pos..pos + n] {
                "(" => closes.push(")"),
                "{" => closes.push("}"),
                s if closes.last() == Some(&s) => {
                    closes.pop();
                }
                _ => {}
            }
            pos += n;
        }
        let complete = pos < draft.len();
        let source = format!("({}\n)", &draft[start + 2..pos]);
        pos += if complete { 2 } else { 0 };
        spans.push(Expression {
            start,
            end: pos,
            source,
            complete,
        });
    }
    spans
}
// r[impl tui.inline-editor]
/// The inline expression the cursor sits inside, if any.
pub fn at(draft: &str, cursor: usize) -> Option<Expression> {
    expressions(draft)
        .into_iter()
        .find(|e| cursor > e.start && cursor <= e.end)
}

// r[impl tui.inline-submit]
/// Replace each expression span with the text its evaluation contributed.
///
/// r[tui.inline-submit]: a string result contributes its contents and any other value its printed form, and
/// inserted output stays literal — it is never rescanned for further expressions.
pub fn splice(draft: &str, results: &[String]) -> String {
    let mut out = String::with_capacity(draft.len());
    let mut cut = 0;
    for (expression, result) in expressions(draft).iter().zip(results) {
        out.push_str(&draft[cut..expression.start]);
        out.push_str(result);
        cut = expression.end;
    }
    out.push_str(&draft[cut.min(draft.len())..]);
    out
}

// r[impl tui.inline-submit]
/// The text an evaluated result contributes to the sent message.
pub fn contribution(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => clave_lang::print(other),
    }
}

// r[impl tui.inline-completion]
/// What the completion helper needs: the expression as data, and the depth-first index of the symbol being
/// typed.
#[derive(Debug, PartialEq)]
pub struct Completion {
    pub form: Value,
    pub index: usize,
    /// Byte range of the partial word inside the draft, so an accepted candidate replaces exactly it.
    pub word: std::ops::Range<usize>,
}

// r[impl tui.inline-completion]
pub fn completion(draft: &str, cursor: usize) -> Option<Completion> {
    let e = expressions(draft)
        .into_iter()
        .find(|e| cursor >= e.start + 2 && cursor <= e.end - if e.complete { 2 } else { 0 })?;
    let body = e.start + 2..e.end - if e.complete { 2 } else { 0 };
    let mut range = cursor..cursor;
    let mut pos = body.start;
    let mut literal_end = false;
    while pos < body.end {
        let rest = &draft[pos..body.end];
        let (kind, n) = token(rest);
        let next = pos + n;
        if kind == Token::Symbol && pos <= cursor && cursor <= next {
            range = pos..next;
        } else if pos <= cursor
            && cursor < next
            && matches!(kind, Token::Comment | Token::String | Token::Number)
        {
            return None;
        }
        if cursor == next && matches!(kind, Token::Comment | Token::String | Token::Number) {
            literal_end = true;
        }
        pos = next;
    }
    if range.is_empty() && literal_end {
        return None;
    }
    let text = &draft[range.clone()];
    let symbol = if text.is_empty() {
        Value::sym("")
    } else {
        read(text).ok()?
    };
    let with = |sub: &str| {
        completion_form(&format!(
            "({} {} {}",
            &draft[body.start..range.start],
            sub,
            &draft[range.end..body.end]
        ))
    };
    let form = with(&print(&symbol))?;
    // Use a unique string marker so the reader resolves quote sugar and canonical map order for us.
    let mut name = String::from("cursor");
    while contains(&form, &Value::String(name.clone())) {
        name.push('_');
    }
    let marker = Value::String(name);
    let marked = with(&print(&marker))?;
    let (_, _, index) = locate(&marked, &marker, &symbol);
    Some(Completion {
        form,
        index: index?,
        word: range,
    })
}
// Completion reads partial source. Missing map values become () only in the helper's input.
// r[impl tui.inline-completion]
fn completion_form(mut source: &str) -> Option<Value> {
    let mut out = String::new();
    let mut open = Vec::<(char, usize)>::new();
    while !source.is_empty() {
        let (kind, n) = token(source);
        let (s, remaining) = source.split_at(n);
        source = remaining;
        match s {
            ")" | "}" => {
                let (close, count) = open.pop()?;
                if !s.starts_with(close) {
                    return None;
                }
                if close == '}' && count % 2 == 1 {
                    out.push_str(" ()");
                }
            }
            "'" | "`" | "," | ",@" => {}
            _ if !matches!(kind, Token::Comment | Token::Space) => {
                if let Some((_, count)) = open.last_mut() {
                    *count += 1;
                }
                if s == "(" {
                    open.push((')', 0));
                }
                if s == "{" {
                    open.push(('}', 0));
                }
            }
            _ => {}
        }
        out.push_str(s);
    }
    out.push('\n');
    for (close, count) in open.into_iter().rev() {
        if close == '}' && count % 2 == 1 {
            out.push_str(" ()");
        }
        out.push(close);
    }
    read(&out).ok()
}

// r[impl tui.inline-completion]
fn contains(v: &Value, needle: &Value) -> bool {
    match v {
        Value::List(xs) => xs.iter().any(|x| contains(x, needle)),
        Value::Map(xs) => xs
            .entries
            .iter()
            .any(|(k, v)| contains(k, needle) || contains(v, needle)),
        _ => v == needle,
    }
}

// Replacing a map key by the marker can change its position. Restore key ordering before counting symbols.
// r[impl tui.inline-completion]
fn locate(v: &Value, marker: &Value, replacement: &Value) -> (Value, usize, Option<usize>) {
    if v == marker {
        return (replacement.clone(), 1, Some(0));
    }
    let mut count = 0;
    let mut index = None;
    let mut merge = |(v, n, i): (Value, usize, Option<usize>)| {
        if let Some(i) = i {
            index = Some(count + i);
        }
        count += n;
        v
    };
    let restored = match v {
        Value::List(xs) => Value::list(
            xs.iter()
                .map(|item| merge(locate(item, marker, replacement))),
        ),
        Value::Map(xs) => {
            let mut pairs: Vec<_> = xs
                .entries
                .iter()
                .map(|(k, v)| {
                    (
                        locate(k, marker, replacement),
                        locate(v, marker, replacement),
                    )
                })
                .collect();
            pairs.sort_by(|a, b| a.0.0.cmp(&b.0.0));
            let mut restored = clave_lang::Object::default();
            restored
                .entries
                .extend(pairs.into_iter().map(|(k, v)| (merge(k), merge(v))));
            Value::Map(restored)
        }
        Value::Symbol(_) => return (v.clone(), 1, None),
        _ => v.clone(),
    };
    (restored, count, index)
}

// r[verify tui.inline-completion]
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    // r[verify tui.inline-completion]
    fn cursor_index_matches_quoted_and_sorted_form_data() {
        let s = "((list '(a x) {z foo a bar} (skill ";
        let c = completion(s, s.len()).unwrap();
        assert_eq!(
            print(&c.form),
            "(list (quote (a x)) {a bar z foo} (skill ||))"
        );
        assert_eq!(c.index, 9);
        assert!(c.word.is_empty());
        let at = s.find("foo").unwrap();
        let c = completion(s, at + 1).unwrap();
        assert_eq!(c.index, 7);
        assert_eq!(&s[c.word], "foo");
        let at = s.find("z foo").unwrap();
        assert_eq!(completion(s, at).unwrap().index, 6);
        assert!(completion("hello ((list \"x\")", 14).is_none());
    }
    #[test]
    // r[verify tui.inline-completion]
    fn completion_supplies_missing_map_values_only_in_its_preview() {
        for (s, at, form, index) in [
            ("((list {cla", "cla", "(list {cla ()})", 1),
            ("((list {cla}))", "cla", "(list {cla ()})", 1),
            (
                "((list {a (list {cla",
                "cla",
                "(list {a (list {cla ()})})",
                3,
            ),
            ("((list {a 1 ", "", "(list {|| () a 1})", 1),
        ] {
            let cursor = if at.is_empty() {
                s.len()
            } else {
                s.find(at).unwrap() + at.len()
            };
            let c = completion(s, cursor).unwrap();
            assert_eq!(print(&c.form), form);
            assert_eq!(c.index, index);
        }
    }

    #[test]
    // r[verify tui.inline-completion]
    fn completion_after_literal_or_comment_needs_a_token_boundary() {
        for s in ["((f 42", "((f \"text\"", "((f ; note"] {
            assert!(completion(s, s.len()).is_none(), "{s}");
            let separated = format!("{s}\n");
            assert!(
                completion(&separated, separated.len()).is_some(),
                "{separated}"
            );
        }
    }
}
