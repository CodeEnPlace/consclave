//! Mind history and human input. History and custom presentations travel on independent read-only subscriptions.
use clave_core::{Value, print};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph},
};
use std::{cell::Cell, collections::HashMap, ops::Range};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) enum Action {
    None,
    Normal,
    Send(String),
    Shortcut(String),
}

fn string_literal(s: &str) -> String {
    print(&Value::String(s.to_owned()))
}

pub(super) fn history_query(mind: &str) -> String {
    // Sampling the selected history before crossing the wire observes nested volatile results
    // and active stream prefixes. The stored source expression remains literal data.
    format!("(peek (first (rest (get minds {}))))", string_literal(mind))
}

// r[impl tui.tool-renderer]
pub(super) fn renders_query(mind: &str) -> String {
    format!(
        "((fn (render) (cond ((clave/is-function render) (map (fn (event) (list (first event) (render event))) (filter (fn (event) (= (get-or event 2 ()) 'tool_call)) {}))) (true ()))) (get-or (clave/bindings) 'clave/human/render-tool-use ()))",
        history_query(mind)
    )
}

pub(super) fn shortcuts_query() -> String {
    "(keys (get-or (clave/bindings) 'clave/human/shortcuts {}))".to_owned()
}

fn word(v: &Value) -> Option<&str> {
    match v.datum() {
        Value::Symbol(s) | Value::String(s) => Some(s),
        _ => None,
    }
}

#[derive(Default)]
struct Draft {
    text: String,
    cursor: usize,
}

impl Draft {
    fn insert(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }
    fn previous(&self) -> usize {
        self.text[..self.cursor]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(n, _)| n)
    }
    fn next(&self) -> usize {
        self.cursor
            + self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(0, str::len)
    }
    fn previous_word(&self) -> usize {
        let mut it = self.text[..self.cursor]
            .grapheme_indices(true)
            .rev()
            .peekable();
        while it.next_if(|(_, s)| s.trim().is_empty()).is_some() {}
        while it.next_if(|(_, s)| !s.trim().is_empty()).is_some() {}
        it.peek().map_or(0, |(i, s)| i + s.len())
    }
    fn next_word(&self) -> usize {
        let mut it = self.text[self.cursor..].grapheme_indices(true).peekable();
        while it.next_if(|(_, s)| s.trim().is_empty()).is_some() {}
        while it.next_if(|(_, s)| !s.trim().is_empty()).is_some() {}
        it.peek().map_or(self.text.len(), |(i, _)| self.cursor + i)
    }
    fn home(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map_or(0, |n| n + 1)
    }
    fn end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map_or(self.text.len(), |n| self.cursor + n)
    }
    fn remove_before(&mut self, to: usize) {
        self.text.replace_range(to..self.cursor, "");
        self.cursor = to;
    }
    fn remove_after(&mut self, to: usize) {
        self.text.replace_range(self.cursor..to, "");
    }
    fn rows(&self, width: usize) -> Vec<Range<usize>> {
        let mut rows = Vec::new();
        let (mut start, mut cells) = (0, 0);
        for (i, g) in self.text.grapheme_indices(true) {
            if g == "\n" {
                rows.push(start..i);
                start = i + 1;
                cells = 0;
                continue;
            }
            let size = g.width();
            if cells > 0 && cells + size > width {
                rows.push(start..i);
                start = i;
                cells = 0;
            }
            cells += size;
        }
        rows.push(start..self.text.len());
        if cells >= width {
            rows.push(self.text.len()..self.text.len());
        }
        rows
    }
    fn row_index(&self, rows: &[Range<usize>]) -> usize {
        rows.partition_point(|r| r.start <= self.cursor)
            .saturating_sub(1)
    }
    fn vertical(&mut self, down: bool, width: usize) {
        let rows = self.rows(width.max(1));
        let index = self.row_index(&rows);
        let next = if down {
            (index + 1).min(rows.len() - 1)
        } else {
            index.saturating_sub(1)
        };
        let x = self.text[rows[index].start..self.cursor].width();
        let target = &rows[next];
        let mut cells = 0;
        self.cursor = target.start;
        for g in self.text[target.clone()].graphemes(true) {
            if cells + g.width() > x {
                break;
            }
            self.cursor += g.len();
            cells += g.width();
        }
    }
    fn edit(&mut self, key: KeyEvent, width: usize) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            Char('a') if ctrl => self.cursor = self.home(),
            Char('e') if ctrl => self.cursor = self.end(),
            Char('u') if ctrl => self.remove_before(self.home()),
            Char('k') if ctrl => self.remove_after(self.end()),
            Char('w') if ctrl => self.remove_before(self.previous_word()),
            Char('b') if alt => self.cursor = self.previous_word(),
            Char('f') if alt => self.cursor = self.next_word(),
            Char('d') if alt => self.remove_after(self.next_word()),
            Char('b') if ctrl => self.cursor = self.previous(),
            Char('f') if ctrl => self.cursor = self.next(),
            Char('d') if ctrl => self.remove_after(self.next()),
            Char('p') if ctrl => self.vertical(false, width),
            Char('n') if ctrl => self.vertical(true, width),
            Home => self.cursor = if ctrl { 0 } else { self.home() },
            End => self.cursor = if ctrl { self.text.len() } else { self.end() },
            Left => {
                self.cursor = if ctrl || alt {
                    self.previous_word()
                } else {
                    self.previous()
                }
            }
            Right => {
                self.cursor = if ctrl || alt {
                    self.next_word()
                } else {
                    self.next()
                }
            }
            Up => self.vertical(false, width),
            Down => self.vertical(true, width),
            Backspace if alt || ctrl => self.remove_before(self.previous_word()),
            Backspace => self.remove_before(self.previous()),
            Delete => self.remove_after(self.next()),
            Char(c) if !ctrl && !alt && !c.is_control() => self.insert(&c.to_string()),
            _ => {}
        }
    }
}

