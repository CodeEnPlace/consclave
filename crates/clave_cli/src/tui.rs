//! Modal terminal client over the same iroh protocols as run and query.
mod browser;
mod chat;
mod sidebar;
mod terminal;
mod watch;

use crate::network::client::Client;
use browser::Browser;
use chat::Chat;
use clave_core::{Value, print, read};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
};
use sidebar::{Sidebar, Target};
use std::collections::{HashMap, HashSet};
use terminal::Screen;
use tokio::{sync::mpsc, task::JoinSet};
use watch::{Topic, Update, Watches};

fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

#[derive(Clone, PartialEq)]
enum View {
    State,
    Chat(String),
}
enum Call {
    New,
    Send(String),
    Shortcut(String),
    Edit,
}
enum Effect {
    None,
    Quit,
    Refresh,
    Edit,
    Run(Call, String),
}

struct App {
    view: View,
    sidebar: Sidebar,
    browser: Browser,
    chats: HashMap<String, Chat>,
    sidebar_focus: bool,
    editing: bool,
    help: bool,
    first: bool,
    opening: Option<String>,
    busy: HashSet<String>,
    saving: bool,
    creating: bool,
    status: String,
}
impl Default for App {
    fn default() -> Self {
        Self {
            view: View::State,
            sidebar: Sidebar::default(),
            browser: Browser::default(),
            chats: HashMap::new(),
            sidebar_focus: true,
            editing: false,
            help: false,
            first: true,
            opening: None,
            busy: HashSet::new(),
            saving: false,
            creating: false,
            status: String::new(),
        }
    }
}
impl App {
    fn chat(&mut self, id: &str) -> &mut Chat {
        self.chats.entry(id.to_owned()).or_default()
    }
    fn desired(&self) -> Vec<(Topic, String)> {
        let mut result = vec![(Topic::Sidebar, sidebar::QUERY.to_owned())];
        match &self.view {
            View::State => result.push((Topic::Browser, self.browser.query())),
            View::Chat(id) => result.extend([
                (Topic::History, chat::history_query(id)),
                (Topic::Render, chat::renders_query(id)),
                (Topic::Shortcuts, chat::shortcuts_query()),
            ]),
        };
        result
    }
    fn select(&mut self, target: Target) {
        self.editing = false;
        self.sidebar_focus = false;
        self.status.clear();
        match &target {
            Target::Mind(id) => {
                self.view = View::Chat(id.clone());
                self.chat(id);
            }
            Target::State => {
                self.view = View::State;
                self.browser = Browser::default();
            }
            Target::Hand(id) => {
                self.view = View::State;
                self.browser.select_hand(id);
            }
        }
        self.sidebar.selected = target;
    }
    fn update(&mut self, update: Update) -> Result<(), String> {
        let data = match update.data {
            Ok(v) => v,
            Err(e) => {
                if let View::Chat(id) = self.view.clone() {
                    match update.topic {
                        Topic::Render => self.chat(&id).set_renders(&Value::list([])),
                        Topic::Shortcuts => self.chat(&id).set_shortcuts(&Value::list([])),
                        _ => {}
                    }
                }
                return Err(e);
            }
        };
        match update.topic {
            Topic::Sidebar => {
                self.sidebar.update(&data)?;
                if self
                    .opening
                    .as_ref()
                    .is_some_and(|id| self.sidebar.minds.contains(id))
                {
                    self.first = false;
                    let id = self.opening.take().unwrap();
                    self.select(Target::Mind(id));
                    self.editing = true;
                } else if self.first {
                    self.first = false;
                    if let Some(id) = self.sidebar.minds.first().cloned() {
                        self.select(Target::Mind(id));
                    }
                } else if let View::Chat(id) = &self.view
                    && !self.sidebar.minds.contains(id)
                {
                    self.select(Target::State);
                    self.status = "Mind removed".into();
                }
                self.chats
                    .retain(|id, _| self.sidebar.minds.contains(id) || self.busy.contains(id));
            }
            Topic::Browser => self.browser.update(&data)?,
            topic => {
                if let View::Chat(id) = self.view.clone() {
                    let value = read(&data)?;
                    let chat = self.chat(&id);
                    match topic {
                        Topic::History => chat.set_history(&value),
                        Topic::Render => chat.set_renders(&value),
                        Topic::Shortcuts => chat.set_shortcuts(&value),
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    // r[impl tui.modes] r[impl tui.sidebar]
    fn key(&mut self, key: KeyEvent) -> Effect {
        use KeyCode::*;
        if key.kind == KeyEventKind::Release {
            return Effect::None;
        }
        if key.code == Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Effect::Quit;
        }
        if self.help {
            self.help = false;
            return Effect::None;
        }
        if self.editing
            && let View::Chat(id) = self.view.clone()
        {
            if self.busy.contains(&id) {
                if key.code == Esc {
                    self.editing = false;
                }
                return Effect::None;
            }
            match self.chat(&id).key(key, &id) {
                chat::Action::None => {}
                chat::Action::Normal => self.editing = false,
                chat::Action::Send(src) => {
                    self.busy.insert(id.clone());
                    self.status = "Sending…".into();
                    return Effect::Run(Call::Send(id), src);
                }
                chat::Action::Shortcut(src) => {
                    self.busy.insert(id.clone());
                    self.status = "Running shortcut…".into();
                    return Effect::Run(Call::Shortcut(id), src);
                }
            }
            return Effect::None;
        }
        self.status.clear();
        match key.code {
            Char('q') => return Effect::Quit,
            Char('?') => self.help = true,
            Char('r') => return Effect::Refresh,
            Char('n') if !self.creating && self.opening.is_none() => {
                self.creating = true;
                self.status = "Creating mind…".into();
                return Effect::Run(Call::New, "(mind/new)".into());
            }
            Char('g') if !self.saving => self.select(Target::State),
            Tab | BackTab => self.sidebar_focus = !self.sidebar_focus,
            Esc => self.sidebar_focus = true,
            Char('j') | Down if self.sidebar_focus => self.sidebar.step(1),
            Char('k') | Up if self.sidebar_focus => self.sidebar.step(-1),
            Enter if self.sidebar_focus && !self.saving => {
                self.select(self.sidebar.selected.clone())
            }
            _ if !self.sidebar_focus => match self.view.clone() {
                View::State => match key.code {
                    Char('j') | Down => self.browser.move_by(1),
                    Char('k') | Up => self.browser.move_by(-1),
                    Char('l') | Right | Enter => self.browser.enter(),
                    Char('h') | Left => self.browser.back(),
                    Char('e') if !self.saving => return Effect::Edit,
                    _ => {}
                },
                View::Chat(id) => match key.code {
                    Char('i') | Char('/') if !self.busy.contains(&id) => {
                        self.editing = true;
                        if key.code == Char('/') {
                            self.chat(&id).open_shortcuts();
                        }
                    }
                    Char('k') | Up => self.chat(&id).scroll(1),
                    Char('j') | Down => self.chat(&id).scroll(-1),
                    PageUp => self.chat(&id).scroll(8),
                    PageDown => self.chat(&id).scroll(-8),
                    _ => {}
                },
            },
            _ => {}
        }
        Effect::None
    }
    fn sent(&mut self, call: Call, result: Result<String, String>) {
        let value = result.and_then(|v| read(&v)).and_then(|v| {
            if let Value::List(xs) = &v
                && xs.front() == Some(&Value::sym("error"))
            {
                return Err(print(&v));
            }
            Ok(v)
        });
        self.status.clear();
        match call {
            Call::New => {
                self.creating = false;
                match value {
                    Ok(Value::String(id)) if !self.sidebar.minds.contains(&id) => {
                        self.opening = Some(id)
                    }
                    Ok(Value::String(id)) => {
                        self.select(Target::Mind(id));
                        self.editing = true;
                    }
                    Ok(v) => self.status = format!("Unexpected mind ID {}", print(&v)),
                    Err(e) => self.status = e,
                }
            }
            Call::Edit => {
                self.saving = false;
                match value {
                    Ok(v) if v == Value::sym("saved") => {
                        self.browser.edit_saved();
                        self.status = "Saved".into();
                    }
                    Ok(v) => self.status = print(&v),
                    Err(e) => self.status = e,
                }
            }
            Call::Send(id) => {
                self.busy.remove(&id);
                match value {
                    Ok(_) => self.chat(&id).sent(),
                    Err(e) => self.status = e,
                }
            }
            Call::Shortcut(id) => {
                self.busy.remove(&id);
                if let Err(e) = value.and_then(|v| self.chat(&id).shortcut_result(&v)) {
                    self.status = e;
                }
            }
        }
    }
    fn draw(&mut self, f: &mut Frame) {
        let area = f.area();
        let [header, body, footer] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .areas(area);
        let title = match &self.view {
            View::Chat(id) => format!("mind / {}", clean(id)),
            View::State => "state".into(),
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    " CLAVE ",
                    Style::new()
                        .fg(Color::Black)
                        .bg(Color::LightBlue)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(format!("  {title}")),
            ])),
            header,
        );
        let width = (area.width / 4).clamp(10, 26);
        let [rail, main] = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(width), Constraint::Min(1)])
            .areas(body);
        self.sidebar.draw(f, rail, self.sidebar_focus);
        match self.view.clone() {
            View::State => self.browser.render(f, main, !self.sidebar_focus),
            View::Chat(id) => {
                let editing = self.editing;
                self.chat(&id).draw(f, main, editing);
            }
        }
        let mode = if self.editing
            && let View::Chat(id) = self.view.clone()
        {
            self.chat(&id).mode()
        } else {
            "NORMAL"
        };
        let hint = if !self.status.is_empty() {
            clean(&self.status)
        } else if self.editing {
            "Enter send  / shortcuts  Esc normal".into()
        } else if self.sidebar_focus {
            "j/k move  Enter open  n new mind  ? keys".into()
        } else if self.view == View::State {
            "h/l browse  e edit  Tab sidebar  ? keys".into()
        } else {
            "i write  / shortcuts  Tab sidebar  ? keys".into()
        };
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    format!(" {mode} "),
                    Style::new().fg(Color::Black).bg(Color::LightGreen),
                ),
                Span::raw(format!(" {hint}")),
            ])),
            footer,
        );
        if self.help {
            let help = "Tab     switch focus\nj/k     move or scroll\nEnter   open selection\ng       browse root\nn       new mind\ni       write a message\n/       find a shortcut\nh/l     parent or child\ne       edit value in $EDITOR\nr       reconnect\nq       quit";
            f.render_widget(Clear, main);
            f.render_widget(
                Paragraph::new(help)
                    .block(Block::bordered().title(" Keys · press any key to close ")),
                main,
            );
        }
    }
}

