//! Normal-mode commands and event-relative scrollback.
use super::{Action, Mode, Screen, composer, sidebar};
use crate::net::{Client, string};
use clave_lang::Value;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

// r[impl tui.modes]
// r[impl tui.history-focus]
impl Screen {
    // r[impl tui.modes]
    pub(super) fn keybar(&self) -> &'static str {
        match (&self.mode, &self.editing, self.prefix) {
            (Mode::Chat, Some(_), _) => " EDIT · Enter save · Esc cancel · Alt-Enter newline",
            (Mode::Chat, None, _) => " INSERT · Esc normal · Enter send · Alt-Enter newline",
            (Mode::Sidebar, _, _) => {
                " NORMAL Sidebar | hjkl navigate  HJKL move  Tab chat  Enter write  Esc halt"
            }
            (Mode::Normal, _, Some('d')) => " NORMAL · d delete message · G delete through end",
            (Mode::Normal, _, Some('c')) => " NORMAL · c change message",
            (Mode::Normal, _, _) => {
                " NORMAL Chat | j/k focus  cc edit  dd delete  dG cut  PgUp/Dn scroll  Tab pane  Enter write  Esc halt"
            }
        }
    }

    // r[impl tui.modes]
    pub(super) fn normal_key(&mut self, key: KeyEvent) -> Option<Action> {
        if !(key.modifiers - KeyModifiers::SHIFT).is_empty() {
            return None;
        }
        let code = match key.code {
            KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::SHIFT) => {
                KeyCode::Char(c.to_ascii_uppercase())
            }
            code => code,
        };
        if key.kind == crossterm::event::KeyEventKind::Repeat
            && matches!(code, KeyCode::Char('d' | 'c' | 'G'))
        {
            return None;
        }
        let prefix = self.prefix.take();
        match code {
            KeyCode::Tab | KeyCode::BackTab => {
                self.mode = if self.mode == Mode::Sidebar {
                    Mode::Normal
                } else {
                    Mode::Sidebar
                };
                self.ensure_focus();
            }
            KeyCode::Enter
                if self.mode == Mode::Sidebar
                    && self.tree.selected() == Some(&sidebar::Selection::NewMind) =>
            {
                return (key.kind == crossterm::event::KeyEventKind::Press)
                    .then_some(Action::NewMind);
            }
            KeyCode::Enter | KeyCode::Char('i') if self.chat.is_some() => {
                self.mode = Mode::Chat;
                self.focus = None;
                self.anchor = None;
                self.scroll = 0;
                self.status.clear();
            }
            _ if self.mode == Mode::Sidebar => {
                match code {
                    KeyCode::Char(dir @ ('H' | 'J' | 'K' | 'L')) => {
                        return Some(Action::Reorder(dir));
                    }
                    KeyCode::Char('j') | KeyCode::Down => self.tree.step(1),
                    KeyCode::Char('k') | KeyCode::Up => self.tree.step(-1),
                    KeyCode::Char('h') | KeyCode::Left => self.tree.horizontal(false),
                    KeyCode::Char('l') | KeyCode::Right => self.tree.horizontal(true),
                    KeyCode::Enter
                        if matches!(self.tree.selected(), Some(sidebar::Selection::Group(_))) =>
                    {
                        self.tree.horizontal(true)
                    }
                    _ => return None,
                }
                self.preview();
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_focus(true),
            KeyCode::Char('k') | KeyCode::Up => self.move_focus(false),
            KeyCode::PageUp => self.scroll_lines(self.geometry.1.max(1) as isize),
            KeyCode::PageDown => self.scroll_lines(-(self.geometry.1.max(1) as isize)),
            KeyCode::Char(c) => {
                let op = match (prefix, c) {
                    (Some('d'), 'd') => "delete",
                    (Some('d'), 'G') => "truncate",
                    (Some('c'), 'c') => "load",
                    (_, 'c' | 'd') => {
                        self.prefix = Some(c);
                        return None;
                    }
                    _ => return None,
                };
                return self.focus.clone().map(|id| Action::Change(op, id));
            }
            _ => (),
        }
        None
    }

    // r[impl tui.history-focus]
    fn row_height(&self, id: &str) -> usize {
        self.chat
            .as_ref()
            .and_then(|mind| self.rows.get(&(mind.clone(), id.to_owned())))
            .map_or(2, |row| row.spaced_height(self.geometry.0.max(1)))
    }

    // r[impl tui.history-focus]
    pub(super) fn update_order(&mut self, order: Vec<String>) {
        let previous = self
            .focus
            .as_ref()
            .and_then(|id| self.order.iter().position(|old| old == id));
        self.order = order;
        if self
            .focus
            .as_ref()
            .is_some_and(|id| !self.order.contains(id))
        {
            self.focus = previous
                .and_then(|i| self.order.get(i.min(self.order.len().saturating_sub(1))))
                .cloned();
        }
        if self
            .anchor
            .as_ref()
            .is_some_and(|(id, _)| !self.order.contains(id))
        {
            self.anchor = self.focus.clone().map(|id| (id, 0));
        }
        if self.mode == Mode::Normal {
            if self.anchor.is_none() {
                self.focus = None;
            }
            self.ensure_focus();
        }
    }

    // r[impl tui.history-focus]
    pub(super) fn ensure_focus(&mut self) {
        if self
            .focus
            .as_ref()
            .is_none_or(|id| self.row_height(id) == 0)
        {
            let (w, h) = self.geometry;
            self.focus = self
                .viewport(w.max(1), h.max(1))
                .into_iter()
                .find(|(_, r)| !r.is_empty())
                .map(|(id, _)| id.clone());
        }
    }

    // r[impl tui.history-focus]
    fn move_focus(&mut self, forward: bool) {
        self.ensure_focus();
        let Some(pos) = self
            .focus
            .as_ref()
            .and_then(|id| self.order.iter().position(|x| x == id))
        else {
            return;
        };
        let target = if forward {
            self.order[pos + 1..]
                .iter()
                .find(|id| self.row_height(id) > 0)
        } else {
            self.order[..pos]
                .iter()
                .rev()
                .find(|id| self.row_height(id) > 0)
        };
        let Some(id) = target.cloned() else { return };
        let (w, h) = self.geometry;
        if !self
            .viewport(w.max(1), h.max(1))
            .iter()
            .any(|(v, r)| **v == id && !r.is_empty())
        {
            let index = self.order.iter().position(|item| item == &id).unwrap();
            let below: usize = self.order[index + 1..]
                .iter()
                .map(|item| self.row_height(item))
                .sum();
            let top = below + self.row_height(&id);
            self.scroll = if forward {
                below
            } else {
                top.saturating_sub(h.max(1) + 1)
            };
        }
        self.remember_bottom();
        self.focus = Some(id);
    }

    // r[impl tui.history-focus]
    pub(super) fn remember_bottom(&mut self) {
        let (w, h) = self.geometry;
        self.anchor = self
            .viewport(w.max(1), h.max(1))
            .into_iter()
            .find(|(_, r)| !r.is_empty())
            .map(|(id, r)| (id.clone(), r.end - 1));
    }

    // r[impl tui.history-focus]
    pub(super) fn scroll_lines(&mut self, up: isize) {
        let h = self.geometry.1.max(1);
        let total: usize = self.order.iter().map(|id| self.row_height(id)).sum();
        self.scroll = self
            .scroll
            .saturating_add_signed(up)
            .min(total.saturating_sub(h + 1));
        self.remember_bottom();
        let visible = self.viewport(self.geometry.0.max(1), h);
        if !visible
            .iter()
            .any(|(id, r)| Some(*id) == self.focus.as_ref() && !r.is_empty())
        {
            self.focus = visible
                .iter()
                .find(|(_, r)| !r.is_empty())
                .map(|(id, _)| (*id).clone());
        }
        if self.scroll == 0 {
            self.anchor = None;
            self.focus = self
                .order
                .iter()
                .rev()
                .find(|id| self.row_height(id) > 0)
                .cloned();
        }
    }

    // r[impl tui.history-focus]
    pub(super) fn sync_scroll(&mut self) {
        let Some((id, line)) = &self.anchor else {
            return;
        };
        let Some(i) = self.order.iter().rposition(|x| x == id) else {
            return;
        };
        let after: usize = self.order[i + 1..]
            .iter()
            .map(|id| self.row_height(id))
            .sum();
        let height = self.row_height(id);
        let visible = height.min(line.saturating_add(1));
        let mut missing = self.geometry.1.saturating_sub(visible);
        for previous in self.order[..i].iter().rev() {
            if missing == 0 {
                break;
            }
            missing = missing.saturating_sub(self.row_height(previous));
        }
        self.scroll = (after + height - visible).saturating_sub(missing + 1);
    }

    // r[impl tui.history-edit]
    pub(super) fn finish_edit(&mut self) {
        if let Some((_, draft)) = self.editing.take() {
            self.draft = draft;
            self.mode = Mode::Normal;
        }
    }

    // r[impl tui.history-edit]
    pub(super) async fn change(&mut self, client: &Client, op: &str, id: &str) {
        let Some(mind) = &self.chat else { return };
        if op == "load" {
            match client
                .query(&format!("(tui/edit-text {} {})", string(mind), string(id)))
                .await
            {
                Ok(Value::String(text)) => {
                    let cursor = text.len();
                    let draft =
                        std::mem::replace(&mut self.draft, composer::Draft { text, cursor });
                    self.editing = Some((id.to_owned(), draft));
                    self.mode = Mode::Chat;
                    self.status.clear();
                }
                Ok(_) => self.failed("Expected editable message text"),
                Err(e) => self.failed(&e),
            }
        } else {
            let text = if op == "edit" { &self.draft.text } else { "" };
            let form = format!(
                "(tui/change-history {} {} '{} {})",
                string(mind),
                string(id),
                op,
                string(text)
            );
            match client.run(&form).await {
                Ok(_) => {
                    self.finish_edit();
                    self.status.clear();
                }
                Err(e) => self.failed(&e),
            }
        }
    }
}