struct Row {
    id: String,
    edge: Color,
    human: bool,
    heading: String,
    body: String,
    tool: bool,
}
impl Row {
    fn message(id: &str, text: &str, human: bool) -> Self {
        Self {
            id: id.to_owned(),
            edge: if human { Color::Magenta } else { Color::Blue },
            human,
            heading: String::new(),
            body: text.to_owned(),
            tool: false,
        }
    }
    fn tool_status(&mut self, status: &str) {
        self.edge = match status {
            "ok" => Color::Green,
            "error" => Color::Red,
            _ => Color::Yellow,
        };
    }
}

#[derive(Default)]
struct Picker {
    filter: String,
    selected: usize,
}

#[derive(Default)]
pub(super) struct Chat {
    rows: Vec<Row>,
    custom: HashMap<String, String>,
    shortcuts: Vec<(String, Value)>,
    picker: Option<Picker>,
    draft: Draft,
    scroll: usize,
    width: Cell<usize>,
    max_scroll: Cell<usize>,
}

impl Chat {
    pub(super) fn set_history(&mut self, value: &Value) {
        self.rows.clear();
        let Value::List(events) = value.datum() else {
            return;
        };
        let mut calls = HashMap::new();
        for event in events.iter() {
            let Value::List(fields) = event.datum() else {
                continue;
            };
            let (Some(id), Some(kind), Some(Value::Map(payload))) = (
                fields.front().and_then(word),
                fields.get(2).and_then(word),
                fields.get(3).map(Value::datum),
            ) else {
                continue;
            };
            let field = |key: &str| payload.get(&Value::sym(key));
            let text = |key: &str| field(key).and_then(word);
            let row = match kind {
                "statement" => match (text("role"), text("text")) {
                    (Some(role @ ("user" | "assistant")), Some(body)) => {
                        Row::message(id, body, role == "user")
                    }
                    _ => continue,
                },
                "thinking" => {
                    let mut row = Row::message(id, text("text").unwrap_or(""), false);
                    row.heading = "Thinking".into();
                    row
                }
                "finish" if text("reason") == Some("provider_error") => {
                    let mut row =
                        Row::message(id, text("detail").unwrap_or("Provider error"), false);
                    row.heading = "Provider error".into();
                    row
                }
                "stream" if text("status") != Some("complete") => {
                    let Some(Value::Map(parts)) = field("parts").map(Value::datum) else {
                        continue;
                    };
                    let pieces: Vec<&str> = parts
                        .iter()
                        .filter_map(|(key, value)| {
                            let Value::List(path) = key.datum() else {
                                return None;
                            };
                            (path.front().and_then(word) == Some("text"))
                                .then(|| word(value))
                                .flatten()
                        })
                        .collect();
                    if pieces.is_empty() {
                        continue;
                    }
                    let mut row = Row::message(id, &pieces.join("\n"), false);
                    if text("status") == Some("interrupted") {
                        row.heading = "Interrupted".into()
                    }
                    row
                }
                "tool_call" => {
                    let status = text("status").unwrap_or("queued");
                    let source = text("source_text")
                        .map(str::to_owned)
                        .or_else(|| field("source").map(print))
                        .unwrap_or_else(|| "clave".into());
                    let mut row = Row::message(id, "", false);
                    row.tool = true;
                    row.tool_status(status);
                    row.heading = format!("{status}  {source}");
                    row.body = field("result").map(print).unwrap_or_default();
                    calls.insert(id.to_owned(), self.rows.len());
                    row
                }
                "tool_result" => {
                    if let Some(index) = text("call_id").and_then(|id| calls.get(id)).copied() {
                        let row: &mut Row = &mut self.rows[index];
                        let status = text("status").unwrap_or("ok");
                        row.tool_status(status);
                        row.heading = format!(
                            "{status}  {}",
                            row.heading.split_once("  ").map_or("clave", |(_, s)| s)
                        );
                        row.body = text("output").unwrap_or("").into();
                    }
                    continue;
                }
                _ => continue,
            };
            self.rows.push(row);
        }
    }

