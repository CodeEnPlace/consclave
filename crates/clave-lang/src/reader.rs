use crate::{Error, Value};
use im::{OrdMap, Vector};

mod printer;
pub use printer::print;

const MAX_DEPTH: usize = 256;

pub fn read(source: &str) -> Result<Value, Error> {
    let mut reader = Reader {
        rest: source,
        source_len: source.len(),
    };
    let value = reader.form(0)?;
    reader.skip_trivia();
    if !reader.rest.is_empty() {
        return Err(reader.fault("expected exactly one form"));
    }
    Ok(value)
}

struct Reader<'a> {
    rest: &'a str,
    source_len: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.rest = &self.rest[next.len_utf8()..];
        Some(next)
    }

    fn fault(&self, reason: &'static str) -> Error {
        let offset = self.source_len - self.rest.len();
        Error::Syntax { reason, offset }
    }

    fn skip_trivia(&mut self) {
        loop {
            self.rest = self.rest.trim_start();
            if !self.rest.starts_with(';') {
                return;
            }
            self.rest = self
                .rest
                .split_once(['\n', '\r'])
                .map_or("", |(_, rest)| rest);
        }
    }

    fn form(&mut self, depth: usize) -> Result<Value, Error> {
        self.skip_trivia();
        let start = self.rest;
        let first = self.peek().ok_or_else(|| self.fault("expected a form"))?;

        if matches!(first, ')' | '}') {
            return Err(self.fault("unexpected closing delimiter"));
        }
        if depth == MAX_DEPTH && matches!(first, '(' | '{' | '\'' | '`' | ',') {
            return Err(self.fault("reader nesting limit exceeded"));
        }

        self.bump();
        match first {
            '(' => self.list(depth + 1),
            '{' => self.map(depth + 1),
            '"' => Ok(Value::String(self.delimited('"')?)),
            '|' => {
                let name = self.delimited('|')?;
                self.check_symbol(&name)?;
                Ok(Value::Symbol(name))
            }
            '\'' => self.abbreviation("quote", depth + 1),
            '`' => self.abbreviation("quasiquote", depth + 1),
            ',' if self.peek() == Some('@') => {
                self.bump();
                self.abbreviation("unquote-splicing", depth + 1)
            }
            ',' => self.abbreviation("unquote", depth + 1),
            _ => {
                let remaining_atom = self.rest.find(is_separator).unwrap_or(self.rest.len());
                self.rest = &self.rest[remaining_atom..];
                let token = &start[..start.len() - self.rest.len()];
                if let Ok(number) = token.parse::<f64>() {
                    return Ok(Value::num(number));
                }
                if let Some(hex) = token.strip_prefix("#blob:") {
                    if hex.len() != 16 || !hex.bytes().all(|c| c.is_ascii_hexdigit()) {
                        return Err(self.fault("expected a 16-digit blob hash"));
                    }
                    let id = u64::from_str_radix(hex, 16)
                        .map_err(|_| self.fault("invalid blob hash"))?;
                    return Ok(Value::Blob(id.to_be_bytes()));
                }
                self.check_symbol(token)?;
                Ok(Value::sym(token))
            }
        }
    }

    fn list(&mut self, depth: usize) -> Result<Value, Error> {
        let mut items = Vector::new();
        while !self.close(')') {
            items.push_back(self.form(depth)?);
        }
        Ok(Value::List(items))
    }

    fn map(&mut self, depth: usize) -> Result<Value, Error> {
        let mut items = OrdMap::new();
        while !self.close('}') {
            let key = self.form(depth)?;
            let value = self.form(depth)?;
            items.insert(key, value);
        }
        Ok(Value::Map(items.into()))
    }

    fn close(&mut self, end: char) -> bool {
        self.skip_trivia();
        if self.peek() == Some(end) {
            self.bump();
            return true;
        }
        false
    }

    fn abbreviation(&mut self, name: &str, depth: usize) -> Result<Value, Error> {
        Ok(Value::list([Value::sym(name), self.form(depth)?]))
    }

    fn check_symbol(&self, name: &str) -> Result<(), Error> {
        if name.starts_with('\0') {
            return Err(self.fault("symbol name starts with reserved U+0000"));
        }
        Ok(())
    }

    fn delimited(&mut self, delimiter: char) -> Result<String, Error> {
        let mut text = String::new();
        while let Some(c) = self.bump() {
            if c == delimiter {
                return Ok(text);
            }
            if c != '\\' {
                text.push(c);
                continue;
            }
            let escaped = match self.bump() {
                Some(c @ ('\\' | '"' | '|')) => c,
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some('0') => '\0',
                Some('u') => self.unicode_escape()?,
                _ => return Err(self.fault("invalid escape")),
            };
            text.push(escaped);
        }
        Err(self.fault("unterminated string or quoted symbol"))
    }

    fn unicode_escape(&mut self) -> Result<char, Error> {
        let invalid = || self.fault("invalid Unicode escape");
        let (digits, rest) = self
            .rest
            .strip_prefix('{')
            .and_then(|code| code.split_once('}'))
            .ok_or_else(invalid)?;
        if !(1..=6).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(invalid());
        }
        let character = u32::from_str_radix(digits, 16)
            .ok()
            .and_then(char::from_u32)
            .ok_or_else(invalid)?;
        self.rest = rest;
        Ok(character)
    }
}

fn is_separator(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '(' | ')' | '{' | '}' | '"' | '|' | ';' | '\'' | '`' | ','
        )
}