// r[verify tui.history-focus]
// r[verify tui.history-edit]
// r[verify tui.modes]
#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::{messages::Row, style::color};
    // r[verify tui.history-focus]
    #[test]
    fn focus_and_view_survive_appends_and_hidden_rows_do_not_receive_commands() {
        let mut screen = Screen::default();
        screen.open("a");
        screen.geometry = (12, 2);
        screen.update_order(["a", "b", "hidden", "c"].map(str::to_owned).into());
        for (id, text) in [("a", "one"), ("b", "two"), ("hidden", ""), ("c", "three")] {
            screen
                .rows
                .insert(("a".into(), id.into()), Row::new(color("blue"), text));
        }
        let key = |s: &mut Screen, code| s.key(KeyEvent::new(code, KeyModifiers::NONE));
        key(&mut screen, KeyCode::Esc);
        assert_eq!(screen.focus.as_deref(), Some("c"));
        key(&mut screen, KeyCode::Char('k'));
        assert_eq!(screen.focus.as_deref(), Some("b"));
        screen.update_order(["a", "b", "hidden", "c", "new"].map(str::to_owned).into());
        screen.sync_scroll();
        assert_eq!(screen.visible_ids(12, 2), ["c", "hidden", "b"]);
        key(&mut screen, KeyCode::Char('d'));
        assert!(
            matches!(key(&mut screen,KeyCode::Char('G')),Some(Action::Change("truncate",id)) if id=="b")
        );
        screen.scroll_lines(-99);
        assert_eq!(screen.scroll, 0);
        assert!(screen.anchor.is_none());
    }
}