pub async fn run(peer: &str) -> Result<(), String> {
    let mut client = Client::connect(peer).await?;
    let result = session(peer, &mut client).await;
    client.close().await;
    result
}
async fn session(peer: &str, client: &mut Client) -> Result<(), String> {
    let mut app = App::default();
    let mut screen = Screen::open()?;
    let (tx, mut rx) = mpsc::channel(32);
    let mut watches = Watches::default();
    let mut calls = JoinSet::new();
    loop {
        watches.sync(client, &tx, app.desired());
        screen.draw(|f| app.draw(f))?;
        let effect = tokio::select! {
            event=screen.next()=>match event?{
                Event::Key(key)=>app.key(key),
                Event::Paste(s)=>{if app.editing && let View::Chat(id)=app.view.clone() && !app.busy.contains(&id){app.chat(&id).paste(&s);}Effect::None},
                _=>Effect::None,
            },
            msg=rx.recv()=>{if let Some(msg)=msg && watches.current(&msg) && let Err(e)=app.update(msg){app.status=e;}Effect::None}
            result=calls.join_next(),if !calls.is_empty()=>{match result{Some(Ok((call,result)))=>app.sent(call,result),Some(Err(e))=>return Err(e.to_string()),None=>{}}Effect::None}
        };
        let effect = if matches!(effect, Effect::Edit) {
            screen.suspend()?;
            let edited = app.browser.edit().await;
            screen.resume()?;
            match edited {
                Ok(Some(src)) => {
                    app.saving = true;
                    Effect::Run(Call::Edit, src)
                }
                Ok(None) => Effect::None,
                Err(e) => {
                    app.status = e;
                    Effect::None
                }
            }
        } else {
            effect
        };
        match effect {
            Effect::Quit => break,
            Effect::Run(call, src) => {
                let client = client.clone();
                calls.spawn(async move { (call, client.run(&src).await) });
            }
            Effect::Refresh if calls.is_empty() => match Client::connect(peer).await {
                Ok(next) => {
                    watches.clear();
                    client.close().await;
                    *client = next;
                    app.status = "Reconnected".into();
                }
                Err(e) => app.status = e,
            },
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify tui.sidebar] r[verify tui.modes]
    #[test]
    fn creating_a_mind_handles_either_order_of_run_reply_and_sidebar_update() {
        for reply_first in [true, false] {
            let mut app = App::default();
            let sidebar = |data: &str| Update {
                topic: Topic::Sidebar,
                generation: 1,
                data: Ok(data.to_owned()),
            };
            app.update(sidebar("((\"old\") {})")).unwrap();
            assert!(app.view == View::Chat("old".into()));
            let key = |k| KeyEvent::new(k, KeyModifiers::NONE);
            assert!(matches!(
                app.key(key(KeyCode::Char('n'))),
                Effect::Run(Call::New, _)
            ));
            if reply_first {
                app.sent(Call::New, Ok("\"new\"".into()));
                app.update(sidebar("((\"old\") {})")).unwrap();
            }
            app.update(sidebar("((\"new\" \"old\") {})")).unwrap();
            if !reply_first {
                app.sent(Call::New, Ok("\"new\"".into()));
            }
            assert!(app.editing && app.view == View::Chat("new".into()));
            assert!(matches!(app.key(key(KeyCode::Char('q'))), Effect::None));
            app.key(key(KeyCode::Esc));
            assert!(matches!(app.key(key(KeyCode::Char('q'))), Effect::Quit));
            app.update(sidebar("((\"old\") {})")).unwrap();
            assert!(app.view == View::State);
        }
    }
}
