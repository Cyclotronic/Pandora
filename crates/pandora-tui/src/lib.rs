//! Shared `ratatui` + `crossterm` terminal UI library for all four Pandora executables:
//! - `Pandora-57xx`
//! - `Pandora-Datron`
//! - `Pandora-3458A`
//! - `Pandora-PPA`
//!
//! Designed for headless SSH and local terminal operation with zero X11, Wayland, or OpenGL
//! dependencies while preserving Pandora's electrical metrology UX directives (`DESIGN.md` §4.2 &
//! §5.4): explicit hardware state truthfulness, amber/cyan source-vs-reference hierarchy,
//! concurrent embedded Web UI status visibility, and immediate Emergency Standby (`STBY` / `OFF`)
//! affordances.

pub use crossterm;
pub use ratatui;

pub mod config_form;
pub mod logs;
pub mod readouts;
pub mod shell;
pub mod sparkline;
pub mod table;
pub mod terminal;
pub mod theme;
pub mod widgets;

pub use config_form::{
    render_config_form, ConfigField, ConfigFieldKind, ConfigFormEvent, ConfigFormState,
};
pub use logs::{render_log_pane, LogEntryView, LogPaneState};
pub use readouts::{render_readout_deck, ReadoutCard, ReadoutRole};
pub use shell::{
    map_key_event, render_app_frame, TuiAction, TuiFrameModel, TuiShellState, TuiTab,
    TAB_CYCLE_NEXT,
};
pub use sparkline::{render_sparkline, SparklineSeries, SparklineSummary};
pub use table::{render_virtual_table, TuiTableColumn, TuiTableModel, TuiTableState};
pub use terminal::{is_interactive_tty, poll_key_event, render_to_test_buffer, TerminalSession};
pub use theme::{HardwareBadgeKind, TuiPalette};
pub use widgets::{cell_style, format_utc_hms, render_status_header, truncate_chars, HeaderStatus};

/// Approved plain-ASCII Pandora mark (`assets/branding/ascii/pandora.txt`) for monospaced TUI
/// splash/About/Help screens.
pub const PANDORA_ASCII_LOGO: &str = include_str!("../../../assets/branding/ascii/pandora.txt");

/// Compact single-line fallback banner when a terminal is too narrow or short for the full ASCII mark.
pub const PANDORA_COMPACT_BANNER: &str = "◆ PANDORA — Electrical Metrology Suite";

/// Returns the lines of the approved Pandora ASCII logo when it fits inside
/// `max_width × max_height`, or a compact branded banner on narrow/short terminals.
pub fn ascii_logo_lines(max_width: u16, max_height: u16) -> Vec<&'static str> {
    let lines: Vec<&'static str> = PANDORA_ASCII_LOGO.lines().collect();
    let logo_w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let logo_h = lines.len();
    if (max_width as usize) >= logo_w && (max_height as usize) >= logo_h {
        lines
    } else {
        vec![PANDORA_COMPACT_BANNER]
    }
}

#[cfg(test)]
mod branding_tests {
    use super::*;

    #[test]
    fn ascii_logo_uses_full_mark_when_space_allows_and_falls_back_when_narrow() {
        let full = ascii_logo_lines(80, 40);
        assert!(
            full.len() >= 25,
            "expected full ASCII logo on 80x40 terminal"
        );
        let narrow = ascii_logo_lines(40, 20);
        assert_eq!(narrow, vec![PANDORA_COMPACT_BANNER]);
    }
}
