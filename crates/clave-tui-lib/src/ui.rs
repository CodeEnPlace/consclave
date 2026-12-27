//! Terminal navigation, chat history and composer.
// r[impl tui.composer]
pub mod composer;
// r[impl tui.inline-editor]
pub mod inline;
// r[impl tui.messages]
pub mod messages;
// r[impl tui.history-focus]
mod normal;
// r[impl tui.sidebar]
pub mod sidebar;
// r[impl tui.color]
pub mod style;

use clave_lang::Value;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Paragraph},
};
use std::collections::HashMap;

// r[impl tui.inline-completion]
/// One offered symbol and its optional description.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub symbol: String,
    pub description: Option<String>,
}

// r[impl tui.inline-completion]
/// The open completion window.
#[derive(Debug, PartialEq)]
pub struct Candidates {
    pub items: Vec<Candidate>,
    pub highlighted: usize,
    /// The draft range the accepted symbol replaces.
    pub word: std::ops::Range<usize>,
}

/// What the loop must do on the screen's behalf, because it needs to await.
// r[impl tui.composer]
pub enum Action {
    Submit,
    Complete(Value, usize, std::ops::Range<usize>),
    Halt,
    NewMind,
    Reorder(char),
    Change(&'static str, String),
    Quit,
}

// r[impl tui.modes]
#[derive(Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Chat,
    Normal,
    Sidebar,
}

// r[impl tui.messages]
#[derive(Default)]
pub struct Screen {
    mode: Mode,
    drafts: HashMap<String, composer::Draft>,
    pub tree: sidebar::Tree,
    pub chat: Option<String>,
    pub draft: composer::Draft,
    pub candidates: Option<Candidates>,
    pub status: String,
    status_error: bool,
    order: Vec<String>,
    /// Settled and live renderings keyed by mind and event ID, so returning to a chat repaints immediately.
    rows: HashMap<(String, String), messages::Row>,
    scroll: usize,
    focus: Option<String>,
    // The event and wrapped line at the bottom of a scrolled viewport.
    anchor: Option<(String, usize)>,
    geometry: (usize, usize),
    prefix: Option<char>,
    editing: Option<(String, composer::Draft)>,
}

// r[impl tui.messages]
impl Screen {
    // r[impl tui.event-cache]
    fn visible_ids(&self, width: usize, height: usize) -> Vec<String> {
        self.viewport(width, height)
            .into_iter()
            .map(|(id, _)| id.clone())
            .collect()
    }

    // r[impl tui.messages]
    fn viewport(&self, width: usize, height: usize) -> Vec<(&String, std::ops::Range<usize>)> {
        let Some(mind) = &self.chat else {
            return vec![];
        };
        let mut bottom = 0usize;
        // The trailing separator of the newest entry sits outside the viewport.
        let skip = self.scroll + 1;
        let top = skip.saturating_add(height);
        let mut visible = Vec::new();
        for id in self.order.iter().rev() {
            if bottom >= top {
                break;
            }
            let lines = self
                .rows
                .get(&(mind.clone(), id.clone()))
                .map_or(2, |row| row.spaced_height(width));
            let end = lines.saturating_sub(skip.saturating_sub(bottom));
            bottom += lines;
            if bottom > skip || lines == 0 {
                visible.push((id, bottom.saturating_sub(top)..end));
            }
        }
        visible
    }

    // r[impl tui.sidebar]
    fn sidebar(&mut self, value: &Value) {
        self.tree.update(sidebar::read(value));
        if self.mode == Mode::Sidebar {
            self.preview();
        } else if self.chat.as_ref().is_none_or(|id| !self.tree.has_chat(id)) {
            self.leave_chat();
            if let Some(mind) = self
                .tree
                .rows()
                .into_iter()
                .find_map(|r| match r.selection {
                    sidebar::Selection::Chat(id) => Some(id),
                    _ => None,
                })
            {
                self.open(&mind);
            }
        }
    }

    // r[impl tui.modes]
    fn preview(&mut self) {
        if let Some(id) = self.tree.chat().map(str::to_owned) {
            self.open(&id);
        } else {
            self.leave_chat();
        }
    }

    // r[impl tui.modes]
    fn leave_chat(&mut self) {
        self.finish_edit();
        if let Some(previous) = self.chat.take() {
            self.drafts
                .insert(previous, std::mem::take(&mut self.draft));
        }
        self.order.clear();
        self.focus = None;
        self.anchor = None;
        self.prefix = None;
        self.scroll = 0;
        self.candidates = None;
    }

