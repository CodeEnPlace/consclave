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

// r[impl tui.composer]
impl Draft {
    // r[impl tui.composer]
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// r[tui.composer]: ordinary editing, plus the conventional line and word movement.
    // r[impl tui.composer]
    pub fn key(&mut self, key: KeyEvent) -> Edit {
        let control = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Enter => return Edit::Submit,
            KeyCode::Char('a') if control => self.cursor = 0,
            KeyCode::Char('e') if control => self.cursor = self.text.len(),
            KeyCode::Char('b') if alt => self.cursor = self.word_left(),
            KeyCode::Char('f') if alt => self.cursor = self.word_right(),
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
