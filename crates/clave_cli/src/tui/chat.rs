//! Mind history and human input. History and custom presentations travel on independent read-only subscriptions.
use super::inline::Layout;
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
    Error(String),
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
    fn displayed(&self, layout: &Layout<'_>) -> Self {
        Self {
            text: layout.display(),
            cursor: layout.display_cursor(self.cursor),
        }
    }

    fn edit(&mut self, key: KeyEvent, width: usize) {
        use KeyCode::*;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let layout = Layout::parse(&self.text);
        let mut visible = self.displayed(&layout);
        let erase = matches!(key.code, Backspace | Delete)
            || (ctrl && matches!(key.code, Char('u' | 'k' | 'w' | 'd')))
            || (alt && key.code == Char('d'));
        let destination = match key.code {
            Char('a' | 'u') if ctrl => visible.home(),
            Char('e' | 'k') if ctrl => visible.end(),
            Char('w') if ctrl => visible.previous_word(),
            Char('b') if alt => visible.previous_word(),
            Char('f' | 'd') if alt => visible.next_word(),
            Char('b') if ctrl => visible.previous(),
            Char('f' | 'd') if ctrl => visible.next(),
            Home => {
                if ctrl {
                    0
                } else {
                    visible.home()
                }
            }
            End => {
                if ctrl {
                    visible.text.len()
                } else {
                    visible.end()
                }
            }
            Left | Backspace if ctrl || alt => visible.previous_word(),
            Right if ctrl || alt => visible.next_word(),
            Left | Backspace => visible.previous(),
            Right | Delete => visible.next(),
            Up | Down | Char('p' | 'n') if ctrl || matches!(key.code, Up | Down) => {
                visible.vertical(matches!(key.code, Down | Char('n')), width);
                visible.cursor
            }
            Char(c) if !ctrl && !alt && !c.is_control() => {
                self.insert(&c.to_string());
                return;
            }
            _ => return,
        };
        let dest = layout.raw_cursor(destination);
        if erase {
            let start = self.cursor.min(dest);
            self.text.replace_range(start..self.cursor.max(dest), "");
            self.cursor = start;
        } else {
            self.cursor = dest;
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

struct Candidate {
    text: String,
    description: String,
}

impl Candidate {
    fn parse(value: &Value) -> Option<Self> {
        let (text, description) = match value.datum() {
            Value::List(parts) if (1..=2).contains(&parts.len()) => {
                let Value::Symbol(_) = parts[0].datum() else {
                    return None;
                };
                let description = match parts.get(1).map(Value::datum) {
                    Some(Value::String(s)) => super::clean(s),
                    None => String::new(),
                    _ => return None,
                };
                (print(&parts[0]), description)
            }
            // Existing custom helpers can still return bare candidates.
            Value::Symbol(_) => (print(value), String::new()),
            Value::String(s) => (s.clone(), String::new()),
            _ => return None,
        };
        (!text.is_empty() && !text.chars().any(char::is_control))
            .then_some(Self { text, description })
    }
}

#[derive(Default)]
pub(super) struct Chat {
    rows: Vec<Row>,
    custom: HashMap<String, String>,
    completions: Option<Vec<Candidate>>,
    selected: Option<usize>,
    cycle_offset: isize,
    dismissed: bool,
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
        let mut model_config = (None, None, None);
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
                // r[impl tui.model-command]
                // r[impl tui.model-command]
                "configure" => {
                    let initial = model_config == (None, None, None);
                    model_config = (
                        text("provider").or(model_config.0),
                        text("model").or(model_config.1),
                        text("thinking_level").or(model_config.2),
                    );
                    let (Some(provider), Some(model), Some(level)) = model_config else {
                        continue;
                    };
                    let label = if initial { "Model" } else { "Model changed to" };
                    let mut row = Row::message(
                        id,
                        &format!("{label} {provider} / {model} · thinking {level}"),
                        false,
                    );
                    if let Some(parent) = text("parent_id") {
                        row.heading = format!("Child of {parent}");
                    }
                    row.edge = Color::Cyan;
                    row
                }
                // r[impl minds.child]
                // r[impl tui.child-history]
                "child_spawn" => {
                    let (Some(child), Some(p), Some(m), Some(l)) = (
                        text("child"),
                        text("provider"),
                        text("model"),
                        text("thinking_level"),
                    ) else {
                        continue;
                    };
                    let mut row = Row::message(
                        id,
                        &format!("Spawned child {child} · {p} / {m} · thinking {l}"),
                        false,
                    );
                    row.edge = Color::Cyan;
                    row
                }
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

    pub(super) fn completion_query(&self) -> Option<String> {
        if self.dismissed {
            return None;
        }
        let ctx = Layout::parse(&self.draft.text).completion(self.draft.cursor)?;
        Some(format!(
            "(clave/human/inline-sexp-helper-completions (quote {}) {})",
            print(&ctx.form),
            ctx.index
        ))
    }

    pub(super) fn set_completions(&mut self, value: &Value) {
        if self.dismissed {
            return;
        };
        let items = match value.datum() {
            Value::List(xs) => xs.iter().filter_map(Candidate::parse).collect::<Vec<_>>(),
            _ => vec![],
        };
        let previous = self
            .selected
            .and_then(|i| self.completions.as_ref()?.get(i));
        self.selected = if items.is_empty() {
            None
        } else {
            let index = previous
                .and_then(|p| items.iter().position(|item| item.text == p.text))
                .unwrap_or(0);
            Some((index as isize + self.cycle_offset).rem_euclid(items.len() as isize) as usize)
        };
        self.cycle_offset = 0;
        self.completions = Some(items);
    }

    pub(super) fn scroll(&mut self, lines: i16) {
        self.scroll = self
            .scroll
            .saturating_add_signed(isize::from(lines))
            .min(self.max_scroll.get());
    }
    pub(super) fn mode(&self) -> &'static str {
        if self.selected.is_some() {
            "COMPLETE"
        } else if Layout::parse(&self.draft.text).in_sexp(self.draft.cursor) {
            "SEXP"
        } else {
            "INSERT"
        }
    }
    pub(super) fn paste(&mut self, text: &str) {
        let before = self.completion_query();
        self.draft.insert(
            &text
                .replace("\r\n", "\n")
                .replace('\t', "    ")
                .chars()
                .filter(|c| *c == '\n' || !c.is_control())
                .collect::<String>(),
        );
        self.dismissed = false;
        if before != self.completion_query() {
            self.reset_completions();
        }
    }
    pub(super) fn sent(&mut self) {
        self.draft = Draft::default();
        self.reset_completions();
        self.scroll = 0;
    }
    fn reset_completions(&mut self) {
        self.dismissed = false;
        self.completions = None;
        self.selected = None;
        self.cycle_offset = 0;
    }
    fn replace(&mut self, range: Range<usize>, text: &str) {
        self.reset_completions();
        self.dismissed = true;
        self.draft.cursor = range.start + text.len();
        self.draft.text.replace_range(range, text);
    }

    // r[impl tui.inline-completion]
    fn tab(&mut self, backwards: bool) {
        self.dismissed = false;
        if self.completion_query().is_none() {
            return;
        }
        let step = if backwards { -1 } else { 1 };
        if let (Some(i), Some(items)) = (self.selected, &self.completions) {
            self.selected = Some((i as isize + step).rem_euclid(items.len() as isize) as usize);
        } else if self.completions.is_none() {
            self.cycle_offset = self.cycle_offset.saturating_add(step);
        }
    }

    // r[impl tui.composer]
    pub(super) fn key(&mut self, key: KeyEvent, mind_id: &str) -> Action {
        if key.kind == KeyEventKind::Release {
            return Action::None;
        }
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.tab(
                    key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT),
                );
                Action::None
            }
            KeyCode::Up | KeyCode::Down if self.selected.is_some() => {
                self.tab(key.code == KeyCode::Up);
                Action::None
            }
            KeyCode::Esc
                if self.selected.is_some()
                    || (self.completions.is_none() && self.completion_query().is_some()) =>
            {
                self.reset_completions();
                self.dismissed = true;
                Action::None
            }
            KeyCode::Esc => Action::Normal,
            KeyCode::Enter if self.completions.is_none() && self.completion_query().is_some() => {
                Action::None
            }
            KeyCode::Enter if self.selected.is_some() => {
                if let Some(i) = self.selected.take()
                    && let Some(items) = &self.completions
                    && let Some(text) = items.get(i).map(|c| c.text.clone())
                    && let Some(ctx) = Layout::parse(&self.draft.text).completion(self.draft.cursor)
                {
                    self.replace(ctx.range, &text);
                }
                Action::None
            }
            KeyCode::Enter if !mind_id.is_empty() && !self.draft.text.is_empty() => {
                match Layout::parse(&self.draft.text).submit(mind_id) {
                    Ok(s) => Action::Send(s),
                    Err(e) => Action::Error(e),
                }
            }
            _ => {
                let before = self.completion_query();
                self.draft.edit(key, self.width.get().max(1));
                self.dismissed = false;
                if before != self.completion_query() {
                    self.reset_completions();
                }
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
        let layout = Layout::parse(&self.draft.text);
        let displayed = self.draft.displayed(&layout);
        let draft_lines = displayed.rows(width);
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
        let cursor_line = displayed.row_index(&draft_lines);
        let start_line = (cursor_line + 1).saturating_sub(usize::from(inner.height));
        for (dy, line) in draft_lines
            .iter()
            .skip(start_line)
            .take(usize::from(inner.height))
            .enumerate()
        {
            frame.render_widget(
                Paragraph::new(layout.line(line.clone())),
                Rect::new(inner.x, inner.y + dy as u16, inner.width, 1),
            );
        }
        if editing && inner.width > 0 && inner.height > 0 {
            let x = displayed.text[draft_lines[cursor_line].start..displayed.cursor]
                .width()
                .min(usize::from(inner.width - 1));
            frame.set_cursor_position((
                inner.x + x as u16,
                inner.y + (cursor_line - start_line) as u16,
            ));
        }
        let history = Rect::new(area.x, area.y, area.width, input.y - area.y);
        self.draw_history(frame, history);
        if editing
            && let Some(selected) = self.selected
            && let Some(items) = &self.completions
        {
            self.draw_completions(frame, history, items, selected);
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

    fn draw_completions(
        &self,
        frame: &mut Frame,
        area: Rect,
        items: &[Candidate],
        selected: usize,
    ) {
        let height = (items.len().min(6) as u16 + 2).min(area.height);
        if height < 3 {
            return;
        }
        let popup = Rect::new(area.x, area.bottom() - height, area.width, height);
        frame.render_widget(Clear, popup);
        let block = Block::bordered().title(" Completions ");
        let inner = block.inner(popup);
        frame.render_widget(block, popup);
        let offset = (selected + 1).saturating_sub(usize::from(inner.height));
        for (dy, label) in items
            .iter()
            .skip(offset)
            .take(usize::from(inner.height))
            .enumerate()
        {
            let style = if dy + offset == selected {
                Style::default().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default()
            };
            frame.render_widget(
                Paragraph::new(if label.description.is_empty() {
                    label.text.clone()
                } else {
                    format!("{}  {}", label.text, label.description)
                })
                .style(style),
                Rect::new(inner.x, inner.y + dy as u16, inner.width, 1),
            );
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
    // r[verify tui.model-command] r[verify minds.set-model]
    // r[verify tui.model-command]
    fn standalone_model_command_records_configuration_and_mixed_prose_sends_once() {
        futures::executor::block_on(async {
            use clave_core::eval::{query, run};
            let (root, _) = run(crate::inference::host().unwrap(), clave_core::PRELUDE)
                .await
                .unwrap();
            let (root, Value::String(id)) = run(root, "(mind/new)").await.unwrap() else {
                panic!("expected mind ID")
            };
            let source = Layout::parse("  ((set-model test tool none))  ")
                .submit(&id)
                .unwrap();
            let (root, result) = run(root, &source).await.unwrap();
            assert_eq!(print(&result), "(ok ())");

            let history = clave_core::read(&history_query(&id)).unwrap();
            let mut chat = Chat::default();
            chat.set_history(&query(root.clone(), history.clone()).await.unwrap());
            assert_eq!(
                chat.rows
                    .iter()
                    .map(|r| r.body.as_str())
                    .collect::<Vec<_>>(),
                [
                    "Model test / echo · thinking none",
                    "Model changed to test / tool · thinking none"
                ]
            );

            let source =
                Layout::parse("((set-model (if true 'test 'bad) 'echo none))Hello ((cond ((let after-model (+ 3 4)) after-model)))")
                    .submit(&id)
                    .unwrap();
            let (root, result) = run(root, &source).await.unwrap();
            assert!(print(&result).starts_with("(ok "));
            assert_eq!(root.global("after-model"), Some(Value::num(7.)));
            let saved = query(root.clone(), history.clone()).await.unwrap();
            chat.set_history(&saved);
            assert_eq!(chat.rows.len(), 4);
            assert_eq!(
                chat.rows[2].body,
                "Model changed to test / echo · thinking none"
            );
            assert_eq!(chat.rows[3].body, "Hello 7");
            assert!(chat.rows[3].human);

            let source = Layout::parse(
                "Do not send ((set-model test invalid none)) ((let after-error 123))",
            )
            .submit(&id)
            .unwrap();
            let (root, result) = run(root, &source).await.unwrap();
            assert!(print(&result).starts_with("(error "));
            assert!(root.global("after-error").is_none());
            assert_eq!(query(root, history).await.unwrap(), saved);
            assert!(Layout::parse("((set-model test))").submit(&id).is_err());
        });
    }

    // r[verify minds.child]
    #[test]
    // r[verify tui.child-history]
    fn parent_and_child_rows_identify_the_other_mind() {
        let mut chat = Chat::default();
        chat.set_history(&clave_core::read(r#"(("a" "" child_spawn {child "child123" provider "test" model "echo" thinking_level low}))"#).unwrap());
        assert_eq!(
            chat.rows[0].body,
            "Spawned child child123 · test / echo · thinking low"
        );
        chat.set_history(&clave_core::read(r#"(("b" "" configure {parent_id "other123" provider "test" model "echo" thinking_level low}))"#).unwrap());
        assert_eq!(chat.rows[0].heading, "Child of other123");
        assert_eq!(chat.rows[0].body, "Model test / echo · thinking low");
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
    fn completing_in_place_handles_late_arrivals_and_preserves_helper_order() {
        let mut chat = Chat::default();
        chat.paste("e\u{301}猫");
        chat.key(key(KeyCode::Left), "id");
        chat.key(key(KeyCode::Backspace), "id");
        assert_eq!(chat.draft.text, "猫");
        chat.key(key(KeyCode::End), "id");
        chat.paste("/ ((sk");
        assert_eq!(chat.mode(), "SEXP");
        let matches = clave_core::read(r#"((skills "Skill registry") (skill/tool))"#).unwrap();
        chat.set_completions(&matches);
        assert_eq!(chat.draft.text, "猫/ ((sk");
        let mut term = Terminal::new(TestBackend::new(40, 10)).unwrap();
        term.draw(|frame| chat.draw(frame, frame.area(), true))
            .unwrap();
        let screen = term.backend().buffer();
        let rows: Vec<String> = (0..10)
            .map(|y| (0..40).map(|x| screen[(x, y)].symbol()).collect())
            .collect();
        assert!(
            rows.iter()
                .position(|r| r.contains("skills  Skill registry"))
                .unwrap()
                < rows.iter().position(|r| r.contains(" Message ")).unwrap()
        );
        assert_eq!(chat.mode(), "COMPLETE");
        chat.key(key(KeyCode::BackTab), "id");
        assert!(matches!(chat.key(key(KeyCode::Enter), "id"), Action::None));
        assert_eq!(chat.draft.text, "猫/ ((skill/tool");
        assert!(matches!(
            chat.key(key(KeyCode::Enter), "id"),
            Action::Error(_)
        ));
        chat.paste("))");
        assert_eq!(chat.mode(), "INSERT");
        assert!(matches!(
            chat.key(key(KeyCode::Enter), "id"),
            Action::Send(_)
        ));
    }

    #[test]
    fn single_candidate_waits_for_enter_and_only_inserts_the_symbol() {
        let mut chat = Chat::default();
        chat.paste("((skill cl");
        let candidates = clave_core::read(r#"((|clave guide| "Read the guide"))"#).unwrap();
        chat.set_completions(&candidates);
        for code in [KeyCode::Tab, KeyCode::BackTab] {
            chat.key(key(code), "id");
            assert_eq!(chat.draft.text, "((skill cl");
        }
        assert!(matches!(chat.key(key(KeyCode::Enter), "id"), Action::None));
        assert_eq!(chat.draft.text, "((skill |clave guide|");
        assert!(chat.completion_query().is_none());
    }

    #[test]
    fn visible_delimiters_are_single_stops_and_highlight_only_the_inline_region() {
        let mut chat = Chat::default();
        chat.paste("echo ((echo))");
        chat.key(key(KeyCode::Left), "id");
        assert_eq!(chat.draft.cursor, "echo ((echo".len());
        assert_eq!(chat.mode(), "SEXP");
        let mut term = Terminal::new(TestBackend::new(32, 8)).unwrap();
        term.draw(|frame| chat.draw(frame, frame.area(), true))
            .unwrap();
        let buf = term.backend().buffer();
        let line = (0..32).map(|x| buf[(x, 6)].symbol()).collect::<String>();
        assert!(line.contains("echo (echo)"));
        assert_ne!(buf[(1, 6)].fg, buf[(7, 6)].fg);
        chat.key(key(KeyCode::Delete), "id");
        assert_eq!(chat.draft.text, "echo ((echo");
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
    fn completing_passes_the_whole_form_as_data_and_index_to_the_readonly_helper() {
        futures::executor::block_on(async {
            let scope = clave_core::eval::run(clave_core::Scope::initial(), clave_core::PRELUDE)
                .await
                .unwrap()
                .0;
            let scope = clave_core::eval::run(scope, "(let clave/human/inline-sexp-helper-completions (fn (form index) (list form index)))").await.unwrap().0;
            let mut chat = Chat::default();
            chat.paste("source / ((unbound (unknown arg");
            assert!(chat.completion_query().is_some());
            let request = chat.completion_query().unwrap();
            let result = clave_core::eval::query(scope, clave_core::read(&request).unwrap())
                .await
                .unwrap();
            assert_eq!(print(&result), "((unbound (unknown arg)) 2)");
            chat.key(key(KeyCode::Tab), "id");
            chat.key(key(KeyCode::Char('x')), "id");
            chat.set_completions(&Value::list([Value::sym("completion")]));
            assert_eq!(chat.draft.text, "source / ((unbound (unknown argx");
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
