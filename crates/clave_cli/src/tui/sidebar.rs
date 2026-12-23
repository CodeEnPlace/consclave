//! Selection follows IDs across publications and hand reconnects.
use super::clean;
use clave_core::{Value, read};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, List, ListItem, ListState},
};

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) enum Target {
    #[default]
    State,
    Mind(String),
    Hand(String),
}
#[derive(Default)]
pub(super) struct Sidebar {
    pub selected: Target,
    pub minds: Vec<String>,
    hands: Vec<(String, String)>,
    state: ListState,
}
pub(super) const QUERY: &str = "(list (keys minds) hands)";

impl Sidebar {
    pub fn update(&mut self, source: &str) -> Result<(), String> {
        let Value::List(fields) = read(source)? else {
            return Err("invalid sidebar reply".into());
        };
        let (Some(Value::List(ids)), Some(Value::Map(hands))) = (fields.front(), fields.get(1))
        else {
            return Err("expected mind IDs and hands".into());
        };
        self.minds = ids
            .iter()
            .filter_map(|v| {
                if let Value::String(id) = v {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect();
        self.hands = hands
            .iter()
            .filter_map(|(k, v)| match (k, v) {
                (Value::String(id), Value::String(label)) => Some((id.clone(), label.clone())),
                _ => None,
            })
            .collect();
        if !self.targets().any(|t| t == self.selected) {
            self.selected = Target::State
        }
        Ok(())
    }
    fn targets(&self) -> impl Iterator<Item = Target> + '_ {
        std::iter::once(Target::State)
            .chain(self.minds.iter().cloned().map(Target::Mind))
            .chain(self.hands.iter().map(|(id, _)| Target::Hand(id.clone())))
    }
    pub fn step(&mut self, delta: isize) {
        let targets: Vec<_> = self.targets().collect();
        let index = targets
            .iter()
            .position(|t| *t == self.selected)
            .unwrap_or(0);
        self.selected = targets[index.saturating_add_signed(delta).min(targets.len() - 1)].clone();
    }
    pub fn draw(&mut self, f: &mut Frame, area: Rect, focus: bool) {
        let heading = |s: &'static str| {
            ListItem::new(Line::styled(
                s,
                Style::new()
                    .fg(Color::DarkGray)
                    .add_modifier(Modifier::BOLD),
            ))
        };
        let mut items = vec![ListItem::new("State"), heading("MINDS")];
        let mut row = 0;
        for id in &self.minds {
            if self.selected == Target::Mind(id.clone()) {
                row = items.len();
            }
            items.push(ListItem::new(clean(id)));
        }
        if self.minds.is_empty() {
            items.push(heading("  none"))
        }
        items.push(heading("HANDS"));
        for (id, label) in &self.hands {
            if self.selected == Target::Hand(id.clone()) {
                row = items.len();
            }
            items.push(ListItem::new(clean(label)));
        }
        if self.hands.is_empty() {
            items.push(heading("  none"))
        }
        self.state.select(Some(row));
        let list = List::new(items)
            .block(
                Block::default()
                    .borders(Borders::RIGHT)
                    .border_style(Style::new().fg(Color::DarkGray)),
            )
            .highlight_symbol("› ")
            .highlight_style(if focus {
                Style::new().bg(Color::Blue).fg(Color::White)
            } else {
                Style::new().fg(Color::LightBlue)
            });
        f.render_stateful_widget(list, area, &mut self.state);
    }
}
