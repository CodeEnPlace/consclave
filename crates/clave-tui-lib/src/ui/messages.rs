//! Chat rows: one per event ID, presented entirely by the renderer.
use super::style;
use crate::net::TextFormat;
use clave_lang::Value;
use pulldown_cmark::{Event, Parser, Tag};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
use std::cell::{Ref, RefCell};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

// r[impl tui.tool-renderer]
/// A rendered chat entry. The client holds no role or status of its own: r[tui.tool-renderer] gives it only
/// a marker, a colour and display text, and r[tui.messages] identifies the row by its event ID.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub color: Color,
    pub text: String,
    highlights: Vec<(Range<usize>, Color)>,
    layout: RefCell<(usize, Vec<Range<usize>>)>,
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

// r[impl tui.color]
impl Row {
    // r[impl tui.color]
    pub fn new(color: Color, text: &str) -> Self {
        Self::with_format(color, text, TextFormat::Plain)
    }

    // r[impl tui.color]
    pub fn with_format(color: Color, text: &str, format: TextFormat) -> Self {
        let text = style::sanitize(text);
        let highlights = match format {
            TextFormat::Plain => Vec::new(),
            TextFormat::Markdown => Self::markdown_highlights(&text),
        };
        Self {
            color,
            text,
            highlights,
            layout: RefCell::default(),
        }
    }

    // r[impl tui.color]
    fn markdown_highlights(text: &str) -> Vec<(Range<usize>, Color)> {
        let mut highlights = Vec::new();
        let mut colors = vec![Color::Reset];
        for (event, range) in Parser::new(text).into_offset_iter() {
            let inherited = *colors.last().unwrap();
            match event {
                Event::Start(tag) => colors.push(match tag {
                    Tag::Heading { .. } => Color::Magenta,
                    Tag::Emphasis | Tag::Strong => Color::Yellow,
                    Tag::CodeBlock(_) => Color::Cyan,
                    _ => inherited,
                }),
                Event::End(_) => {
                    colors.pop();
                }
                Event::Code(_) => highlights.push((range, Color::Cyan)),
                Event::Text(_) if inherited != Color::Reset => highlights.push((range, inherited)),
                _ => {}
            }
        }
        highlights
    }

    // r[impl tui.color]
    fn wrapped(&self, width: usize) -> Vec<Range<usize>> {
        let mut rows = Vec::new();
        if width == 0 || self.text.trim().is_empty() {
            return rows;
        }
        let mut offset = 0;
        for line in self.text.split('\n') {
            let end = offset + line.len();
            if width == 1 || line.is_empty() {
                rows.push(offset..offset);
            } else {
                while offset < end {
                    let mut cells = 0;
                    let mut word_break = None;
                    let mut stop = end;
                    for (i, g) in self.text[offset..end].grapheme_indices(true) {
                        if i > 0 && cells + g.width() > width - 1 {
                            stop = word_break.unwrap_or(offset + i);
                            break;
                        }
                        cells += g.width();
                        if g == " " {
                            word_break = Some(offset + i + 1);
                        }
                    }
                    rows.push(offset..stop);
                    offset = stop;
                }
            }
            offset = end + 1;
        }
        rows
    }

    // r[impl tui.color]
    pub(super) fn layout(&self, width: usize) -> Ref<'_, [Range<usize>]> {
        if self.layout.borrow().0 != width {
            self.layout.replace((width, self.wrapped(width)));
        }
        Ref::map(self.layout.borrow(), |(_, ranges)| ranges.as_slice())
    }

    // r[impl tui.event-cache]
    pub fn height(&self, width: usize) -> usize {
        self.layout(width).len()
    }

    // r[impl tui.messages]
    pub fn spaced_height(&self, width: usize) -> usize {
        let height = self.height(width);
        height + usize::from(height > 0)
    }

    // r[impl tui.color]
    pub(super) fn line(&self, row: Range<usize>) -> Line<'_> {
        let mut spans = vec![Span::styled("│", Style::default().fg(self.color))];
        let mut pos = row.start;
        let first = self
            .highlights
            .partition_point(|(range, _)| range.end <= pos);
        for (range, color) in &self.highlights[first..] {
            if range.start >= row.end {
                break;
            }
            let start = range.start.max(pos);
            if pos < start {
                spans.push(Span::raw(&self.text[pos..start]));
            }
            pos = range.end.min(row.end);
            spans.push(Span::styled(
                &self.text[start..pos],
                Style::default().fg(*color),
            ));
        }
        if pos < row.end {
            spans.push(Span::raw(&self.text[pos..row.end]));
        }
        let line = Line::from(spans);
        if self.color == Color::Indexed(7) {
            line.style(Style::default().fg(self.color))
        } else {
            line
        }
    }
}

// r[impl tui.messages]
// r[impl tui.color]
pub fn lines<'a>(order: impl IntoIterator<Item = &'a Row>, width: usize) -> Vec<Line<'a>> {
    let mut lines = Vec::new();
    for row in order {
        lines.extend(row.layout(width).iter().cloned().map(|r| row.line(r)));
    }
    lines
}

// r[verify tui.color]
#[cfg(test)]
mod tests {
    use super::*;

    // r[verify tui.color]
    #[test]
    fn entry_color_stays_on_the_bar_and_markdown_survives_wrapping() {
        let text = "# Header\n\nProse **strong** and `code`.\n```\nx | y\n```\n| a | b |";
        let plain = Row::new(Color::Red, text);
        assert!(plain.highlights.is_empty());
        assert_eq!(
            lines([&plain], 80)[2].to_string(),
            "│Prose **strong** and `code`."
        );
        let row = Row::with_format(Color::Red, text, TextFormat::Markdown);
        let wide = lines([&row], 80);
        assert_eq!(wide[1].to_string(), "│");
        for (index, content, color) in [
            (0, "Header", Color::Magenta),
            (2, "strong", Color::Yellow),
            (2, "`code`", Color::Cyan),
            (4, "x | y", Color::Cyan),
        ] {
            assert!(
                wide[index]
                    .spans
                    .iter()
                    .any(|s| s.content.contains(content) && s.style.fg == Some(color))
            );
        }
        assert_eq!(wide.last().unwrap().to_string(), "│| a | b |");
        for width in [1, 4, 80] {
            let wrapped = lines([&row], width);
            assert_eq!(wrapped.len(), row.height(width));
            for line in wrapped {
                assert_eq!(
                    line.spans[0],
                    Span::styled("│", Style::default().fg(Color::Red))
                );
                assert!(
                    line.spans[1..]
                        .iter()
                        .all(|s| s.style.fg != Some(Color::Red))
                );
                assert!(line.width() <= width);
            }
        }
        assert_eq!(wide[2].spans[1].style.fg, None);
    }
}