    // r[impl tui.sidebar]
    pub fn open(&mut self, mind: &str) {
        if self.chat.as_deref() == Some(mind) {
            return;
        }
        self.leave_chat();
        self.draft = self.drafts.remove(mind).unwrap_or_default();
        self.chat = Some(mind.to_owned());
        self.tree.select(mind);
    }

    /// The expressions a submission would evaluate, or None while one is still unfinished.
    // r[impl tui.inline-submit]
    pub fn pending(&self) -> Option<Vec<String>> {
        let expressions = inline::expressions(&self.draft.text);
        expressions
            .iter()
            .all(|e| e.complete)
            .then(|| expressions.into_iter().map(|e| e.source).collect())
    }

    // r[impl tui.composer]
    pub fn sent(&mut self) {
        self.draft.clear();
        self.candidates = None;
        self.status.clear();
    }

    // r[impl tui.composer]
    /// r[tui.composer] and r[tui.inline-submit]: a failure keeps the draft exactly as it was.
    pub fn failed(&mut self, reason: &str) {
        self.status_error = true;
        self.status = style::sanitize(reason);
    }

    // r[impl tui.inline-completion]
    /// Offer candidates for the word the cursor is on. Helper order is preserved.
    pub fn offer(&mut self, value: &Value, word: std::ops::Range<usize>) {
        let Value::List(items) = value else {
            self.candidates = None;
            return;
        };
        let items: Vec<_> = items
            .iter()
            .filter_map(|item| match item {
                Value::Symbol(symbol) | Value::String(symbol) => Some(Candidate {
                    symbol: if matches!(item, Value::Symbol(_)) {
                        clave_lang::print(item)
                    } else {
                        symbol.clone()
                    },
                    description: None,
                }),
                Value::List(pair) => Some(Candidate {
                    symbol: match pair.front()? {
                        value @ Value::Symbol(_) => clave_lang::print(value),
                        Value::String(symbol) => symbol.clone(),
                        _ => return None,
                    },
                    description: match pair.get(1) {
                        Some(Value::String(text)) => Some(style::sanitize(text)),
                        _ => None,
                    },
                }),
                _ => None,
            })
            .collect();
        self.candidates = (!items.is_empty()).then_some(Candidates {
            items,
            highlighted: 0,
            word,
        });
    }

    // r[impl tui.inline-completion]
    /// Insert the highlighted symbol. r[tui.inline-completion]: this never evaluates the form.
    pub fn accept(&mut self) {
        let Some(candidates) = self.candidates.take() else {
            return;
        };
        let Some(candidate) = candidates.items.get(candidates.highlighted) else {
            return;
        };
        self.draft
            .text
            .replace_range(candidates.word.clone(), &candidate.symbol);
        self.draft.cursor = candidates.word.start + candidate.symbol.len();
    }

    // r[impl tui.composer]
    /// Route one key. Returns the work the loop has to await on the screen's behalf.
    pub fn key(&mut self, key: KeyEvent) -> Option<Action> {
        if key.kind == KeyEventKind::Release {
            return None;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Some(Action::Quit);
        }
        if key.code == KeyCode::Esc {
            self.prefix = None;
            if key.kind == KeyEventKind::Repeat {
                return None;
            }
            if self.mode != Mode::Chat {
                return self.chat.as_ref().map(|_| Action::Halt);
            }
            self.finish_edit();
            self.mode = Mode::Normal;
            self.candidates = None;
            self.ensure_focus();
            self.remember_bottom();
            return None;
        }
        if self.mode != Mode::Chat {
            return self.normal_key(key);
        }
        match key.code {
            KeyCode::Tab | KeyCode::BackTab if self.candidates.is_some() => {
                let candidates = self.candidates.as_mut().expect("just checked");
                let count = candidates.items.len();
                candidates.highlighted = match key.code {
                    KeyCode::Tab => (candidates.highlighted + 1) % count,
                    _ => (candidates.highlighted + count - 1) % count,
                };
                return None;
            }
            KeyCode::Enter if key.modifiers.is_empty() && self.candidates.is_some() => {
                self.accept();
                return None;
            }
            KeyCode::PageUp => {
                self.scroll_lines(self.geometry.1.max(1) as isize);
                return None;
            }
            KeyCode::PageDown => {
                self.scroll_lines(-(self.geometry.1.max(1) as isize));
                return None;
            }
            _ => (),
        }
        match self.draft.key(key) {
            composer::Edit::Submit => Some(Action::Submit),
            composer::Edit::Changed => {
                self.candidates = None;
                if self.editing.is_some() {
                    return None;
                }
                let completion = inline::completion(&self.draft.text, self.draft.cursor)?;
                Some(Action::Complete(
                    completion.form,
                    completion.index,
                    completion.word,
                ))
            }
            composer::Edit::Ignored => None,
        }
    }

