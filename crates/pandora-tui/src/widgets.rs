//! Shared TUI status header and base layout widgets.
//!
//! Phase 2b extends this module with full matched readout decks, virtualized tables, uncapped log
//! panes, and sparkline charts across all four Pandora executables.

use crate::theme::{HardwareBadgeKind, TuiPalette};
use chrono::{DateTime, Utc};
use pandora_datavisualization::{Cell, CellKind};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use serde::{Deserialize, Serialize};

/// Top command/status bar metadata shared by all Pandora TUI shells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeaderStatus {
    pub app_title: String,
    pub hardware_state_label: String,
    pub hardware_badge: HardwareBadgeKind,
    pub web_url: Option<String>,
    pub emergency_hint: String,
}

/// Formats a UTC timestamp for compact TUI log/header display (`HH:MM:SS`).
pub fn format_utc_hms(ts: DateTime<Utc>) -> String {
    ts.format("%H:%M:%S").to_string()
}

/// Truncates a string to at most `max_chars` Unicode scalar values, appending `…` if truncated.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let mut out: String = s.chars().take(max_chars - 1).collect();
    out.push('…');
    out
}

/// Maps a renderer-independent [`Cell`] to its semantic TUI foreground style.
pub fn cell_style(cell: &Cell, palette: TuiPalette) -> Style {
    match cell.kind {
        CellKind::Empty => Style::new().fg(palette.text_muted),
        CellKind::Number { .. } | CellKind::Compound { .. } => {
            Style::new().fg(palette.cyan_reference)
        }
        CellKind::Text => Style::new().fg(palette.text_primary),
    }
}

impl HeaderStatus {
    pub fn new(app_title: impl Into<String>) -> Self {
        Self {
            app_title: app_title.into(),
            hardware_state_label: "STATE UNKNOWN".to_string(),
            hardware_badge: HardwareBadgeKind::Unknown,
            web_url: None,
            emergency_hint: "[Esc] EMERGENCY STBY".to_string(),
        }
    }
}

/// Renders the top command/status header into `area`.
pub fn render_status_header(
    frame: &mut Frame<'_>,
    area: Rect,
    status: &HeaderStatus,
    palette: TuiPalette,
) {
    let web_span = match &status.web_url {
        Some(url) => Span::styled(format!("  Web: {url}"), Style::new().fg(palette.emerald_ok)),
        None => Span::styled("  Web: OFF", Style::new().fg(palette.text_muted)),
    };

    let line = Line::from(vec![
        Span::styled(
            format!(" {} ", status.app_title),
            Style::new().fg(palette.text_primary),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" {} ", status.hardware_state_label),
            palette.badge_style(status.hardware_badge),
        ),
        web_span,
        Span::raw("  "),
        Span::styled(&status.emergency_hint, palette.fault_style()),
    ]);

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(palette.border_style())
        .style(Style::new().bg(palette.panel_bg));

    let widget = Paragraph::new(line).block(block);
    frame.render_widget(widget, area);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::render_to_test_buffer;

    fn buffer_text(buf: &ratatui::buffer::Buffer) -> String {
        let mut out = String::new();
        for y in 0..buf.area.height {
            for x in 0..buf.area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn status_header_renders_truthful_default_state_and_web_status() {
        let mut status = HeaderStatus::new("Pandora-57xx");
        status.web_url = Some("http://127.0.0.1:6380".to_string());

        let buf = render_to_test_buffer(100, 3, |frame| {
            render_status_header(frame, frame.area(), &status, TuiPalette::METRIC_DARK);
        });
        let rendered = buffer_text(&buf);
        assert!(rendered.contains("Pandora-57xx"), "missing app title");
        assert!(rendered.contains("STATE UNKNOWN"), "missing hardware state");
        assert!(
            rendered.contains("http://127.0.0.1:6380"),
            "missing web URL"
        );
        assert!(
            rendered.contains("EMERGENCY STBY"),
            "missing emergency standby hint"
        );
    }

    #[test]
    fn status_header_handles_narrow_viewport_without_panicking() {
        let status = HeaderStatus::new("Pandora-PPA");
        let buf = render_to_test_buffer(24, 3, |frame| {
            render_status_header(frame, frame.area(), &status, TuiPalette::METRIC_DARK);
        });
        let rendered = buffer_text(&buf);
        assert!(rendered.contains("Pandora-PPA"));
    }
}
