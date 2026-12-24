//! Uncapped scrollable activity & GPIB I/O log pane (`DESIGN.md` §1 & §4.1).
//!
//! Entries are expected in chronological order (oldest first, newest at the tail). By default
//! [`LogPaneState`] follows the tail (`follow_tail = true`); scrolling up automatically pauses
//! tail-follow so operators can inspect historical bus frames without fighting incoming traffic.

use crate::theme::TuiPalette;
use crate::widgets::{format_utc_hms, truncate_chars};
use chrono::{DateTime, Utc};
use pandora_core::LogLevel;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use serde::{Deserialize, Serialize};

/// Single log or bus-trace row rendered by [`render_log_pane`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntryView {
    pub timestamp: DateTime<Utc>,
    pub level: LogLevel,
    pub tag: String,
    pub message: String,
}

impl LogEntryView {
    pub fn new(
        timestamp: DateTime<Utc>,
        level: LogLevel,
        tag: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            timestamp,
            level,
            tag: tag.into(),
            message: message.into(),
        }
    }
}

/// Interactive scroll, tail-follow, and filter state for [`render_log_pane`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogPaneState {
    pub follow_tail: bool,
    pub scroll_offset: usize,
    pub filter_text: String,
    pub min_level: Option<LogLevel>,
    #[serde(skip)]
    pub last_total_filtered: usize,
    #[serde(skip)]
    pub last_viewport_rows: usize,
}

impl Default for LogPaneState {
    fn default() -> Self {
        Self {
            follow_tail: true,
            scroll_offset: 0,
            filter_text: String::new(),
            min_level: None,
            last_total_filtered: 0,
            last_viewport_rows: 10,
        }
    }
}

fn level_rank(level: LogLevel) -> u8 {
    match level {
        LogLevel::Info => 0,
        LogLevel::Success => 1,
        LogLevel::Warn => 2,
        LogLevel::Error => 3,
    }
}

impl LogPaneState {
    pub fn matches(&self, entry: &LogEntryView) -> bool {
        if let Some(min_lvl) = self.min_level {
            if level_rank(entry.level) < level_rank(min_lvl) {
                return false;
            }
        }
        let q = self.filter_text.trim();
        if !q.is_empty() {
            let ql = q.to_ascii_lowercase();
            let hit = entry.tag.to_ascii_lowercase().contains(&ql)
                || entry.message.to_ascii_lowercase().contains(&ql);
            if !hit {
                return false;
            }
        }
        true
    }

    /// Scrolls up by `lines` and pauses automatic tail-follow.
    pub fn scroll_up(&mut self, lines: usize) {
        self.follow_tail = false;
        self.scroll_offset = self.scroll_offset.saturating_sub(lines.max(1));
    }

    /// Scrolls down by `lines`, re-engaging `follow_tail` once the bottom is reached.
    pub fn scroll_down(&mut self, lines: usize) {
        let max_off = self
            .last_total_filtered
            .saturating_sub(self.last_viewport_rows.max(1));
        self.scroll_offset = self.scroll_offset.saturating_add(lines.max(1)).min(max_off);
        if self.scroll_offset >= max_off {
            self.follow_tail = true;
        }
    }

    pub fn page_up(&mut self) {
        let step = self.last_viewport_rows.max(1);
        self.scroll_up(step);
    }

    pub fn page_down(&mut self) {
        let step = self.last_viewport_rows.max(1);
        self.scroll_down(step);
    }

    pub fn toggle_follow(&mut self) {
        self.follow_tail = !self.follow_tail;
        if self.follow_tail {
            self.jump_to_tail();
        }
    }

    pub fn jump_to_tail(&mut self) {
        self.follow_tail = true;
        self.scroll_offset = self
            .last_total_filtered
            .saturating_sub(self.last_viewport_rows.max(1));
    }
}