    // r[impl tui.messages]
    // r[impl tui.color]
    pub fn draw(&self, frame: &mut Frame) {
        let [body, footer] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(frame.area());
        frame.render_widget(
            Paragraph::new(self.keybar()).style(Style::default().add_modifier(Modifier::REVERSED)),
            footer,
        );
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([
                Constraint::Length(
                    frame
                        .area()
                        .width
                        .saturating_sub(chat_width(frame.area().width)),
                ),
                Constraint::Min(1),
            ])
            .split(body);
        self.draw_sidebar(frame, columns[0]);
        let status = u16::from(!self.status.is_empty());
        let draft = self.draft.lines(columns[1].width.saturating_sub(2));
        let composer_height = draft.height(columns[1].height.saturating_sub(1 + status));
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(1),
                Constraint::Length(status),
                Constraint::Length(composer_height),
            ])
            .split(columns[1]);
        self.draw_chat(frame, rows[0]);
        if status == 1 {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    self.status.clone(),
                    if self.status_error {
                        Style::default().fg(style::color("red"))
                    } else {
                        Style::default()
                    },
                ))),
                rows[1],
            );
        }
        self.draw_composer(frame, rows[2], &draft);
    }

    // r[impl tui.sidebar]
    // r[impl tui.new-mind]
    fn draw_sidebar(&self, frame: &mut Frame, area: Rect) {
        let [tree_area, button_area] =
            Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        let selected = self.tree.selected();
        let button_style = if selected == Some(&sidebar::Selection::NewMind) {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        frame.render_widget(
            Paragraph::new(" New Mind ")
                .style(button_style)
                .block(Block::default().borders(Borders::RIGHT)),
            button_area,
        );
        let rows = self.tree.rows();
        let index = rows
            .iter()
            .position(|row| Some(&row.selection) == selected)
            .unwrap_or(0);
        let skip = (index + 1).saturating_sub(usize::from(tree_area.height));
        let lines: Vec<Line> = rows
            .iter()
            .filter(|row| row.selection != sidebar::Selection::NewMind)
            .skip(skip)
            .map(|row| {
                let marker = match (row.expandable, row.expanded) {
                    (true, true) => "- ",
                    (true, false) => "+ ",
                    _ => "  ",
                };
                let label = format!(
                    "{}{marker}{}",
                    "  ".repeat(row.depth),
                    style::sanitize(row.label)
                );
                let style = if Some(&row.selection) == selected {
                    Style::default().add_modifier(Modifier::REVERSED)
                } else {
                    Style::default()
                };
                Line::from(Span::styled(label, style))
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines).block(Block::default().borders(Borders::RIGHT)),
            tree_area,
        );
    }

    // r[impl tui.messages]
    fn draw_chat(&self, frame: &mut Frame, area: Rect) {
        let Some(mind) = &self.chat else {
            if let Some(sidebar::Selection::Group(key)) = self.tree.selected() {
                let rows: Vec<_> = self
                    .tree
                    .group_preview(key)
                    .into_iter()
                    .map(style::sanitize)
                    .collect();
                frame.render_widget(Paragraph::new(rows.join("\n")), area);
            }
            return;
        };
        let width = usize::from(area.width);
        let mut visible = Vec::new();
        for (id, range) in self
            .viewport(width, usize::from(area.height))
            .into_iter()
            .rev()
        {
            if let Some(row) = self.rows.get(&(mind.clone(), id.clone())) {
                let layout = row.layout(width);
                for i in range {
                    let line = layout.get(i).map(|r| row.line(r.clone()));
                    visible.push(match line {
                        Some(line)
                            if self.mode == Mode::Normal && self.focus.as_ref() == Some(id) =>
                        {
                            line.patch_style(Style::default().add_modifier(Modifier::REVERSED))
                        }
                        Some(line) => line,
                        None => Line::default(),
                    });
                }
            } else {
                visible.extend(range.map(|_| Line::default()));
            }
        }
        frame.render_widget(Paragraph::new(visible), area);
    }

    // r[impl tui.composer]
    // r[impl tui.inline-editor]
    // r[impl tui.discovery]
    fn draw_composer(&self, frame: &mut Frame, area: Rect, draft: &composer::DraftLines) {
        if let Some(candidates) = &self.candidates {
            let height = (candidates.items.len().min(6) as u16 + 2).min(area.y);
            if height >= 3 && area.width >= 3 {
                let window = Rect {
                    x: area.x,
                    y: area.y - height,
                    width: area.width,
                    height,
                };
                let lines: Vec<Line> = candidates
                    .items
                    .iter()
                    .enumerate()
                    .skip((candidates.highlighted + 1).saturating_sub(usize::from(height - 2)))
                    .map(|(index, candidate)| {
                        let text = match &candidate.description {
                            Some(description) => {
                                format!("{}  {description}", style::sanitize(&candidate.symbol))
                            }
                            None => candidate.symbol.clone(),
                        };
                        let style = if index == candidates.highlighted {
                            Style::default().add_modifier(Modifier::REVERSED)
                        } else {
                            Style::default()
                        };
                        Line::from(Span::styled(text, style))
                    })
                    .collect();
                frame.render_widget(ratatui::widgets::Clear, window);
                frame.render_widget(
                    Paragraph::new(lines)
                        .style(Style::reset())
                        .block(Block::bordered()),
                    window,
                );
            }
        }
        let height = usize::from(area.height.saturating_sub(2));
        let first = (draft.cursor_row + 1).saturating_sub(height);
        let visible: Vec<_> = draft
            .rows
            .iter()
            .skip(first)
            .take(height)
            .map(|s| Line::raw(*s))
            .collect();
        frame.render_widget(
            Paragraph::new(visible).block(Block::default().borders(Borders::ALL)),
            area,
        );
        if self.mode == Mode::Chat && height > 0 && area.width > 2 {
            frame.set_cursor_position((
                area.x + 1 + draft.cursor_column,
                area.y + 1 + (draft.cursor_row - first) as u16,
            ));
        }
    }
}

