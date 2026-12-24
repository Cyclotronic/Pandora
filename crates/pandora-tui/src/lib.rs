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

pub mod logs;
pub mod readouts;
pub mod shell;
pub mod sparkline;
pub mod table;
pub mod terminal;
pub mod theme;
pub mod widgets;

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
