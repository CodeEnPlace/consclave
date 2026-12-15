use std::{
    borrow::Cow,
    collections::HashSet,
    env,
    io::{self, BufWriter, IsTerminal, Write},
    sync::LazyLock,
};

// r[impl cli.run-color]
pub(super) fn write_line(stream: impl Write + IsTerminal, text: &str) -> io::Result<()> {
    let terminal = stream.is_terminal();
    let text = if terminal {
        let width =
            terminal_size::terminal_size().map_or(80, |(width, _)| usize::from(width.0).min(120));
        clave_core::format_reply(text, width)
    } else {
        Cow::Borrowed(text)
    };
    let color = terminal
        && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && env::var_os("TERM").as_deref() != Some("dumb".as_ref());
    let mut stream = BufWriter::new(stream);
    if color {
        highlight(&mut stream, &text)?;
    } else {
        stream.write_all(text.as_bytes())?;
    }
    writeln!(stream)?;
    stream.flush()
}

static BUILTINS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    clave_core::builtins::bindings()
        .into_iter()
        .map(|(name, _)| name)
        .collect()
});

// Replies already contain printed values. Preserve their exact spelling, including escaped symbol names.
fn highlight(out: &mut impl Write, mut rest: &str) -> io::Result<()> {
    let mut head = false;
    while let Some(first) = rest.chars().next() {
        let (end, color) = match first {
            '(' | ')' | '{' | '}' => (1, 37),
            '"' | '|' => {
                let mut chars = rest.char_indices().skip(1);
                let mut end = rest.len();
                while let Some((i, c)) = chars.next() {
                    if c == first {
                        end = i + 1;
                        break;
                    }
                    if c == '\\' {
                        chars.next();
                    }
                }
                (
                    end,
                    if first == '"' {
                        33
                    } else if head {
                        32
                    } else {
                        0
                    },
                )
            }
            c if c.is_whitespace() => (
                rest.find(|c: char| !c.is_whitespace())
                    .unwrap_or(rest.len()),
                0,
            ),
            _ => {
                let end = rest
                    .find(|c: char| {
                        c.is_whitespace() || matches!(c, '(' | ')' | '{' | '}' | '"' | '|')
                    })
                    .unwrap_or(rest.len());
                let color = match &rest[..end] {
                    "ok" | "error" if head => 34,
                    "true" | "false" => 34,
                    atom if atom.parse::<f64>().is_ok() => 36,
                    "+" | "-" | "*" | "/" | "=" | "<" | ">" | "<=" | ">=" => 31,
                    "fn" | "macro" if head => 31,
                    "cond" | "if" if head => 34,
                    "let" | "do" | "quote" | "quasiquote" | "unquote" | "unquote-splicing"
                        if head =>
                    {
                        36
                    }
                    atom if head && BUILTINS.contains(atom) => 36,
                    _ if head => 32,
                    _ => 0,
                };
                (end, color)
            }
        };
        let (token, remaining) = rest.split_at(end);
        if first == '"' && token.contains('\\') {
            string_with_escapes(out, token)?;
        } else if color == 0 {
            out.write_all(token.as_bytes())?;
        } else {
            write!(out, "\x1b[{color}m{token}\x1b[0m")?;
        }
        if !first.is_whitespace() {
            head = first == '(';
        }
        rest = remaining;
    }
    Ok(())
}

// Helix assigns string escapes to constant.character.escape, which uses the default foreground.
fn string_with_escapes(out: &mut impl Write, mut token: &str) -> io::Result<()> {
    while let Some((literal, rest)) = token.split_once('\\') {
        write!(out, "\x1b[33m{literal}\x1b[0m\\")?;
        let len = if rest.starts_with("u{") {
            rest.find('}').map_or(rest.len(), |end| end + 1)
        } else {
            rest.chars().next().map_or(0, char::len_utf8)
        };
        let (escape, tail) = rest.split_at(len);
        out.write_all(escape.as_bytes())?;
        token = tail;
    }
    write!(out, "\x1b[33m{token}\x1b[0m")
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify cli.run-color]
    #[test]
    fn preserves_escaped_strings_symbols_and_spacing() {
        let mut out = Vec::new();
        highlight(&mut out, r#"{"雪\" )"   |x\| 42|}"#).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            concat!(
                "\x1b[37m{\x1b[0m\x1b[33m\"雪\x1b[0m\\\"\x1b[33m )\"\x1b[0m   ",
                "|x\\| 42|\x1b[37m}\x1b[0m"
            )
        );
    }
}