    pub(super) fn set_renders(&mut self, value: &Value) {
        self.custom.clear();
        let Value::List(rows) = value.datum() else {
            return;
        };
        for row in rows.iter() {
            let Value::List(pair) = row.datum() else {
                continue;
            };
            if let (Some(id), Some(Value::String(s))) =
                (pair.front().and_then(word), pair.get(1).map(Value::datum))
            {
                self.custom.insert(id.to_owned(), s.clone());
            }
        }
    }

    pub(super) fn set_shortcuts(&mut self, value: &Value) {
        self.shortcuts.clear();
        if let Value::List(keys) = value.datum() {
            self.shortcuts.extend(
                keys.iter()
                    .filter_map(|k| Some((word(k)?.to_owned(), k.clone()))),
            );
        }
    }
    pub(super) fn scroll(&mut self, lines: i16) {
        self.scroll = self
            .scroll
            .saturating_add_signed(isize::from(lines))
            .min(self.max_scroll.get());
    }
    pub(super) fn open_shortcuts(&mut self) {
        self.picker = Some(Picker::default());
    }
    pub(super) fn mode(&self) -> &'static str {
        if self.picker.is_some() {
            "SHORTCUT"
        } else {
            "INSERT"
        }
    }
    pub(super) fn paste(&mut self, text: &str) {
        if let Some(picker) = self.picker.as_mut() {
            picker
                .filter
                .extend(text.chars().filter(|c| !c.is_control()));
            picker.selected = 0;
        } else {
            self.draft.insert(
                &text
                    .replace("\r\n", "\n")
                    .replace('\t', "    ")
                    .chars()
                    .filter(|c| *c == '\n' || !c.is_control())
                    .collect::<String>(),
            );
        }
    }
    pub(super) fn sent(&mut self) {
        self.draft = Draft::default();
        self.scroll = 0;
    }

    fn matches(&self, query: &str) -> Vec<usize> {
        let needle = query.to_lowercase();
        let mut matches: Vec<_> = self
            .shortcuts
            .iter()
            .enumerate()
            .filter_map(|(i, (name, _))| {
                let name = name.to_lowercase();
                let mut pos = 0;
                let mut first = 0;
                for (n, c) in needle.chars().enumerate() {
                    let offset = name[pos..].find(c)?;
                    pos += offset;
                    if n == 0 {
                        first = pos
                    }
                    pos += c.len_utf8();
                }
                Some((first, pos, i))
            })
            .collect();
        matches.sort_unstable();
        matches.into_iter().map(|(_, _, i)| i).collect()
    }

    // r[impl tui.shortcut-search] r[impl tui.shortcut-actions]
    fn picker_key(&mut self, key: KeyEvent) -> Action {
        let Some(mut picker) = self.picker.take() else {
            return Action::None;
        };
        let matches = self.matches(&picker.filter);
        match key.code {
            KeyCode::Esc => return Action::None,
            KeyCode::Char('/') if picker.filter.is_empty() => {
                self.draft.insert("/");
                return Action::None;
            }
            KeyCode::Enter => {
                if let Some(i) = matches.get(picker.selected.min(matches.len().saturating_sub(1))) {
                    let key = print(&self.shortcuts[*i].1);
                    return Action::Shortcut(format!(
                        "((first (rest (get clave/human/shortcuts '{key}))))"
                    ));
                }
            }
            KeyCode::Up => picker.selected = picker.selected.saturating_sub(1),
            KeyCode::Down => {
                picker.selected = (picker.selected + 1).min(matches.len().saturating_sub(1))
            }
            KeyCode::Backspace => {
                let end = picker
                    .filter
                    .grapheme_indices(true)
                    .next_back()
                    .map_or(0, |(n, _)| n);
                picker.filter.truncate(end);
                picker.selected = 0
            }
            KeyCode::Char(c)
                if !c.is_control()
                    && !key
                        .modifiers
                        .intersects(KeyModifiers::ALT | KeyModifiers::CONTROL) =>
            {
                picker.filter.push(c);
                picker.selected = 0
            }
            _ => {}
        }
        self.picker = Some(picker);
        Action::None
    }

    pub(super) fn shortcut_result(&mut self, value: &Value) -> Result<(), String> {
        let Value::Map(action) = value.datum() else {
            return Err(format!(
                "Shortcut expected an action map, received {}",
                print(value)
            ));
        };
        if let Some(v) = action.get(&Value::sym("replace")) {
            let Value::String(text) = v.datum() else {
                return Err("Shortcut replacement must be a string".into());
            };
            self.draft = Draft::default();
            self.paste(text);
        } else if !action.is_empty() {
            return Err("Unknown shortcut action".into());
        }
        Ok(())
    }

    // r[impl tui.composer]
    pub(super) fn key(&mut self, key: KeyEvent, mind_id: &str) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        match key.code {
            KeyCode::Esc => Action::Normal,
            KeyCode::Enter if !mind_id.is_empty() && !self.draft.text.is_empty() => {
                Action::Send(format!(
                    "(mind/send {} {})",
                    string_literal(mind_id),
                    string_literal(&self.draft.text)
                ))
            }
            KeyCode::Char('/')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                    && self.draft.text[..self.draft.cursor]
                        .chars()
                        .next_back()
                        .is_none_or(char::is_whitespace) =>
            {
                self.open_shortcuts();
                Action::None
            }
            _ => {
                self.draft.edit(key, self.width.get().max(1));
                Action::None
            }
        }
    }

    // r[impl tui.messages] r[impl tui.tool-use] r[impl tui.composer]
    pub(super) fn draw(&self, frame: &mut Frame, area: Rect, editing: bool) {
        if area.width < 3 || area.height == 0 {
            return;
        }
        let width = usize::from(area.width.saturating_sub(2)).max(1);
        self.width.set(width);
        let draft_lines = self.draft.rows(width);
        let input_height = (draft_lines.len().min(4) as u16 + 2).min(area.height);
        let input = Rect::new(
            area.x,
            area.bottom() - input_height,
            area.width,
            input_height,
        );
        let inner = input.inner(ratatui::layout::Margin::new(1, 1));
        frame.render_widget(
            Block::default()
                .title(" Message ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(if editing {
                    Color::Magenta
                } else {
                    Color::DarkGray
                })),
            input,
        );
        let cursor_line = self.draft.row_index(&draft_lines);
        let start_line = (cursor_line + 1).saturating_sub(usize::from(inner.height));
        for (dy, line) in draft_lines
            .iter()
            .skip(start_line)
            .take(usize::from(inner.height))
            .enumerate()
        {
            frame.render_widget(
                Paragraph::new(&self.draft.text[line.clone()]),
                Rect::new(inner.x, inner.y + dy as u16, inner.width, 1),
            );
        }
        if editing && self.picker.is_none() && inner.width > 0 && inner.height > 0 {
            let x = self.draft.text[draft_lines[cursor_line].start..self.draft.cursor]
                .width()
                .min(usize::from(inner.width - 1));
            frame.set_cursor_position((
                inner.x + x as u16,
                inner.y + (cursor_line - start_line) as u16,
            ));
        }
        let history = Rect::new(area.x, area.y, area.width, input.y - area.y);
        self.draw_history(frame, history);
        if let Some(picker) = &self.picker {
            self.draw_picker(frame, history, picker);
        }
    }

    fn draw_history(&self, frame: &mut Frame, area: Rect) {
        let height = usize::from(area.height);
        if height == 0 {
            return;
        }
        let mut lines = Vec::new();
        let width = usize::from(area.width.saturating_sub(2)).max(1);
        for row in &self.rows {
            let mut body = StyledText::default();
            if !row.heading.is_empty() {
                body.style = Style::default().fg(row.edge);
                body.append(&row.heading, false);
            }
            let custom = row.tool.then(|| self.custom.get(&row.id)).flatten();
            let text = custom.map_or(row.body.as_str(), String::as_str);
            if !text.is_empty() {
                if !row.heading.is_empty() {
                    body.newline();
                }
                body.style = Style::default();
                body.append(text, custom.is_some());
            }
            lines.extend(
                body.wrap(width)
                    .into_iter()
                    .map(|l| Some((row.human, row.edge, l))),
            );
            lines.push(None);
        }
        lines.pop();
        let maximum = lines.len().saturating_sub(height);
        self.max_scroll.set(maximum);
        let start = maximum.saturating_sub(self.scroll);
        for (dy, line) in lines.into_iter().skip(start).take(height).enumerate() {
            let Some((human, edge, line)) = line else {
                continue;
            };
            let y = area.y + dy as u16;
            let (border, x, align) = if human {
                (area.right() - 1, area.x, Alignment::Right)
            } else {
                (area.x, area.x + 2, Alignment::Left)
            };
            frame.render_widget(
                Paragraph::new("│").style(Style::default().fg(edge)),
                Rect::new(border, y, 1, 1),
            );
            frame.render_widget(
                Paragraph::new(line).alignment(align),
                Rect::new(x, y, area.width - 2, 1),
            );
        }
        if self.rows.is_empty() {
            frame.render_widget(
                Paragraph::new("No messages yet").style(Style::default().fg(Color::DarkGray)),
                area,
            );
        }
    }

    fn draw_picker(&self, frame: &mut Frame, area: Rect, picker: &Picker) {
        let matches = self.matches(&picker.filter);
        let height = (matches.len().clamp(1, 6) as u16 + 3).min(area.height);
        if height < 3 {
            return;
        }
        let popup = Rect::new(area.x, area.bottom() - height, area.width, height);
        frame.render_widget(Clear, popup);
        let block = Block::bordered().title(" Shortcuts ");
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        frame.render_widget(
            Paragraph::new(format!("/{}", picker.filter)),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
        let selected = picker.selected.min(matches.len().saturating_sub(1));
        let capacity = usize::from(inner.height.saturating_sub(1));
        let offset = (selected + 1).saturating_sub(capacity);
        if matches.is_empty() && capacity > 0 {
            let message = if self.shortcuts.is_empty() {
                "No shortcuts configured"
            } else {
                "No matches"
            };
            frame.render_widget(
                Paragraph::new(message).style(Style::default().fg(Color::DarkGray)),
                Rect::new(inner.x, inner.y + 1, inner.width, 1),
            );
        }
        for (dy, index) in matches.iter().skip(offset).take(capacity).enumerate() {
            let key = &self.shortcuts[*index].0;
            let selected = dy + offset == selected;
            let mut content = StyledText::default();
            content.append(key, false);
            let label = content
                .lines
                .first()
                .map_or_else(String::new, Line::to_string);
            let text = format!("{} {label}", if selected { "›" } else { " " });
            let style = if selected {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(text).style(style),
                Rect::new(inner.x, inner.y + dy as u16 + 1, inner.width, 1),
            );
        }
        if inner.width > 0 {
            frame.set_cursor_position((
                inner.x + (picker.filter.width() + 1).min(usize::from(inner.width - 1)) as u16,
                inner.y,
            ));
        }
    }
}

