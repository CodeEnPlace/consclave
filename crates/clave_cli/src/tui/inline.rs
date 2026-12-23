//! Editor coordinates are UTF-8 byte offsets. Only the doubled outer delimiters collapse.
use clave_core::{Value, print, read};
use ratatui::{
    style::Color,
    text::{Line, Span},
};
use std::ops::Range;

pub(super) struct Context {
    pub form: Value,
    pub index: usize,
    pub range: Range<usize>,
}

#[derive(Clone, Copy, PartialEq)]
enum Token {
    Space,
    Comment,
    String,
    Symbol,
    Number,
    Punctuation,
}

fn separator(c: char) -> bool {
    c.is_whitespace() || "(){}'`,;\"|".contains(c)
}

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

struct Expression {
    raw: Range<usize>,
    body: Range<usize>,
    closed: bool,
}

pub(super) struct Layout<'a> {
    raw: &'a str,
    hidden: Vec<usize>,
    displayed: String,
    colors: Vec<(Range<usize>, Color)>,
    expressions: Vec<Expression>,
}

impl<'a> Layout<'a> {
    // r[impl tui.inline-editor]
    pub(super) fn parse(raw: &'a str) -> Self {
        let mut layout = Self {
            raw,
            hidden: vec![],
            displayed: String::new(),
            colors: vec![],
            expressions: vec![],
        };
        let mut pos = 0;
        while let Some(next) = raw[pos..].find("((") {
            let start = pos + next;
            layout.displayed.push_str(&raw[pos..start]);
            layout.hidden.push(start + 1);
            layout.push("(", Some(Color::LightCyan));
            pos = start + 2;
            let mut nesting = Vec::new();
            let mut closed = false;
            while pos < raw.len() {
                let rest = &raw[pos..];
                if nesting.is_empty() && rest.starts_with("))") {
                    closed = true;
                    break;
                }
                let (kind, size) = token(rest);
                let s = &rest[..size];
                match s {
                    "(" => nesting.push(")"),
                    "{" => nesting.push("}"),
                    ")" | "}" if nesting.last() == Some(&s) => {
                        nesting.pop();
                    }
                    _ => {}
                }
                let color = match kind {
                    Token::Space => None,
                    Token::Comment => Some(Color::DarkGray),
                    Token::Number => Some(Color::Yellow),
                    Token::String => Some(Color::Green),
                    Token::Punctuation => Some(Color::LightCyan),
                    Token::Symbol
                        if matches!(
                            s,
                            "let" | "fn" | "cond" | "quote" | "quasiquote" | "macro" | "peek"
                        ) =>
                    {
                        Some(Color::Magenta)
                    }
                    Token::Symbol => Some(Color::Cyan),
                };
                layout.push(s, color);
                pos += size;
            }
            let body = start + 2..pos;
            if closed {
                layout.hidden.push(pos + 1);
                layout.push(")", Some(Color::LightCyan));
                pos += 2;
            }
            layout.expressions.push(Expression {
                raw: start..pos,
                body,
                closed,
            });
        }
        layout.displayed.push_str(&raw[pos..]);
        layout
    }

    fn push(&mut self, s: &str, color: Option<Color>) {
        let start = self.displayed.len();
        self.displayed.push_str(s);
        if let Some(color) = color {
            self.colors.push((start..self.displayed.len(), color));
        }
    }

