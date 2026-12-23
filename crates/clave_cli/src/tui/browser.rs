//! Browse one container at a time. Selectors travel as data; editor contents never become executable forms.
use clave_core::{Value, print, read};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
};
use std::{env, fs, path::PathBuf};
use tempfile::TempDir;

#[derive(Clone)]
struct Row {
    key: Value,
    label: String,
    kind: String,
}
struct Detail {
    key: Value,
    kind: String,
    text: String,
    stamp: String,
}
struct Draft {
    _dir: TempDir,
    file: PathBuf,
    path: Vec<Value>,
    stamp: String,
    original: String,
    conflict_seen: bool,
}
#[derive(Default)]
pub struct Browser {
    path: Vec<(Value, String)>,
    selected: Option<Value>,
    rows: Vec<Row>,
    detail: Option<Detail>,
    draft: Option<Draft>,
    hand: Option<String>,
    hand_value: String,
}

fn string(v: &Value) -> Result<String, String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        _ => Err("invalid string in browser reply".into()),
    }
}
fn kind(v: &Value) -> Result<String, String> {
    match v {
        Value::Symbol(s) => Ok(s.clone()),
        _ => Err("invalid type in browser reply".into()),
    }
}
// Terminal control bytes in user state are displayed as visible escapes, including in hand descriptions.
fn visible(s: &str) -> String {
    let mut clean = String::with_capacity(s.len());
    for ch in s.chars() {
        if ch.is_control() && ch != '\n' {
            clean.extend(ch.escape_default())
        } else {
            clean.push(ch)
        }
    }
    clean
}

