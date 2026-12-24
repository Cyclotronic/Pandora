//! Semantic instrumentation color palette aligned with `DESIGN.md` §4.2.

use pandora_core::LogLevel;
use ratatui::style::{Color, Modifier, Style};
use serde::{Deserialize, Serialize};

/// Non-halation dark-mode charcoal & instrumentation RGB palette shared across Pandora TUI views.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TuiPalette {
    pub canvas_bg: Color,
    pub panel_bg: Color,
    pub active_bg: Color,
    pub border: Color,
    pub text_primary: Color,
    pub text_muted: Color,
    pub cyan_reference: Color,
    pub amber_source: Color,
    pub emerald_ok: Color,
    pub crimson_fault: Color,
}

impl Default for TuiPalette {
    fn default() -> Self {
        Self::METRIC_DARK
    }
}

impl TuiPalette {
    /// Default Pandora charcoal & semantic instrumentation palette (`DESIGN.md` §4.2).
    pub const METRIC_DARK: Self = Self {
        canvas_bg: Color::Rgb(0x12, 0x14, 0x17),
        panel_bg: Color::Rgb(0x1A, 0x1D, 0x23),
        active_bg: Color::Rgb(0x24, 0x29, 0x32),
        border: Color::Rgb(0x2E, 0x34, 0x40),
        text_primary: Color::Rgb(0xE5, 0xE9, 0xF0),
        text_muted: Color::Rgb(0x94, 0xA3, 0xB8),
        cyan_reference: Color::Rgb(0x38, 0xBD, 0xF8),
        amber_source: Color::Rgb(0xFB, 0xBF, 0x24),
        emerald_ok: Color::Rgb(0x34, 0xD3, 0x99),
        crimson_fault: Color::Rgb(0xF8, 0x71, 0x71),
    };

    pub const fn border_style(self) -> Style {
        Style::new().fg(self.border)
    }

    pub const fn active_border_style(self) -> Style {
        Style::new().fg(self.cyan_reference)
    }

    pub const fn canvas_style(self) -> Style {
        Style::new().fg(self.text_primary).bg(self.canvas_bg)
    }

    pub const fn panel_style(self) -> Style {
        Style::new().fg(self.text_primary).bg(self.panel_bg)
    }

    pub const fn muted_style(self) -> Style {
        Style::new().fg(self.text_muted)
    }

    pub const fn text_style(self) -> Style {
        Style::new().fg(self.text_primary)
    }

    pub const fn selected_row_style(self) -> Style {
        Style::new()
            .fg(self.text_primary)
            .bg(self.active_bg)
            .add_modifier(Modifier::BOLD)
    }

    pub const fn tab_active_style(self) -> Style {
        Style::new()
            .fg(self.canvas_bg)
            .bg(self.cyan_reference)
            .add_modifier(Modifier::BOLD)
    }

    pub const fn tab_inactive_style(self) -> Style {
        Style::new().fg(self.text_muted).bg(self.panel_bg)
    }

    pub const fn source_style(self) -> Style {
        Style::new()
            .fg(self.amber_source)
            .add_modifier(Modifier::BOLD)
    }

    pub const fn reference_style(self) -> Style {
        Style::new()
            .fg(self.cyan_reference)
            .add_modifier(Modifier::BOLD)
    }

    pub const fn ok_style(self) -> Style {
        Style::new()
            .fg(self.emerald_ok)
            .add_modifier(Modifier::BOLD)
    }

    pub const fn fault_style(self) -> Style {
        Style::new()
            .fg(self.crimson_fault)
            .add_modifier(Modifier::BOLD)
    }

    pub const fn badge_style(self, kind: HardwareBadgeKind) -> Style {
        match kind {
            HardwareBadgeKind::Standby => Style::new()
                .fg(self.text_primary)
                .bg(self.active_bg)
                .add_modifier(Modifier::BOLD),
            HardwareBadgeKind::Measuring => Style::new()
                .fg(self.canvas_bg)
                .bg(self.emerald_ok)
                .add_modifier(Modifier::BOLD),
            HardwareBadgeKind::Operate => Style::new()
                .fg(self.canvas_bg)
                .bg(self.amber_source)
                .add_modifier(Modifier::BOLD),
            HardwareBadgeKind::HighVoltage | HardwareBadgeKind::Fault => Style::new()
                .fg(self.canvas_bg)
                .bg(self.crimson_fault)
                .add_modifier(Modifier::BOLD),
            HardwareBadgeKind::Unknown => Style::new()
                .fg(self.amber_source)
                .bg(self.active_bg)
                .add_modifier(Modifier::BOLD),
        }
    }

    /// Maps a [`LogLevel`] to its semantic TUI foreground style.
    pub const fn log_level_style(self, level: LogLevel) -> Style {
        match level {
            LogLevel::Info => Style::new().fg(self.text_primary),
            LogLevel::Success => Style::new().fg(self.emerald_ok),
            LogLevel::Warn => Style::new().fg(self.amber_source),
            LogLevel::Error => Style::new()
                .fg(self.crimson_fault)
                .add_modifier(Modifier::BOLD),
        }
    }
}

/// Hardware state badge severity classification for truthful instrument bezels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HardwareBadgeKind {
    Standby,
    Measuring,
    Operate,
    HighVoltage,
    Fault,
    Unknown,
}