// r[impl tui.messages]
fn chat_width(total: u16) -> u16 {
    total.saturating_sub((total / 3).clamp(1, 28)).max(1)
}

/// Restore the terminal however the screen exits, including a panic on the way out.
// r[impl tui.transport]
struct Guard;

// r[impl tui.transport]
impl Drop for Guard {
    // r[impl tui.transport]
    fn drop(&mut self) {
        let _ = crossterm::terminal::disable_raw_mode();
        let _ = crossterm::execute!(
            std::io::stdout(),
            crossterm::event::DisableMouseCapture,
            crossterm::event::DisableBracketedPaste,
            crossterm::terminal::LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}

// r[impl tui.transport]
// r[impl tui.composer]
/// Run the screen until the operator quits or the update stream ends.
pub async fn run(client: crate::net::Client) -> Result<(), String> {
    use futures::{FutureExt, StreamExt};
    crossterm::terminal::enable_raw_mode().map_err(|err| err.to_string())?;
    let _guard = Guard;
    crossterm::execute!(
        std::io::stdout(),
        crossterm::terminal::EnterAlternateScreen,
        crossterm::event::EnableMouseCapture,
        crossterm::event::EnableBracketedPaste
    )
    .map_err(|err| err.to_string())?;
    let mut terminal =
        ratatui::Terminal::new(ratatui::backend::CrosstermBackend::new(std::io::stdout()))
            .map_err(|err| err.to_string())?;
    let mut screen = Screen::default();
    let mut keys = crossterm::event::EventStream::new();
    let mut sidebar = client.watch(&crate::net::sidebar()).await?;
    let mut selected = None;
    let mut ids = None;
    let mut cache = crate::net::Events::new();
    let mut viewport = None;
    let mut completion = None;
    loop {
        if screen.chat != selected {
            completion = None;
            selected = screen.chat.clone();
            ids = match &selected {
                Some(mind) => Some(client.watch(&crate::net::event_ids(mind)).await?),
                None => None,
            };
        }
        let size = terminal.size().map_err(|e| e.to_string())?;
        let width = usize::from(chat_width(size.width));
        let status = u16::from(!screen.status.is_empty());
        let composer_height = screen
            .draft
            .lines((width as u16).saturating_sub(2))
            .height(size.height.saturating_sub(2 + status));
        let height = usize::from(
            size.height
                .saturating_sub(1 + status + composer_height)
                .max(1),
        );
        screen.geometry = (width, height);
        screen.sync_scroll();
        let wanted = screen.visible_ids(width, height);
        let view = (screen.chat.clone(), wanted);
        if viewport.as_ref() != Some(&view) {
            cache
                .visible(&client, view.0.as_deref().unwrap_or(""), &view.1)
                .await?;
            viewport = Some(view);
        }
        terminal
            .draw(|frame| screen.draw(frame))
            .map_err(|err| err.to_string())?;
        let action = tokio::select! {
            (word, result) = async { completion.as_mut().expect("enabled").await }, if completion.is_some() => {
                completion = None;
                match result {
                    Ok(value) => screen.offer(&value, word),
                    Err(reason) => screen.failed(String::as_str(&reason)),
                }
                None
            },
            value = sidebar.next() => {
                match value {Some(Ok(tree)) => screen.sidebar(&tree), Some(Err(e))=>return Err(e), None=>return Err("sidebar subscription closed".into())}
                None
            },
            value = async {ids.as_mut().expect("enabled").next().await}, if ids.is_some() => {
                match value {
                    Some(Ok(value)) => screen.update_order(messages::event_ids(&value)),
                    Some(Err(e))=>{screen.failed(&e);ids=None;},
                    None=>{screen.failed("event subscription closed");ids=None;},
                }
                None
            },
            value = cache.changed(), if cache.watching()>0 => {
                if let Some((key,result))=value {match result {
                    Ok(p)=>{
                        screen.rows.insert(key,messages::Row::with_format(style::color(&p.color), &p.text, p.format));
                        if screen.mode == Mode::Normal { screen.ensure_focus(); }
                    },
                    Err(e)=>screen.failed(&e),
                }}
                None
            },
            key = keys.next() => match key {
                Some(Ok(crossterm::event::Event::Key(key))) => {
                    if key.kind != KeyEventKind::Release { completion = None; }
                    screen.key(key)
                },
                Some(Ok(crossterm::event::Event::Paste(text))) if screen.mode == Mode::Chat => {
                    screen.candidates = None;
                    completion = None;
                    screen.draft.paste(&text);
                    None
                },
                Some(Ok(crossterm::event::Event::Mouse(mouse))) if
                    mouse.kind == crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left)
                    && mouse.row.checked_add(2) == Some(size.height)
                    && mouse.column < size.width.saturating_sub(width as u16) => Some(Action::NewMind),
                Some(Ok(crossterm::event::Event::Mouse(mouse))) if screen.mode != Mode::Sidebar
                    && usize::from(mouse.column) >= usize::from(size.width).saturating_sub(width) => {
                    use crossterm::event::MouseEventKind::*;
                    match mouse.kind {
                        ScrollUp => screen.scroll_lines(3),
                        ScrollDown => screen.scroll_lines(-3),
                        _ => (),
                    }
                    None
                }
                Some(Ok(_)) => None,
                Some(Err(err)) => return Err(err.to_string()),
                None => return Ok(()),
            },
        };
        match action {
            Some(Action::Quit) => return Ok(()),
            Some(Action::Complete(form, index, word)) => {
                let link = &client;
                completion = Some(
                    async move {
                        let result = link.completions(&clave_lang::print(&form), index).await;
                        (word, result)
                    }
                    .boxed_local(),
                );
            }
            // r[impl tui.new-mind]
            Some(Action::NewMind) => match client.run("(tui/new-mind)").await {
                Ok(Value::String(id)) => {
                    screen.open(&id);
                    screen.mode = Mode::Chat;
                    screen.status.clear();
                }
                Ok(_) => screen.failed("New Mind returned an invalid ID"),
                Err(reason) => screen.failed(&reason),
            },
            Some(Action::Halt) => {
                if let Some(mind) = &screen.chat {
                    let form = format!("(tui/halt {})", crate::net::string(mind));
                    match client.run(&form).await {
                        Ok(_) => {
                            screen.status_error = false;
                            screen.status = "Halt requested".into();
                        }
                        Err(e) => screen.failed(&e),
                    }
                }
            }
            Some(Action::Reorder(direction)) => {
                if let Some(form) = screen.tree.reorder_form(direction)
                    && let Err(e) = client.run(&form).await
                {
                    screen.failed(&e);
                }
            }
            Some(Action::Change(kind, id)) => screen.change(&client, kind, &id).await,
            Some(Action::Submit) if screen.editing.is_some() => {
                let id = screen.editing.as_ref().unwrap().0.clone();
                screen.change(&client, "edit", &id).await;
            }
            Some(Action::Submit) if !screen.draft.text.trim().is_empty() => {
                submit(&mut screen, &client).await
            }
            Some(Action::Submit) => (),
            None => (),
        }
    }
}

// r[impl tui.inline-submit]
/// Evaluate the draft's inline expressions in order, then send what they compose.
///
/// r[tui.inline-submit]: a fault stops there, leaves the draft available and sends nothing, so an expression
/// after the fault is never evaluated.
// r[impl tui.inline-context]
async fn submit(screen: &mut Screen, link: &crate::net::Client) {
    let Some(mind) = screen.chat.clone() else {
        screen.failed("no conversation is open");
        return;
    };
    let Some(sources) = screen.pending() else {
        screen.failed("an inline expression is unfinished");
        return;
    };
    let mut results = Vec::with_capacity(sources.len());
    for source in &sources {
        let form = match clave_lang::read(source) {
            Ok(value) => value,
            Err(error) => return screen.failed(&error.to_string()),
        };
        let context = format!(
            "(tui/with-context {{mind {}}} {})",
            crate::net::string(&mind),
            clave_lang::print(&form)
        );
        match link.run(&context).await {
            Ok(value) => results.push(inline::contribution(&value)),
            Err(reason) => return screen.failed(&reason),
        }
    }
    let text = inline::splice(&screen.draft.text, &results);
    match link.send(&mind, &text).await {
        Ok(_) => screen.sent(),
        Err(reason) => screen.failed(&reason),
    }
}

// r[verify tui.sidebar]
// r[verify tui.color]
// r[verify tui.inline-editor]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Client;
    use clave_kernel_lib::{Kernel, wire};
    use clave_lang::read;
    use iroh::{Endpoint, endpoint::presets};

