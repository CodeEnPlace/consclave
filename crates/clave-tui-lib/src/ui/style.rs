//! Terminal colour selection and defensive text handling.
use ratatui::style::Color;

// r[impl tui.color]
/// Map a renderer's colour name onto the terminal's own ANSI16 palette.
///
/// Named palette entries, never RGB: r[tui.color] gives the renderer the choice of colour, and only the
/// terminal's own palette stays legible across themes. An unknown name is not a fault; the row still has to
/// be drawn, so it falls back to the default foreground.
pub fn color(name: &str) -> Color {
    match name {
        "black" => Color::Black,
        "red" => Color::Red,
        "green" => Color::Green,
        "yellow" => Color::Yellow,
        "blue" => Color::Blue,
        "magenta" | "purple" => Color::Magenta,
        "cyan" => Color::Cyan,
        "white" => Color::White,
        "bright-black" | "grey" | "gray" => Color::DarkGray,
        "bright-red" => Color::LightRed,
        "bright-green" => Color::LightGreen,
        "bright-yellow" => Color::LightYellow,
        "bright-blue" => Color::LightBlue,
        "bright-magenta" | "bright-purple" => Color::LightMagenta,
        "bright-cyan" => Color::LightCyan,
        "bright-white" => Color::Gray,
        _ => Color::Reset,
    }
}

// r[impl tui.color]
/// Strip anything a renderer could use to drive the terminal instead of filling its row.
///
/// r[tui.color] requires that control characters in labels or rendered text cannot issue terminal commands.
/// Escape, the C1 range and every other control character go, including the escape's payload: once ESC is
/// dropped, leaving `[31m` behind would print as literal noise, so a CSI introducer takes its parameters and
/// final byte with it. Newline survives because the chat pane lays rows out by line; tab becomes a space so
/// that width calculations stay honest.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\u{1b}' => {
                if chars.peek() == Some(&'[') {
                    chars.next();
                    while chars
                        .peek()
                        .is_some_and(|c| !matches!(c, '@'..='~') || *c == '[')
                    {
                        chars.next();
                    }
                    chars.next();
                } else if chars.peek().is_some_and(|c| matches!(c, ']' | 'P' | '_')) {
                    // An operating system command runs until a string terminator; drop the whole payload.
                    chars.next();
                    while let Some(c) = chars.next() {
                        if c == '\u{7}' {
                            break;
                        }
                        if c == '\u{1b}' && chars.peek() == Some(&'\\') {
                            chars.next();
                            break;
                        }
                    }
                } else {
                    chars.next();
                }
            }
            '\n' => out.push('\n'),
            '\t' => out.push(' '),
            c if c.is_control() => (),
            c => out.push(c),
        }
    }
    out
}

// r[impl tui.color]
/// Wrap one logical line to `width` columns, breaking at spaces where a break fits.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        let mut columns = 0;
        for word in paragraph.split_inclusive(' ') {
            let trimmed = word.trim_end();
            let needed = unicode_width::UnicodeWidthStr::width(trimmed);
            if columns > 0 && columns + needed > width {
                lines.push(std::mem::take(&mut line));
                columns = 0;
            }
            if needed > width {
                // A single word longer than the pane cannot be broken at a space; split it by columns.
                for c in trimmed.chars() {
                    let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                    if columns + w > width {
                        lines.push(std::mem::take(&mut line));
                        columns = 0;
                    }
                    line.push(c);
                    columns += w;
                }
            } else {
                line.push_str(word);
                columns += unicode_width::UnicodeWidthStr::width(word);
            }
        }
        lines.push(line);
    }
    lines
}
