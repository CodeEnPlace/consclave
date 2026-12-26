//! Chat rows: one per event ID, presented entirely by the renderer.
use super::style;
use clave_lang::Value;
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};

// r[impl tui.tool-renderer]
/// A rendered chat entry. The client holds no role or status of its own: r[tui.tool-renderer] gives it only
/// a marker, a colour and display text, and r[tui.messages] identifies the row by its event ID.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub color: Color,
    pub text: String,
    pub settled: bool,
}

// r[impl tui.messages]
/// Read `(tui/event-ids mind)`: the conversation in transcript order.
pub fn event_ids(value: &Value) -> Vec<String> {
    match value {
        Value::List(items) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(id) => Some(id.clone()),
                Value::Symbol(id) => Some(id.clone()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

// r[impl tui.messages]
// r[impl tui.color]
/// Lay the conversation out for a pane `width` columns wide.
///
/// An entry with no text draws no line at all — a renderer that has nothing to show yet should not leave a
/// gap in the transcript — and wrapping stays inside the pane.
pub fn lines<'a>(order: impl IntoIterator<Item = &'a Row>, width: usize) -> Vec<Line<'static>> {
    order
        .into_iter()
        .filter(|row| !row.text.trim().is_empty())
        .flat_map(|row| {
            style::wrap(&row.text, width)
                .into_iter()
                .map(|line| Line::from(Span::styled(line, Style::default().fg(row.color))))
        })
        .collect()
}