/// Renders an uncapped scrollable activity / GPIB I/O log pane into `area`.
pub fn render_log_pane(
    frame: &mut Frame<'_>,
    area: Rect,
    entries: &[LogEntryView],
    state: &mut LogPaneState,
    palette: TuiPalette,
) {
    if area.width < 6 || area.height < 3 {
        return;
    }

    let inner_h = area.height.saturating_sub(2) as usize;
    let inner_w = area.width.saturating_sub(2) as usize;
    let viewport = inner_h.max(1);

    let filtered: Vec<&LogEntryView> = entries.iter().filter(|e| state.matches(e)).collect();
    let total = filtered.len();
    state.last_total_filtered = total;
    state.last_viewport_rows = viewport;

    let max_offset = total.saturating_sub(viewport);
    if state.follow_tail || state.scroll_offset > max_offset {
        state.scroll_offset = max_offset;
    }

    let status_tag = if state.follow_tail {
        format!("FOLLOW {total}")
    } else {
        format!("PAUSED {}/{total}", state.scroll_offset + 1)
    };
    let filter_note = if state.filter_text.trim().is_empty() {
        String::new()
    } else {
        format!(" filter='{}'", state.filter_text.trim())
    };
    let title = format!(" Activity & I/O Log [{status_tag}{filter_note}] ");

    let block = Block::default()
        .title(truncate_chars(&title, inner_w))
        .borders(Borders::ALL)
        .border_style(palette.border_style())
        .style(palette.panel_style());

    if filtered.is_empty() {
        let p = Paragraph::new(truncate_chars("(No log entries)", inner_w))
            .style(palette.muted_style())
            .block(block);
        frame.render_widget(p, area);
        return;
    }

    let end = (state.scroll_offset + viewport).min(total);
    let lines: Vec<Line<'_>> = filtered[state.scroll_offset..end]
        .iter()
        .map(|entry| {
            let ts = format_utc_hms(entry.timestamp);
            let tag = if entry.tag.trim().is_empty() {
                String::new()
            } else {
                format!("[{}] ", entry.tag)
            };
            let prefix_len = ts.chars().count() + 1 + tag.chars().count();
            let msg_budget = inner_w.saturating_sub(prefix_len);
            let tag_style = match entry.level {
                LogLevel::Error => palette.fault_style(),
                LogLevel::Warn => palette.source_style(),
                LogLevel::Success => palette.ok_style(),
                LogLevel::Info => Style::new()
                    .fg(palette.cyan_reference)
                    .add_modifier(Modifier::BOLD),
            };
            Line::from(vec![
                Span::styled(format!("{ts} "), palette.muted_style()),
                Span::styled(tag, tag_style),
                Span::styled(
                    truncate_chars(&entry.message, msg_budget),
                    palette.log_level_style(entry.level),
                ),
            ])
        })
        .collect();

    let widget = Paragraph::new(lines).block(block);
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
    fn log_pane_follows_tail_by_default_and_pauses_on_scroll_up() {
        let now = Utc::now();
        let entries: Vec<LogEntryView> = (0..40)
            .map(|i| LogEntryView::new(now, LogLevel::Info, "TX", format!("CMD_{i:03}")))
            .collect();
        let mut state = LogPaneState::default();
        assert!(state.follow_tail);

        let buf_tail = render_to_test_buffer(60, 8, |frame| {
            render_log_pane(
                frame,
                frame.area(),
                &entries,
                &mut state,
                TuiPalette::METRIC_DARK,
            );
        });
        let text_tail = buffer_text(&buf_tail);
        assert!(text_tail.contains("CMD_039"), "tail entry must be visible");
        assert!(!text_tail.contains("CMD_000"));
        assert!(text_tail.contains("FOLLOW 40"));

        // Scroll up pauses tail follow
        state.scroll_up(20);
        assert!(!state.follow_tail);
        let buf_paused = render_to_test_buffer(60, 8, |frame| {
            render_log_pane(
                frame,
                frame.area(),
                &entries,
                &mut state,
                TuiPalette::METRIC_DARK,
            );
        });
        let text_paused = buffer_text(&buf_paused);
        assert!(text_paused.contains("PAUSED"));
        assert!(!text_paused.contains("CMD_039"));

        // Toggle follow snaps back to tail
        state.toggle_follow();
        assert!(state.follow_tail);
        let buf_resumed = render_to_test_buffer(60, 8, |frame| {
            render_log_pane(
                frame,
                frame.area(),
                &entries,
                &mut state,
                TuiPalette::METRIC_DARK,
            );
        });
        assert!(buffer_text(&buf_resumed).contains("CMD_039"));
    }

    #[test]
    fn log_pane_filters_by_level_and_text_without_losing_uncapped_history() {
        let now = Utc::now();
        let entries = vec![
            LogEntryView::new(now, LogLevel::Info, "BUS", "Routine poll"),
            LogEntryView::new(now, LogLevel::Warn, "THP", "Temp drift +0.8 C"),
            LogEntryView::new(now, LogLevel::Error, "GPIB", "Timeout waiting EOI"),
        ];
        let mut state = LogPaneState {
            min_level: Some(LogLevel::Warn),
            filter_text: "eoi".to_string(),
            ..Default::default()
        };
        let buf = render_to_test_buffer(70, 6, |frame| {
            render_log_pane(
                frame,
                frame.area(),
                &entries,
                &mut state,
                TuiPalette::METRIC_DARK,
            );
        });
        let text = buffer_text(&buf);
        assert!(text.contains("Timeout waiting EOI"));
        assert!(!text.contains("Routine poll"));
        assert!(!text.contains("Temp drift"));
    }
}
