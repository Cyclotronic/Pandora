//! Matched readout deck widget (`DESIGN.md` §4.1 & §4.2).
//!
//! Renders equal-height side-by-side instrument cards on standard terminals and gracefully stacks
//! or compacts cards on narrow terminals without panicking.

use crate::theme::{HardwareBadgeKind, TuiPalette};
use crate::widgets::truncate_chars;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use serde::{Deserialize, Serialize};

/// Semantic role of a readout card in the matched readout deck.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadoutRole {
    /// Amber source / calibrator / SMU forced output.
    Source,
    /// Cyan reference meter / DMM / transfer standard reading.
    Reference,
    /// Emerald environmental sensor (T / RH / P) reading.
    Environmental,
    /// Neutral status / campaign / topology card.
    Status,
}

/// Telemetry card rendered in the matched readout deck.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadoutCard {
    pub role: ReadoutRole,
    pub title: String,
    pub primary_value: String,
    pub unit: String,
    pub secondary_line: String,
    pub badge_label: String,
    pub badge_kind: HardwareBadgeKind,
    /// Optional high-voltage (`HV >100 V`) or compliance limit indicator.
    pub indicator: Option<String>,
}

impl ReadoutCard {
    /// Creates a new readout card with truthful default `STATE UNKNOWN` badge.
    pub fn new(role: ReadoutRole, title: impl Into<String>) -> Self {
        Self {
            role,
            title: title.into(),
            primary_value: "STATE UNKNOWN".to_string(),
            unit: String::new(),
            secondary_line: "Awaiting verified hardware readback".to_string(),
            badge_label: "STATE UNKNOWN".to_string(),
            badge_kind: HardwareBadgeKind::Unknown,
            indicator: None,
        }
    }

    pub fn with_reading(
        mut self,
        value: impl Into<String>,
        unit: impl Into<String>,
        secondary: impl Into<String>,
    ) -> Self {
        self.primary_value = value.into();
        self.unit = unit.into();
        self.secondary_line = secondary.into();
        self
    }

    pub fn with_badge(mut self, kind: HardwareBadgeKind, label: impl Into<String>) -> Self {
        self.badge_kind = kind;
        self.badge_label = label.into();
        self
    }

    pub fn with_indicator(mut self, indicator: impl Into<String>) -> Self {
        let s = indicator.into();
        self.indicator = if s.trim().is_empty() { None } else { Some(s) };
        self
    }
}

fn role_value_style(
    role: ReadoutRole,
    badge_kind: HardwareBadgeKind,
    palette: TuiPalette,
) -> Style {
    if badge_kind == HardwareBadgeKind::Unknown {
        return Style::new()
            .fg(palette.amber_source)
            .add_modifier(Modifier::BOLD);
    }
    if badge_kind == HardwareBadgeKind::Fault || badge_kind == HardwareBadgeKind::HighVoltage {
        return palette.fault_style();
    }
    match role {
        ReadoutRole::Source => palette.source_style(),
        ReadoutRole::Reference => palette.reference_style(),
        ReadoutRole::Environmental => palette.ok_style(),
        ReadoutRole::Status => Style::new()
            .fg(palette.text_primary)
            .add_modifier(Modifier::BOLD),
    }
}

fn render_single_card(frame: &mut Frame<'_>, area: Rect, card: &ReadoutCard, palette: TuiPalette) {
    if area.width < 4 || area.height == 0 {
        return;
    }

    let inner_w = area.width.saturating_sub(2) as usize;
    let value_with_unit = if card.unit.trim().is_empty() {
        card.primary_value.clone()
    } else {
        format!("{} {}", card.primary_value, card.unit)
    };

    if area.height < 3 {
        let compact = format!(
            "{}: {} [{}]{}",
            card.title,
            value_with_unit,
            card.badge_label,
            card.indicator
                .as_deref()
                .map(|i| format!(" !{i}"))
                .unwrap_or_default()
        );
        let line = Line::from(Span::styled(
            truncate_chars(&compact, area.width as usize),
            role_value_style(card.role, card.badge_kind, palette),
        ));
        frame.render_widget(Paragraph::new(line).style(palette.panel_style()), area);
        return;
    }

    let border_style = match card.badge_kind {
        HardwareBadgeKind::HighVoltage | HardwareBadgeKind::Fault => palette.fault_style(),
        HardwareBadgeKind::Unknown => Style::new().fg(palette.amber_source),
        _ => match card.role {
            ReadoutRole::Reference => palette.active_border_style(),
            _ => palette.border_style(),
        },
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .style(palette.panel_style());

    let mut header_spans = vec![
        Span::styled(
            truncate_chars(&card.title, inner_w.saturating_sub(14).max(6)),
            Style::new()
                .fg(palette.text_muted)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" {} ", card.badge_label),
            palette.badge_style(card.badge_kind),
        ),
    ];
    if let Some(ref ind) = card.indicator {
        header_spans.push(Span::raw(" "));
        header_spans.push(Span::styled(
            format!(" {ind} "),
            palette.badge_style(HardwareBadgeKind::HighVoltage),
        ));
    }

    let mut lines = Vec::new();
    let inner_h = area.height.saturating_sub(2);
    if inner_h >= 2 {
        lines.push(Line::from(header_spans));
    }
    lines.push(Line::from(Span::styled(
        truncate_chars(&value_with_unit, inner_w.max(1)),
        role_value_style(card.role, card.badge_kind, palette),
    )));
    if inner_h >= 3 {
        lines.push(Line::from(Span::styled(
            truncate_chars(&card.secondary_line, inner_w.max(1)),
            palette.muted_style(),
        )));
    }

    let widget = Paragraph::new(lines).block(block);
    frame.render_widget(widget, area);
}