    pub(super) fn display(&self) -> String {
        self.displayed.clone()
    }
    pub(super) fn display_cursor(&self, raw: usize) -> usize {
        let raw = raw.min(self.raw.len());
        raw - self.hidden.partition_point(|i| *i < raw)
    }
    pub(super) fn raw_cursor(&self, display: usize) -> usize {
        let mut raw = display.min(self.displayed.len());
        for hidden in &self.hidden {
            if *hidden > raw {
                break;
            }
            raw += 1;
        }
        raw
    }
    pub(super) fn line(&self, range: Range<usize>) -> Line<'static> {
        let mut spans = Vec::new();
        let mut pos = range.start;
        for (span, color) in &self.colors {
            if span.start >= range.end {
                break;
            }
            if span.end <= pos {
                continue;
            }
            let start = span.start.max(pos);
            let end = span.end.min(range.end);
            if pos < start {
                spans.push(Span::raw(self.displayed[pos..start].to_owned()));
            }
            spans.push(Span::styled(self.displayed[start..end].to_owned(), *color));
            pos = end;
        }
        if pos < range.end {
            spans.push(Span::raw(self.displayed[pos..range.end].to_owned()));
        }
        Line::from(spans)
    }
    fn active(&self, raw: usize) -> Option<&Expression> {
        self.expressions
            .iter()
            .find(|e| e.body.start <= raw && raw <= e.body.end)
    }
    pub(super) fn in_sexp(&self, raw: usize) -> bool {
        self.active(raw).is_some()
    }
    // r[impl tui.inline-submit] r[impl tui.model-command] r[impl tui.model-command]
    pub(super) fn submit(&self, mind: &str) -> Result<String, String> {
        let mind = print(&Value::String(mind.into()));
        let mut parts = Vec::new();
        let mut commands = Vec::new();
        let mut has_message = false;
        let mut pos = 0;
        for expr in &self.expressions {
            if !expr.closed {
                return Err("Close the inline expression with )) before sending".into());
            }
            let prose = &self.raw[pos..expr.raw.start];
            if !prose.is_empty() {
                has_message |= !prose.trim().is_empty();
                parts.push(print(&Value::String(prose.into())));
            }
            let form = read(&format!("({}\n)", &self.raw[expr.body.clone()]))?;
            if let Value::List(call) = &form
                && call.front() == Some(&Value::sym("set-model"))
            {
                if call.len() != 4 {
                    return Err("set-model expects a provider, model and thinking level".into());
                }
                // Scope only the operator. Computed arguments still evaluate in the original scope.
                let args = call
                    .iter()
                    .skip(1)
                    .map(|arg| match arg {
                        Value::Symbol(_) => format!("'{}", print(arg)),
                        _ => print(arg),
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                let command = format!("((with-mind {mind} set-model) {args})");
                if self.expressions.len() == 1
                    && prose.trim().is_empty()
                    && self.raw[expr.raw.end..].trim().is_empty()
                {
                    return Ok(command);
                }
                commands.push((std::mem::take(&mut parts), command));
            } else {
                let mut source = print(&form);
                if uses_model_command(&form, 0) {
                    source = format!("(with-mind {mind} {source})");
                }
                parts.push(format!(
                    "((fn (value) (cond ((clave/is-string value) value) ('true (print value)))) {source})"
                ));
                has_message = true;
            }
            pos = expr.raw.end;
        }
        let prose = &self.raw[pos..];
        if parts.is_empty() || !prose.is_empty() {
            has_message |= !prose.trim().is_empty();
            parts.push(print(&Value::String(prose.into())));
        }
        let mut message = rendered_text(parts);
        if commands.is_empty() {
            return Ok(format!("(mind/send {mind} {message})"));
        }
        for (prefix, command) in commands.into_iter().rev() {
            // The helper returns syntax; eval executes it in the calling scope. A failure skips
            // the entire suffix, and a successful suffix can still bind ordinary top-level names.
            message = format!(
                "(eval ((fn (result) (if (= (first result) 'ok) (quote {message}) (list 'quote result))) {command}))"
            );
            if !prefix.is_empty() {
                let prefix = rendered_text(prefix);
                message = format!(
                    "((fn (prefix suffix) (if (clave/is-string suffix) (string-append prefix suffix) suffix)) {prefix} {message})"
                );
            }
        }
        let success = if has_message {
            format!("(mind/send {mind} text)")
        } else {
            "(ok ())".into()
        };
        Ok(format!(
            "((fn (text) (if (clave/is-string text) {success} text)) {message})"
        ))
    }

    // r[impl tui.inline-completion]
    pub(super) fn completion(&self, cursor: usize) -> Option<Context> {
        let e = self.active(cursor)?;
        let mut range = cursor..cursor;
        let mut pos = e.body.start;
        let mut literal_end = false;
        while pos < e.body.end {
            let rest = &self.raw[pos..e.body.end];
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
        let text = &self.raw[range.clone()];
        let symbol = if text.is_empty() {
            Value::sym("")
        } else {
            read(text).ok()?
        };
        let with = |sub: &str| {
            completion_form(&format!(
                "({} {} {}",
                &self.raw[e.body.start..range.start],
                sub,
                &self.raw[range.end..e.body.end]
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
        Some(Context {
            form,
            index: index?,
            range,
        })
    }
}

// Completion reads partial source. Missing map values become () only in the helper's input.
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

fn rendered_text(mut parts: Vec<String>) -> String {
    match parts.len() {
        0 => "\"\"".into(),
        1 => parts.pop().unwrap(),
        _ => format!("(string-append {})", parts.join(" ")),
    }
}

// Clave owns name lookup and shadowing inside the wrapper. Keep data containing the name
// inert so quoting it does not accidentally move an ordinary top-level let into a local frame.
fn uses_model_command(form: &Value, quoted: usize) -> bool {
    match form {
        Value::Symbol(name) => quoted == 0 && name == "set-model",
        Value::List(items) => match items.front() {
            Some(Value::Symbol(head)) if head == "quote" && quoted == 0 => false,
            Some(Value::Symbol(head)) if head == "quasiquote" => items
                .iter()
                .skip(1)
                .any(|v| uses_model_command(v, quoted + 1)),
            Some(Value::Symbol(head))
                if quoted > 0 && matches!(head.as_str(), "unquote" | "unquote-splicing") =>
            {
                items
                    .iter()
                    .skip(1)
                    .any(|v| uses_model_command(v, quoted - 1))
            }
            _ => items.iter().any(|v| uses_model_command(v, quoted)),
        },
        Value::Map(entries) if quoted > 0 => entries
            .iter()
            .any(|(k, v)| uses_model_command(k, quoted) || uses_model_command(v, quoted)),
        _ => false,
    }
}

fn contains(v: &Value, needle: &Value) -> bool {
    match v {
        Value::List(xs) => xs.iter().any(|x| contains(x, needle)),
        Value::Map(xs) => xs
            .iter()
            .any(|(k, v)| contains(k, needle) || contains(v, needle)),
        _ => v == needle,
    }
}

// Replacing a map key by the marker can change its position. Restore key ordering before counting symbols.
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
                .iter()
                .map(|(k, v)| {
                    (
                        locate(k, marker, replacement),
                        locate(v, marker, replacement),
                    )
                })
                .collect();
            pairs.sort_by(|a, b| a.0.0.cmp(&b.0.0));
            Value::Map(
                pairs
                    .into_iter()
                    .map(|(k, v)| (merge(k), merge(v)))
                    .collect(),
            )
        }
        Value::Symbol(_) => return (v.clone(), 1, None),
        _ => v.clone(),
    };
    (restored, count, index)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    // r[verify tui.inline-editor]
    fn doubled_edges_collapse_with_nested_and_quoted_delimiters() {
        let s = "é ((list (fn () \"))\") |))| ; ))\n 1))!";
        let layout = Layout::parse(s);
        assert_eq!(layout.display(), "é (list (fn () \"))\") |))| ; ))\n 1)!");
        for (i, _) in layout
            .display()
            .char_indices()
            .chain(std::iter::once((layout.display().len(), ' ')))
        {
            assert_eq!(layout.display_cursor(layout.raw_cursor(i)), i);
        }
        assert!(!layout.in_sexp(s.len()));
        assert!(layout.in_sexp(s.find("fn").unwrap()));
        let end = layout.display().find('\n').unwrap();
        let line = layout.line(0..end);
        assert_eq!(line.to_string(), layout.display()[..end]);
        assert!(
            line.spans
                .iter()
                .any(|s| s.content == "\"))\"" && s.style.fg == Some(Color::Green))
        );
    }
    #[test]
    // r[verify tui.inline-completion]
    fn cursor_index_matches_quoted_and_sorted_form_data() {
        let s = "((list '(a x) {z foo a bar} (skill ";
        let c = Layout::parse(s).completion(s.len()).unwrap();
        assert_eq!(
            print(&c.form),
            "(list (quote (a x)) {a bar z foo} (skill ||))"
        );
        assert_eq!(c.index, 9);
        assert!(c.range.is_empty());
        let at = s.find("foo").unwrap();
        let c = Layout::parse(s).completion(at + 1).unwrap();
        assert_eq!(c.index, 7);
        assert_eq!(&s[c.range], "foo");
        let at = s.find("z foo").unwrap();
        assert_eq!(Layout::parse(s).completion(at).unwrap().index, 6);
        assert!(
            Layout::parse("hello ((list \"x\")")
                .completion(14)
                .is_none()
        );
    }
    #[test]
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
            let c = Layout::parse(s).completion(cursor).unwrap();
            assert_eq!(print(&c.form), form);
            assert_eq!(c.index, index);
        }
        assert!(Layout::parse("((list {cla}))").submit("m").is_err());
    }

    #[test]
    fn completion_after_literal_or_comment_needs_a_token_boundary() {
        for s in ["((f 42", "((f \"text\"", "((f ; note"] {
            assert!(Layout::parse(s).completion(s.len()).is_none(), "{s}");
            let separated = format!("{s}\n");
            assert!(
                Layout::parse(&separated)
                    .completion(separated.len())
                    .is_some(),
                "{separated}"
            );
        }
    }
    #[test]
    // r[verify tui.inline-submit]
    fn submitting_expands_left_to_right_and_retains_prose_verbatim() {
        futures::executor::block_on(async {
            let env = clave_core::eval::run(clave_core::Scope::initial(), clave_core::PRELUDE)
                .await
                .unwrap()
                .0;
            let env = clave_core::eval::run(env, "(let mind/send (fn (id text) (list id text)))")
                .await
                .unwrap()
                .0;
            let src = Layout::parse("π ((cond ((let n 7) \"raw\"))) / ((list n 2))!")
                .submit("m\"")
                .unwrap();
            let (_, v) = clave_core::eval::run(env, &src).await.unwrap();
            assert_eq!(
                v,
                Value::list([
                    Value::String("m\"".into()),
                    Value::String("π raw / (7 2)!".into())
                ])
            );
            assert!(Layout::parse("unfinished ((list 1)").submit("m").is_err());
        })
    }
}
