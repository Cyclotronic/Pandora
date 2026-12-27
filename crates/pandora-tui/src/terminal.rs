//! RAII `crossterm` terminal lifecycle guard and headless `TestBackend` rendering helpers.

use crossterm::event::{self, Event, KeyEvent, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::buffer::Buffer;
use ratatui::{Frame, Terminal};
use std::io::{self, IsTerminal, Stdout};
use std::time::Duration;

/// Returns `true` when both standard input and standard output are attached to an interactive TTY.
///
/// On Windows, also requires an attached console window (`GetConsoleWindow() != 0`) so processes
/// launched with `CREATE_NO_WINDOW` (which receive a windowless hidden console) are treated as
/// non-interactive rather than hanging silently in `--tui` mode.
pub fn is_interactive_tty() -> bool {
    if !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        return false;
    }
    #[cfg(windows)]
    {
        extern "system" {
            fn GetConsoleWindow() -> isize;
        }
        // Safety: Read-only Win32 query returning the console HWND (non-zero for real consoles
        // and ConPTY/Windows Terminal sessions; 0 for detached or CREATE_NO_WINDOW processes).
        if unsafe { GetConsoleWindow() } == 0 {
            return false;
        }
    }
    true
}

/// Polls for a single key press/repeat event up to `timeout`.
///
/// Key release events are ignored so terminals with Kitty/Windows key-event enhancement never
/// double-fire hotkeys.
pub fn poll_key_event(timeout: Duration) -> io::Result<Option<KeyEvent>> {
    if !event::poll(timeout)? {
        return Ok(None);
    }
    match event::read()? {
        Event::Key(key) if key.kind != KeyEventKind::Release => Ok(Some(key)),
        _ => Ok(None),
    }
}

/// RAII wrapper around a `ratatui::Terminal<CrosstermBackend<Stdout>>` that enters raw mode and
/// the alternate screen on creation and always restores terminal state on drop.
pub struct TerminalSession {
    terminal: Terminal<CrosstermBackend<Stdout>>,
    active: bool,
}

impl TerminalSession {
    /// Enters raw mode and alternate screen, returning an active terminal session.
    pub fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        if let Err(err) = execute!(stdout, EnterAlternateScreen) {
            let _ = disable_raw_mode();
            return Err(err);
        }
        let backend = CrosstermBackend::new(stdout);
        match Terminal::new(backend) {
            Ok(mut terminal) => {
                let _ = terminal.clear();
                Ok(Self {
                    terminal,
                    active: true,
                })
            }
            Err(err) => {
                let mut out = io::stdout();
                let _ = execute!(out, LeaveAlternateScreen);
                let _ = disable_raw_mode();
                Err(err)
            }
        }
    }

    /// Mutable access to the underlying `ratatui::Terminal` for drawing frames.
    pub fn terminal_mut(&mut self) -> &mut Terminal<CrosstermBackend<Stdout>> {
        &mut self.terminal
    }

    /// Explicitly leaves the alternate screen and disables raw mode.
    pub fn leave(&mut self) -> io::Result<()> {
        if !self.active {
            return Ok(());
        }
        self.active = false;
        let raw_res = disable_raw_mode();
        let screen_res = execute!(self.terminal.backend_mut(), LeaveAlternateScreen);
        let cursor_res = self.terminal.show_cursor();
        raw_res.and(screen_res).and(cursor_res)
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.leave();
    }
}

/// Renders a single frame into an off-screen `ratatui::backend::TestBackend` buffer for
/// deterministic, TTY-free unit tests.
pub fn render_to_test_buffer<F>(width: u16, height: u16, mut draw: F) -> Buffer
where
    F: FnMut(&mut Frame<'_>),
{
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).expect("TestBackend terminal creation is infallible");
    terminal
        .draw(|frame| draw(frame))
        .expect("TestBackend draw is infallible");
    terminal.backend().buffer().clone()
}