/// Renders a matched readout deck of equal-height cards side by side on wide terminals,
/// gracefully stacking or compacting on narrow/short terminals without panicking.
pub fn render_readout_deck(
    frame: &mut Frame<'_>,
    area: Rect,
    cards: &[ReadoutCard],
    palette: TuiPalette,
) {
    if cards.is_empty() || area.width < 4 || area.height == 0 {
        return;
    }

    let n = cards.len();
    let min_side_by_side_width = 20u16;
    let can_side_by_side =
        area.height >= 4 && area.width >= (n as u16).saturating_mul(min_side_by_side_width);

    if can_side_by_side {
        let constraints: Vec<Constraint> = (0..n).map(|_| Constraint::Fill(1)).collect();
        let chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(area);
        for (card, chunk) in cards.iter().zip(chunks.iter()) {
            render_single_card(frame, *chunk, card, palette);
        }
        return;
    }

    // Stack vertically when narrow; if height allows >= 3 lines per card, each gets its own bordered card.
    if area.height >= (n as u16).saturating_mul(3) {
        let constraints: Vec<Constraint> = (0..n).map(|_| Constraint::Fill(1)).collect();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        for (card, chunk) in cards.iter().zip(chunks.iter()) {
            render_single_card(frame, *chunk, card, palette);
        }
        return;
    }

    // Ultra-compact fallback for very tight viewports (e.g. 40x14 overview): single bordered block
    // with one line per card.
    if area.height >= 3 {
        let block = Block::default()
            .title(" Readouts ")
            .borders(Borders::ALL)
            .border_style(palette.border_style())
            .style(palette.panel_style());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let max_lines = inner.height as usize;
        let inner_w = inner.width as usize;
        let lines: Vec<Line<'_>> = cards
            .iter()
            .take(max_lines)
            .map(|c| {
                let val = if c.unit.trim().is_empty() {
                    c.primary_value.clone()
                } else {
                    format!("{} {}", c.primary_value, c.unit)
                };
                let ind = c
                    .indicator
                    .as_deref()
                    .map(|s| format!(" [{s}]"))
                    .unwrap_or_default();
                Line::from(vec![
                    Span::styled(
                        truncate_chars(&format!("{}: ", c.title), inner_w / 3),
                        palette.muted_style(),
                    ),
                    Span::styled(
                        truncate_chars(&format!("{val} ({}){ind}", c.badge_label), inner_w),
                        role_value_style(c.role, c.badge_kind, palette),
                    ),
                ])
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), inner);
    } else {
        let constraints: Vec<Constraint> = (0..n).map(|_| Constraint::Length(1)).collect();
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        for (card, chunk) in cards.iter().zip(chunks.iter()) {
            render_single_card(frame, *chunk, card, palette);
        }
    }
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
    fn readout_deck_renders_source_reference_and_hv_indicator_side_by_side() {
        let cards = vec![
            ReadoutCard::new(ReadoutRole::Source, "Fluke 5720A")
                .with_reading("+1000.000 0", "V", "Range: 1100V | 4W Sense")
                .with_badge(HardwareBadgeKind::HighVoltage, "OPERATE")
                .with_indicator("HV >100 V"),
            ReadoutCard::new(ReadoutRole::Reference, "HP 3458A")
                .with_reading("+999.999 81", "V", "Mean: +999.9998V | NPLC 100")
                .with_badge(HardwareBadgeKind::Measuring, "MEASURING"),
            ReadoutCard::new(ReadoutRole::Status, "Campaign")
                .with_reading("Verification", "45%", "12/26 points complete")
                .with_badge(HardwareBadgeKind::Measuring, "RUNNING"),
        ];

        let buf = render_to_test_buffer(120, 6, |frame| {
            render_readout_deck(frame, frame.area(), &cards, TuiPalette::METRIC_DARK);
        });
        let text = buffer_text(&buf);
        assert!(text.contains("Fluke 5720A"));
        assert!(text.contains("+1000.000 0 V"));
        assert!(text.contains("HV >100 V"));
        assert!(text.contains("HP 3458A"));
        assert!(text.contains("+999.999 81 V"));
        assert!(text.contains("Verification"));
    }

    #[test]
    fn readout_deck_gracefully_handles_narrow_and_tiny_viewports() {
        let cards = vec![
            ReadoutCard::new(ReadoutRole::Source, "Source"),
            ReadoutCard::new(ReadoutRole::Reference, "Reference"),
            ReadoutCard::new(ReadoutRole::Environmental, "Ambient")
                .with_reading("23.15", "°C", "RH 44.5% | 1013.2 hPa")
                .with_badge(HardwareBadgeKind::Standby, "OK"),
        ];

        // Narrow stacked viewport
        let buf_narrow = render_to_test_buffer(40, 10, |frame| {
            render_readout_deck(frame, frame.area(), &cards, TuiPalette::METRIC_DARK);
        });
        let narrow_text = buffer_text(&buf_narrow);
        assert!(narrow_text.contains("STATE UNKNOWN"));
        assert!(narrow_text.contains("23.15"));

        // Ultra-compact height
        let buf_compact = render_to_test_buffer(40, 5, |frame| {
            render_readout_deck(frame, frame.area(), &cards, TuiPalette::METRIC_DARK);
        });
        assert!(buffer_text(&buf_compact).contains("Readouts"));

        // Degenerate zero/tiny areas do not panic
        let _ = render_to_test_buffer(3, 2, |frame| {
            render_readout_deck(frame, frame.area(), &cards, TuiPalette::METRIC_DARK);
        });
    }
}
