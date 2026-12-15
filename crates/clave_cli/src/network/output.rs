use std::{
    env,
    io::{self, BufWriter, IsTerminal, Write},
};

// r[impl cli.run-color]
pub(super) fn write_line(stream: impl Write + IsTerminal, text: &str) -> io::Result<()> {
    let color = stream.is_terminal()
        && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && env::var_os("TERM").as_deref() != Some("dumb".as_ref());
    let mut stream = BufWriter::new(stream);
    if color {
        highlight(&mut stream, text)?;
    } else {
        stream.write_all(text.as_bytes())?;
    }
    writeln!(stream)?;
    stream.flush()
}

// Replies already contain printed values. Preserve their exact spelling, including escaped symbol names.
fn highlight(out: &mut impl Write, mut rest: &str) -> io::Result<()> {
    while let Some(first) = rest.chars().next() {
        let (end, color) = match first {
            '(' | ')' | '{' | '}' => (1, 94),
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
                (end, if first == '"' { 32 } else { 36 })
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
                    "error" => 91,
                    "ok" => 92,
                    "true" | "false" => 35,
                    atom if atom.parse::<f64>().is_ok() => 33,
                    _ => 36,
                };
                (end, color)
            }
        };
        let (token, remaining) = rest.split_at(end);
        if color == 0 {
            out.write_all(token.as_bytes())?;
        } else {
            write!(out, "\x1b[{color}m{token}\x1b[0m")?;
        }
        rest = remaining;
    }
    Ok(())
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
                "\x1b[94m{\x1b[0m\x1b[32m\"雪\\\" )\"\x1b[0m   ",
                "\x1b[36m|x\\| 42|\x1b[0m\x1b[94m}\x1b[0m"
            )
        );
    }
}