impl Browser {
    fn location(&self) -> Vec<Value> {
        self.path.iter().map(|(k, _)| k.clone()).collect()
    }
    pub fn query(&self) -> String {
        if let Some(id) = &self.hand {
            return print(&Value::list([
                Value::sym("get"),
                Value::sym("hands"),
                Value::String(id.clone()),
            ]));
        }
        print(&Value::list([
            Value::sym("clave/inspect-path"),
            Value::list(self.location()),
            self.selected.clone().unwrap_or_else(|| Value::list([])),
        ]))
    }
    pub fn update(&mut self, reply: &str) -> Result<(), String> {
        let value = read(reply)?;
        if self.hand.is_some() {
            self.hand_value = match value {
                Value::List(pair) if pair.front() == Some(&Value::sym("ok")) => {
                    pair.get(1).map(string).transpose()?.unwrap_or_default()
                }
                _ => "Disconnected".into(),
            };
            return Ok(());
        }
        if value == Value::sym("missing") {
            self.back();
            return Err("Selection disappeared".into());
        }
        let Value::List(parts) = value else {
            return Err("invalid browser response".into());
        };
        let (Some(Value::List(rows)), Some(Value::List(info))) = (parts.front(), parts.get(1))
        else {
            return Err("incomplete browser response".into());
        };
        let rows = rows
            .iter()
            .map(|v| {
                let Value::List(fields) = v else {
                    return Err("invalid browser row".to_owned());
                };
                if fields.len() != 3 {
                    return Err("incomplete browser row".into());
                }
                Ok(Row {
                    key: fields[0].clone(),
                    label: string(&fields[1])?,
                    kind: kind(&fields[2])?,
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        self.detail = if info.is_empty() {
            None
        } else {
            if info.len() != 4 {
                return Err("invalid browser detail".into());
            }
            Some(Detail {
                key: info[0].clone(),
                kind: kind(&info[1])?,
                text: string(&info[2])?,
                stamp: string(&info[3])?,
            })
        };
        // Keep automatic first-row selection local until navigation. A changing data stream must
        // not resubscribe to itself simply because the server selected its first available row.
        if self.selected.is_some() {
            self.selected = self.detail.as_ref().map(|v| v.key.clone());
        }
        self.rows = rows;
        Ok(())
    }
    fn index(&self) -> usize {
        self.selected
            .as_ref()
            .or_else(|| self.detail.as_ref().map(|v| &v.key))
            .and_then(|k| self.rows.iter().position(|r| &r.key == k))
            .unwrap_or(0)
    }
    pub fn move_by(&mut self, n: isize) {
        if !self.rows.is_empty() && self.hand.is_none() {
            let i = self
                .index()
                .saturating_add_signed(n)
                .min(self.rows.len() - 1);
            self.selected = Some(self.rows[i].key.clone());
        }
    }
    pub fn enter(&mut self) {
        let Some(row) = self.rows.get(self.index()) else {
            return;
        };
        if self.hand.is_none() && matches!(row.kind.as_str(), "map" | "list") {
            self.path.push((row.key.clone(), row.label.clone()));
            self.selected = None;
            self.detail = None;
            self.rows.clear();
        }
    }
    pub fn back(&mut self) {
        if self.hand.take().is_some() {
            self.selected = None;
        } else if let Some((k, _)) = self.path.pop() {
            self.selected = Some(k);
        } else {
            return;
        }
        self.detail = None;
        self.rows.clear();
    }
    pub fn select_hand(&mut self, id: &str) {
        self.path.clear();
        self.selected = None;
        self.rows.clear();
        self.detail = None;
        self.hand = Some(id.into());
        self.hand_value = "Loading…".into();
    }
    pub fn render(&self, frame: &mut Frame, area: Rect, focused: bool) {
        let border = if focused {
            Color::Cyan
        } else {
            Color::DarkGray
        };
        let title = self
            .path
            .iter()
            .map(|(_, l)| visible(l))
            .collect::<Vec<_>>()
            .join(" / ");
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(border))
            .title(if let Some(hand) = &self.hand {
                format!(" hands / {} ", visible(hand))
            } else if title.is_empty() {
                " State ".into()
            } else {
                format!(" State / {title} ")
            });
        let inside = block.inner(area);
        frame.render_widget(block, area);
        if self.hand.is_some() {
            frame.render_widget(
                Paragraph::new(visible(&self.hand_value)).wrap(Wrap { trim: false }),
                inside,
            );
            return;
        }
        let parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(55), Constraint::Min(2)])
            .split(inside);
        let items = self.rows.iter().map(|r| {
            ListItem::new(Line::from(vec![
                ratatui::text::Span::raw(visible(&r.label)),
                ratatui::text::Span::styled(
                    format!("  {}", r.kind),
                    Style::default().fg(Color::DarkGray),
                ),
            ]))
        });
        let mut selection = ListState::default();
        selection.select((!self.rows.is_empty()).then(|| self.index()));
        frame.render_stateful_widget(
            List::new(items).highlight_symbol("› ").highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            parts[0],
            &mut selection,
        );
        let details = self
            .detail
            .as_ref()
            .filter(|d| self.selected.as_ref().is_none_or(|s| s == &d.key));
        let body = details
            .map(|d| {
                if d.kind == "string" {
                    print(&Value::String(d.text.clone()))
                } else {
                    d.text.clone()
                }
            })
            .unwrap_or_default();
        frame.render_widget(
            Paragraph::new(visible(&body))
                .block(
                    Block::default()
                        .borders(Borders::TOP)
                        .title(details.map_or(" Value ".into(), |d| format!(" {} ", d.kind))),
                )
                .wrap(Wrap { trim: false }),
            parts[1],
        );
    }
    pub fn edit_saved(&mut self) {
        self.draft = None;
    }
    pub async fn edit(&mut self) -> Result<Option<String>, String> {
        let d = self
            .detail
            .as_ref()
            .filter(|d| self.hand.is_none() && self.selected.as_ref().is_none_or(|s| s == &d.key))
            .ok_or("Select a stored value to edit")?;
        let mut path = self.location();
        path.push(d.key.clone());
        if self.draft.as_ref().is_none_or(|v| v.path != path) {
            let mut builder = tempfile::Builder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(fs::Permissions::from_mode(0o700));
            }
            let dir = builder.tempdir().map_err(|e| e.to_string())?;
            let file = dir.path().join(if d.kind == "string" {
                "value.txt"
            } else {
                "value.clave"
            });
            fs::write(&file, &d.text).map_err(|e| e.to_string())?;
            self.draft = Some(Draft {
                _dir: dir,
                file,
                path: path.clone(),
                stamp: d.stamp.clone(),
                original: d.text.clone(),
                conflict_seen: false,
            });
        }
        let draft = self.draft.as_mut().expect("draft initialized above");
        if draft.stamp != d.stamp {
            if !draft.conflict_seen {
                draft.conflict_seen = true;
                return Err(
                    "Value changed. Press e again to review your draft against the new value"
                        .into(),
                );
            }
            draft.stamp = d.stamp.clone();
            draft.original = d.text.clone();
            draft.conflict_seen = false;
        }
        let command = env::var("EDITOR").map_err(|_| "Set EDITOR to edit values")?;
        let args = shlex::split(&command).ok_or("Invalid quoting in EDITOR")?;
        let (program, args) = args.split_first().ok_or("EDITOR is empty")?;
        let status = tokio::process::Command::new(program)
            .args(args)
            .arg(&draft.file)
            .status()
            .await
            .map_err(|e| format!("Editor: {e}. Draft retained"))?;
        if !status.success() {
            return Err(format!("Editor exited {status}. Draft retained"));
        }
        let edited = fs::read_to_string(&draft.file).map_err(|e| format!("Editor file: {e}"))?;
        if edited == draft.original {
            self.draft = None;
            return Ok(None);
        }
        if d.kind != "string" {
            read(&edited).map_err(|e| format!("{e}. Press e to resume editing"))?;
        }
        Ok(Some(print(&Value::list([
            Value::sym("clave/replace-path"),
            Value::list(path),
            Value::String(draft.stamp.clone()),
            Value::String(edited),
        ]))))
    }
}