    // r[verify tui.sidebar]
    // r[verify tui.color]
    // r[verify tui.event-cache]
    #[test]
    fn tree_updates_keep_the_open_chat_and_the_viewport_tracks_empty_live_rows() {
        let mut screen = Screen::default();
        let tree=read(r#"((group "g" "Family" ((group "inner" "Inner" ((chat "a" "First") (chat "b" "Second"))))))"#).unwrap();
        screen.sidebar(&tree);
        assert_eq!(screen.chat.as_deref(), Some("a"));
        screen.open("b");
        screen.sidebar(&tree);
        assert_eq!(screen.chat.as_deref(), Some("b"));
        screen.order = (0..30).map(|n| n.to_string()).collect();
        let row = messages::Row::new(style::color("cyan"), "");
        screen.rows.insert(("b".into(), "29".into()), row);
        assert_eq!(screen.visible_ids(20, 2), ["29", "28", "27"]);
        assert_eq!(
            style::sanitize("hello\x1b]0;bad\x07 world\x1b[2J!"),
            "hello world!"
        );
        assert_eq!(style::color("cyan"), ratatui::style::Color::Cyan);
        screen.rows.insert(
            ("b".into(), "28".into()),
            messages::Row::new(style::color("cyan"), "wrapped words fit"),
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(70, 12)).unwrap();
        terminal.draw(|frame| screen.draw(frame)).unwrap();
        let buffer = terminal.backend().buffer();
        assert!(
            buffer
                .content
                .iter()
                .any(|cell| cell.symbol() == "│" && cell.fg == ratatui::style::Color::Cyan)
        );
    }

    // r[verify tui.messages]
    // r[verify tui.event-cache]
    #[test]
    fn viewport_clips_wrapped_entries_and_reserves_unloaded_rows() {
        let mut screen = Screen::default();
        screen.open("mind");
        screen.order = ["old", "pending", "tail"].map(str::to_owned).into();
        for (id, text) in [("old", "old"), ("tail", "abcdefghij")] {
            screen.rows.insert(
                ("mind".into(), id.into()),
                messages::Row::new(style::color("cyan"), text),
            );
        }
        let view = |screen: &Screen, width| {
            screen
                .viewport(width, 2)
                .into_iter()
                .map(|(id, range)| (id.clone(), range))
                .collect::<Vec<_>>()
        };
        assert_eq!(view(&screen, 4), [("tail".into(), 2..4)]);
        screen.scroll = 3;
        assert_eq!(
            view(&screen, 4),
            [("tail".into(), 0..1), ("pending".into(), 1..2)]
        );
        screen.scroll = 0;
        assert_eq!(
            view(&screen, 12),
            [("tail".into(), 0..1), ("pending".into(), 1..2)]
        );
    }

    // r[verify tui.new-mind]
    // r[verify tui.discovery]
    // r[verify tui.messages]
    // r[verify tui.color]
    #[test]
    fn sidebar_action_chat_spacing_and_popup_have_distinct_screen_rows() {
        let mut screen = Screen::default();
        screen.sidebar(&clave_lang::read(r#"((chat "a" "A"))"#).unwrap());
        screen.mode = Mode::Sidebar;
        screen.tree.step(1);
        assert!(matches!(
            screen.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Some(Action::NewMind)
        ));
        screen.open("a");
        screen.mode = Mode::Chat;
        screen.order = vec!["a".into(), "hidden".into(), "b".into()];
        for (id, text) in [("a", "thinking"), ("hidden", ""), ("b", "reply")] {
            screen.rows.insert(
                ("a".into(), id.into()),
                messages::Row::new(style::color("ansi7"), text),
            );
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(60, 12)).unwrap();
        terminal.draw(|f| screen.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(buf[(20, 0)].fg, ratatui::style::Color::Indexed(7));
        assert_eq!(buf[(21, 0)].fg, ratatui::style::Color::Indexed(7));
        assert_eq!((buf[(20, 1)].symbol(), buf[(20, 2)].symbol()), (" ", "│"));
        assert_eq!(buf[(1, 10)].symbol(), "N");
        screen.candidates = Some(Candidates {
            items: vec![Candidate {
                symbol: "mail/send".into(),
                description: None,
            }],
            highlighted: 0,
            word: 0..0,
        });
        terminal.draw(|f| screen.draw(f)).unwrap();
        let buf = terminal.backend().buffer();
        assert_eq!(buf[(20, 5)].symbol(), "┌");
        assert_eq!(buf[(20, 6)].fg, ratatui::style::Color::Reset);
        assert_eq!(buf[(20, 7)].symbol(), "└");
    }

    // r[verify tui.word-edit]
    #[test]
    fn alt_keys_edit_words_and_cross_draft_lines() {
        let mut screen = Screen::default();
        screen.draft.paste("one\nβeta three");
        for (key, suffix) in [
            (KeyCode::Left, "three"),
            (KeyCode::Backspace, "three"),
            (KeyCode::Up, "one\nthree"),
            (KeyCode::Right, "\nthree"),
            (KeyCode::Down, ""),
        ] {
            screen.key(KeyEvent::new(key, KeyModifiers::ALT));
            assert_eq!(&screen.draft.text[screen.draft.cursor..], suffix);
        }
    }

    // r[verify tui.inline-editor]
    // r[verify tui.inline-completion]
    #[test]
    fn inline_edits_preserve_unicode_and_insertion_keeps_an_escaped_symbol_readable() {
        let mut screen = Screen::default();
        let draft = "sample ((list \"))\" ; ))\n |sym)bol|))";
        screen.draft.text = draft.into();
        assert!(screen.pending().is_some());
        screen.draft.text.pop();
        assert!(screen.pending().is_none());
        screen.draft.text = "((|two words|))".into();
        screen.offer(&read("((|three words| \"description\"))").unwrap(), 2..13);
        screen.accept();
        assert_eq!(screen.draft.text, "((|three words|))");
        screen.draft.text = "one\u{2003}two".into();
        screen.draft.cursor = screen.draft.text.len();
        screen.key(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::ALT));
        assert_eq!(&screen.draft.text[screen.draft.cursor..], "two");
    }

    // r[verify tui.composer]
    // r[verify tui.inline-submit]
    #[tokio::test(flavor = "current_thread")]
    async fn submitting_inline_forms_sends_a_direct_statement_and_keeps_a_failed_draft() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let dir = tempfile::tempdir().unwrap();
                let k = Kernel::start(Endpoint::bind(presets::N0).await.unwrap(), dir.path())
                    .await
                    .unwrap();
                let addr = k.addr();
                let ep = Endpoint::bind(presets::N0).await.unwrap();
                let conn = wire::connect(&ep, addr.clone()).await.unwrap();
                crate::lisp::install(&conn).await.unwrap();
                let client = Client::new(ep, conn);
                client
                    .run(r#"(begin (let minds {"aaaaaaaa" {transcript ()}}) true)"#)
                    .await
                    .unwrap();
                let mut s = Screen::default();
                s.open("aaaaaaaa");
                s.draft.text = "before ((+ 10 12)) after ((begin tui/current-mind))".into();
                submit(&mut s, &client).await;
                assert!(s.draft.text.is_empty(), "{}", s.status);
                let history = r#"(get (get minds "aaaaaaaa") 'transcript)"#;
                let saved = client.query(history).await.unwrap();
                assert!(clave_lang::print(&saved).contains("before 22 after aaaaaaaa"));
                s.draft.text = "keep ((get {} 'missing))".into();
                submit(&mut s, &client).await;
                assert_eq!(s.draft.text, "keep ((get {} 'missing))");
                assert_eq!(saved, client.query(history).await.unwrap());
                k.shutdown().await.unwrap();
            })
            .await;
    }
}

// r[verify tui.multiline]
#[cfg(test)]
mod multiline_tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    // r[verify tui.multiline]
    #[test]
    fn pasted_and_soft_wrapped_lines_keep_the_cursor_visible_in_a_short_terminal() {
        let mut screen = Screen::default();
        screen.draft.paste("界界a\r\nb\r\nc\nd\ne\n");
        let layout = screen.draft.lines(4);
        assert_eq!(layout.rows, ["界界", "a", "b", "c", "d", "e", ""]);
        assert_eq!((layout.cursor_row, layout.cursor_column), (6, 0));
        screen.draft.paste("last");
        let mut terminal = Terminal::new(TestBackend::new(36, 6)).unwrap();
        terminal.draw(|f| screen.draw(f)).unwrap();
        assert_eq!(terminal.backend().buffer()[(13, 3)].symbol(), "l");
        screen.draft.cursor = 0;
        terminal.draw(|f| screen.draw(f)).unwrap();
        assert_eq!(terminal.backend().buffer()[(13, 2)].symbol(), "界");
    }

