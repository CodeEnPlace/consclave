//! The foreground TUI and $EDITOR take turns owning the terminal.
use crossterm::{
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Frame, Terminal, backend::CrosstermBackend};
use std::{
    io::{self, IsTerminal, Stdout},
    time::Duration,
};

pub(super) struct Screen {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    active: bool,
}

impl Screen {
    pub(super) fn open() -> Result<Self, String> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            return Err("clave tui requires an interactive terminal".into());
        }
        let backend = CrosstermBackend::new(io::stdout());
        let terminal = Terminal::new(backend).map_err(|e| e.to_string())?;
        let mut screen = Self {
            terminal,
            active: false,
        };
        screen.resume()?;
        Ok(screen)
    }

    pub(super) fn draw(&mut self, render: impl FnOnce(&mut Frame<'_>)) -> Result<(), String> {
        self.terminal
            .draw(render)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub(super) async fn next(&mut self) -> Result<Event, String> {
        // A cancelled select branch must leave no detached reader competing with the external editor.
        loop {
            if event::poll(Duration::ZERO).map_err(|e| e.to_string())? {
                return event::read().map_err(|e| e.to_string());
            }
            tokio::time::sleep(Duration::from_millis(16)).await;
        }
    }

    // r[impl tui.editor]
    pub(super) fn suspend(&mut self) -> Result<(), String> {
        if !self.active {
            return Ok(());
        }
        let paste = execute!(self.terminal.backend_mut(), DisableBracketedPaste);
        let cursor = self.terminal.show_cursor();
        let screen = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let cooked = disable_raw_mode();
        let result = paste.and(cursor).and(screen).and(cooked);
        self.active = result.is_err();
        result.map_err(|e| e.to_string())
    }

    pub(super) fn resume(&mut self) -> Result<(), String> {
        if self.active {
            return Ok(());
        }
        enable_raw_mode().map_err(|e| e.to_string())?;
        self.active = true;
        let start = execute!(
            self.terminal.backend_mut(),
            EnterAlternateScreen,
            EnableBracketedPaste
        )
        .and_then(|()| self.terminal.clear());
        if let Err(e) = start {
            self.suspend()?;
            return Err(e.to_string());
        }
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = self.suspend();
    }
}
