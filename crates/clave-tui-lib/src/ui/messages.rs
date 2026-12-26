//! Chat rows: one per event ID, presented entirely by the renderer.
use super::style;
use clave_lang::Value;
use pulldown_cmark::{Event, Parser, Tag};
use ratatui::{
    style::{Color, Style},
    text::{Line, Span},
};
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
    pub fn new(color: Color, text: &str) -> Self {
        let text = style::sanitize(text);
        let mut highlights = Vec::new();
        let mut colors = vec![Color::Reset];
        for (event, range) in Parser::new(&text).into_offset_iter() {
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
        Self {
            color,
            text,
            highlights,
        }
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

    pub fn height(&self, width: usize) -> usize {
        self.wrapped(width).len()
    }

    // r[impl tui.color]
    fn line(&self, row: Range<usize>) -> Line<'_> {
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
        Line::from(spans)
    }
}

// r[impl tui.messages]
// r[impl tui.color]
pub fn lines<'a>(order: impl IntoIterator<Item = &'a Row>, width: usize) -> Vec<Line<'a>> {
    order
        .into_iter()
        .flat_map(|row| row.wrapped(width).into_iter().map(|r| row.line(r)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    // r[verify tui.color]
    #[test]
    fn entry_color_stays_on_the_bar_and_markdown_survives_wrapping() {
        let text = "# Header\n\nProse **strong** and `code`.\n```\nx | y\n```\n| a | b |";
        let row = Row::new(Color::Red, text);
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