// Terminal data is interpreted into spans. Only SGR attributes and the sixteen named colours
// become styles; OSC, string controls, cursor movements and palette changes never reach stdout.
#[derive(Default)]
struct StyledText {
    lines: Vec<Line<'static>>,
    style: Style,
    sgr: bool,
}

impl StyledText {
    fn append(&mut self, text: &str, sgr: bool) {
        self.sgr = sgr;
        vte::Parser::new().advance(self, text.as_bytes());
    }
    fn newline(&mut self) {
        if self.lines.is_empty() {
            self.lines.push(Line::default());
        }
        self.lines.push(Line::default());
    }
    fn wrap(self, width: usize) -> Vec<Line<'static>> {
        let mut out = vec![];
        for line in self.lines {
            let mut row = Line::default();
            let mut used = 0;
            for span in line.spans {
                let mut run = String::new();
                for grapheme in span.content.graphemes(true) {
                    let w = grapheme.width();
                    if used > 0 && used + w > width {
                        if !run.is_empty() {
                            row.push_span(Span::styled(std::mem::take(&mut run), span.style));
                        }
                        out.push(std::mem::take(&mut row));
                        used = 0;
                    }
                    run.push_str(grapheme);
                    used += w;
                }
                if !run.is_empty() {
                    row.push_span(Span::styled(run, span.style));
                }
            }
            out.push(row);
        }
        if out.is_empty() {
            out.push(Line::default());
        }
        out
    }
}