    // r[verify tui.multiline]
    #[test]
    fn composing_two_lines_moves_the_border_up_and_keeps_the_draft_intact() {
        let mut screen = Screen::default();
        let mut terminal = Terminal::new(TestBackend::new(36, 8)).unwrap();
        for c in "first".chars() {
            screen.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        screen.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT));
        for c in "second".chars() {
            screen.key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE));
        }
        assert_eq!(screen.draft.text, "first\nsecond");
        terminal.draw(|f| screen.draw(f)).unwrap();
        let buffer = terminal.backend().buffer();
        assert_eq!(buffer[(12, 3)].symbol(), "┌");
        assert_eq!(buffer[(13, 4)].symbol(), "f");
        assert_eq!(buffer[(13, 5)].symbol(), "s");
        assert!(matches!(
            screen.key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
            Some(Action::Submit)
        ));
        screen.sent();
        terminal.draw(|f| screen.draw(f)).unwrap();
        assert_eq!(terminal.backend().buffer()[(12, 4)].symbol(), "┌");
    }
}

// r[verify tui.modes]
#[test]
fn modal_tree_navigation_preserves_chat_drafts_and_routes_literal_input() {
    use crossterm::event::{KeyCode::*, KeyEvent, KeyModifiers};
    let mut s = Screen::default();
    s.sidebar(
        &clave_lang::read(
            r#"((group "root" "Minds" ((chat "a" "A") (group "g" "More" ((chat "b" "B"))))))"#,
        )
        .unwrap(),
    );
    let press = |s: &mut Screen, code| s.key(KeyEvent::new(code, KeyModifiers::NONE));
    for c in "hjkl".chars() {
        press(&mut s, Char(c));
    }
    press(&mut s, Esc);
    assert!(matches!(press(&mut s, Esc), Some(Action::Halt)));
    press(&mut s, Tab);
    press(&mut s, Char('h'));
    assert_eq!(
        s.tree.selected(),
        Some(&sidebar::Selection::Group("root".into()))
    );
    press(&mut s, Char('h'));
    assert_eq!(s.tree.rows().len(), 2);
    press(&mut s, Char('l'));
    press(&mut s, Char('l'));
    press(&mut s, Char('j'));
    press(&mut s, Char('l'));
    assert_eq!(s.chat.as_deref(), Some("b"));
    press(&mut s, Char('i'));
    press(&mut s, Char('i'));
    assert_eq!(s.draft.text, "i");
    press(&mut s, Esc);
    press(&mut s, Tab);
    press(&mut s, Char('k'));
    press(&mut s, Char('k'));
    assert_eq!(s.draft.text, "hjkl");
    assert_eq!(s.chat.as_deref(), Some("a"));
}
