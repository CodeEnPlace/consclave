//! The draft line and its editing.
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

// r[impl tui.composer]
/// A draft and the cursor inside it, measured in bytes at a character boundary.
#[derive(Debug, Default, PartialEq)]
pub struct Draft {
    pub text: String,
    pub cursor: usize,
}

// r[impl tui.composer]
/// What a key did to the draft.
pub enum Edit {
    Changed,
    Submit,
    Ignored,
}

// r[impl tui.multiline]
pub(super) struct DraftLines<'a> {
    pub rows: Vec<&'a str>,
    pub cursor_row: usize,
    pub cursor_column: u16,
}

// r[impl tui.multiline]
impl DraftLines<'_> {
    // r[impl tui.multiline]
    pub fn height(&self, available: u16) -> u16 {
        (self.rows.len().saturating_add(2)).min(usize::from(available)) as u16
    }
}

// r[impl tui.composer]
impl Draft {
    // r[impl tui.multiline]
    pub(super) fn lines(&self, inner_width: u16) -> DraftLines<'_> {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        let width = usize::from(inner_width.max(1));
        let mut rows = Vec::new();
        let mut start = 0;
        let mut column = 0;
        let mut cursor = (0, 0);
        for (i, g) in self.text.grapheme_indices(true) {
            let cells = g.width();
            if g != "\n" && column > 0 && column + cells > width {
                rows.push(&self.text[start..i]);
                start = i;
                column = 0;
            }
            if (i..i + g.len()).contains(&self.cursor) {
                cursor = (rows.len(), column.min(width - 1) as u16);
            }
            if g == "\n" {
                rows.push(&self.text[start..i]);
                start = i + 1;
                column = 0;
            } else {
                column += cells;
            }
        }
        rows.push(&self.text[start..]);
        if self.cursor == self.text.len() {
            if column >= width {
                rows.push("");
                column = 0;
            }
            cursor = (rows.len() - 1, column as u16);
        }
        DraftLines {
            rows,
            cursor_row: cursor.0,
            cursor_column: cursor.1,
        }
    }

    // r[impl tui.multiline]
    pub(super) fn paste(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = super::style::sanitize(&text);
        self.text.insert_str(self.cursor, &text);
        self.cursor += text.len();
    }

    // r[impl tui.composer]
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// r[tui.composer]: ordinary editing, plus the conventional line and word movement.
    // r[impl tui.composer]
    // r[impl tui.word-edit]
    pub fn key(&mut self, key: KeyEvent) -> Edit {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter if alt || key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.text.insert(self.cursor, '\n');
                self.cursor += 1;
            }
            KeyCode::Enter => return Edit::Submit,
            KeyCode::Char('a') if control => self.cursor = 0,
            KeyCode::Char('e') if control => self.cursor = self.text.len(),
            KeyCode::Left | KeyCode::Char('b') if alt => self.cursor = self.word_left(),
            KeyCode::Right | KeyCode::Char('f') if alt => self.cursor = self.word_right(),
            KeyCode::Up if alt => self.cursor = 0,
            KeyCode::Down if alt => self.cursor = self.text.len(),
            KeyCode::Backspace if alt => {
                let start = self.word_left();
                self.text.replace_range(start..self.cursor, "");
                self.cursor = start;
            }
            KeyCode::Char(c) if !control => {
                self.text.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            KeyCode::Backspace => {
                let Some(previous) = self.left() else {
                    return Edit::Ignored;
                };
                self.text.replace_range(previous..self.cursor, "");
                self.cursor = previous;
            }
            KeyCode::Delete => {
                let Some(next) = self.right() else {
                    return Edit::Ignored;
                };
                self.text.replace_range(self.cursor..next, "");
            }
            KeyCode::Left => self.cursor = self.left().unwrap_or(0),
            KeyCode::Right => self.cursor = self.right().unwrap_or(self.cursor),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.text.len(),
            _ => return Edit::Ignored,
        }
        Edit::Changed
    }

    // r[impl tui.composer]
    fn left(&self) -> Option<usize> {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(i, _)| i)
    }

    // r[impl tui.composer]
    fn right(&self) -> Option<usize> {
        self.text[self.cursor..]
            .chars()
            .next()
            .map(|c| self.cursor + c.len_utf8())
    }

    // r[impl tui.composer]
    fn word_left(&self) -> usize {
        let head = self.text[..self.cursor].trim_end();
        head.char_indices()
            .rev()
            .find(|(_, c)| c.is_whitespace())
            .map_or(0, |(i, c)| i + c.len_utf8())
    }

    // r[impl tui.composer]
    fn word_right(&self) -> usize {
        let tail = &self.text[self.cursor..];
        let skipped = tail.len() - tail.trim_start().len();
        tail.trim_start()
            .find(char::is_whitespace)
            .map_or(self.text.len(), |i| self.cursor + skipped + i)
    }
}