const PALETTE: [Color; 16] = [
    Color::Black,
    Color::Red,
    Color::Green,
    Color::Yellow,
    Color::Blue,
    Color::Magenta,
    Color::Cyan,
    Color::Gray,
    Color::DarkGray,
    Color::LightRed,
    Color::LightGreen,
    Color::LightYellow,
    Color::LightBlue,
    Color::LightMagenta,
    Color::LightCyan,
    Color::White,
];
impl vte::Perform for StyledText {
    fn print(&mut self, c: char) {
        if c.is_control() {
            return;
        }
        if self.lines.is_empty() {
            self.lines.push(Line::default());
        }
        let line = self.lines.last_mut().unwrap();
        if let Some(last) = line.spans.last_mut()
            && last.style == self.style
        {
            last.content.to_mut().push(c);
        } else {
            line.push_span(Span::styled(c.to_string(), self.style));
        }
    }
    fn execute(&mut self, byte: u8) {
        match byte {
            b'\n' => self.newline(),
            b'\t' => {
                for _ in 0..4 {
                    self.print(' ');
                }
            }
            _ => {}
        }
    }
    fn csi_dispatch(
        &mut self,
        params: &vte::Params,
        intermediates: &[u8],
        ignore: bool,
        action: char,
    ) {
        if !self.sgr || action != 'm' || !intermediates.is_empty() || ignore {
            return;
        }
        let mut it = params.iter();
        while let Some(param) = it.next() {
            let [code] = param else { continue };
            self.style = match *code {
                0 => Style::default(),
                1 => self.style.add_modifier(Modifier::BOLD),
                2 => self.style.add_modifier(Modifier::DIM),
                3 => self.style.add_modifier(Modifier::ITALIC),
                4 => self.style.add_modifier(Modifier::UNDERLINED),
                7 => self.style.add_modifier(Modifier::REVERSED),
                9 => self.style.add_modifier(Modifier::CROSSED_OUT),
                22 => self.style.remove_modifier(Modifier::BOLD | Modifier::DIM),
                23 => self.style.remove_modifier(Modifier::ITALIC),
                24 => self.style.remove_modifier(Modifier::UNDERLINED),
                27 => self.style.remove_modifier(Modifier::REVERSED),
                29 => self.style.remove_modifier(Modifier::CROSSED_OUT),
                30..=37 => self.style.fg(PALETTE[usize::from(code - 30)]),
                40..=47 => self.style.bg(PALETTE[usize::from(code - 40)]),
                90..=97 => self.style.fg(PALETTE[usize::from(code - 90 + 8)]),
                100..=107 => self.style.bg(PALETTE[usize::from(code - 100 + 8)]),
                39 => self.style.fg(Color::Reset),
                49 => self.style.bg(Color::Reset),
                38 | 48 | 58 => {
                    match it.next() {
                        Some([2]) => {
                            it.nth(2);
                        }
                        Some([5]) => {
                            it.next();
                        }
                        _ => {}
                    }
                    self.style
                }
                _ => self.style,
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn transcript_edges_status_and_rendered_ansi_are_visible() {
        let mut chat = Chat::default();
        chat.set_history(
            &clave_core::read(
                r#"(("a" "" statement {role assistant text "hello"})
            ("b" "" statement {role user text "yes"})
            ("c" "" tool_call {source_text "(+ 1 1)" status ok result 2}))"#,
            )
            .unwrap(),
        );
        chat.set_renders(&Value::list([Value::list([
            Value::String("c".into()),
            Value::String("\x1b[91mred\x1b[0m\x1b]52;c;xxx\x07".into()),
        ])]));
        let mut term = Terminal::new(TestBackend::new(48, 18)).unwrap();
        term.draw(|frame| chat.draw(frame, frame.area(), false))
            .unwrap();
        let buf = term.backend().buffer();
        assert!(
            buf.content
                .iter()
                .any(|c| c.symbol() == "│" && c.fg == Color::Blue)
        );
        assert!(
            buf.content
                .iter()
                .any(|c| c.symbol() == "│" && c.fg == Color::Magenta)
        );
        assert!(
            buf.content
                .iter()
                .any(|c| c.symbol() == "│" && c.fg == Color::Green)
        );
        assert!(
            buf.content
                .iter()
                .any(|c| c.symbol() == "r" && c.fg == Color::LightRed)
        );
        assert!(!buf.content.iter().any(|c| c.symbol().contains('\x1b')));
    }

    #[test]
    fn composing_edits_graphemes_and_only_selecting_executes_a_shortcut() {
        let mut chat = Chat::default();
        chat.paste("e\u{301}猫");
        chat.key(key(KeyCode::Left), "id");
        chat.key(key(KeyCode::Backspace), "id");
        assert_eq!(chat.draft.text, "猫");
        chat.key(key(KeyCode::End), "id");
        chat.paste(" ");
        chat.set_shortcuts(&Value::list([
            Value::sym("skill"),
            Value::String("show".into()),
        ]));
        chat.key(key(KeyCode::Char('/')), "id");
        chat.key(key(KeyCode::Char('k')), "id");
        assert_eq!(chat.mode(), "SHORTCUT");
        assert!(
            matches!(chat.key(key(KeyCode::Enter),"id"),Action::Shortcut(source) if source.contains("'skill"))
        );
        chat.shortcut_result(&clave_core::read(r#"{replace "draft\ntext"}"#).unwrap())
            .unwrap();
        assert!(
            matches!(chat.key(key(KeyCode::Enter),"id"),Action::Send(s) if s==r#"(mind/send "id" "draft\ntext")"#)
        );
    }

    #[test]
    fn renderer_runs_on_readonly_samples_in_the_real_evaluator() {
        futures::executor::block_on(async {
            let scope = clave_core::eval::run(clave_core::Scope::initial(), clave_core::PRELUDE)
                .await
                .unwrap()
                .0;
            let scope=clave_core::eval::run(scope,r#"(let minds '{"abc" (("c" "" tool_call {source (+ 1 1) status ok result 2}))} clave/human/render-tool-use (fn (event) "two"))"#).await.unwrap().0;
            let raw = clave_core::eval::query(
                scope.clone(),
                clave_core::read(&history_query("abc")).unwrap(),
            )
            .await
            .unwrap();
            assert!(print(&raw).contains("tool_call"));
            let rendered =
                clave_core::eval::query(scope, clave_core::read(&renders_query("abc")).unwrap())
                    .await
                    .unwrap();
            assert_eq!(print(&rendered), r#"(("c" "two"))"#);
        });
    }

    #[test]
    fn shortcut_names_are_data_and_dispatch_via_configured_callable() {
        futures::executor::block_on(async {
            let scope = clave_core::eval::run(clave_core::Scope::initial(), clave_core::PRELUDE)
                .await
                .unwrap()
                .0;
            let scope=clave_core::eval::run(scope,r#"(let clave/human/shortcuts (set {} "skill ) quote" (fn () '{replace "language reference"})))"#).await.unwrap().0;
            let keys = clave_core::eval::query(
                scope.clone(),
                clave_core::read(&shortcuts_query()).unwrap(),
            )
            .await
            .unwrap();
            let mut chat = Chat::default();
            chat.set_shortcuts(&keys);
            chat.open_shortcuts();
            let Action::Shortcut(source) = chat.key(key(KeyCode::Enter), "id") else {
                panic!("selected shortcut")
            };
            let (_, action) = clave_core::eval::run(scope, &source).await.unwrap();
            chat.shortcut_result(&action).unwrap();
            assert_eq!(chat.draft.text, "language reference");
        });
    }

    #[test]
    fn raw_history_peeks_nested_results_without_awaiting_their_publisher() {
        futures::executor::block_on(async {
            let scope = clave_core::eval::run(clave_core::Scope::initial(), clave_core::PRELUDE)
                .await
                .unwrap()
                .0;
            let publisher = clave_core::eval::Publisher::new(Value::String("out".into()));
            let payload = Value::Map(
                [
                    (Value::sym("status"), Value::sym("running")),
                    (Value::sym("result"), publisher.value()),
                ]
                .into_iter()
                .collect(),
            );
            let event = Value::list([
                Value::String("tool".into()),
                Value::String(String::new()),
                Value::sym("tool_call"),
                payload,
            ]);
            let minds = Value::Map(
                [(Value::String("m".into()), Value::list([event]))]
                    .into_iter()
                    .collect(),
            );
            let scope = scope.with_binding("minds", minds).unwrap();
            let source = clave_core::read(&history_query("m")).unwrap();
            let mut chat = Chat::default();
            for prefix in ["out", "output"] {
                publisher.publish(Value::String(prefix.into()));
                chat.set_history(
                    &clave_core::eval::query(scope.clone(), source.clone())
                        .await
                        .unwrap(),
                );
                assert_eq!(chat.rows.len(), 1);
                assert_eq!(chat.rows[0].edge, Color::Yellow);
                assert_eq!(chat.rows[0].body, format!("\"{prefix}\""));
            }
        });
    }
}
