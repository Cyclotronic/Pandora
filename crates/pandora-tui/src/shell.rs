//! Shared multi-tab TUI application shell, frame composition, and keymap.
//!
//! Used by all four standalone Pandora executables (`Pandora-57xx`, `Pandora-Datron`,
//! `Pandora-3458A`, and `Pandora-PPA`).

use crate::config_form::{render_config_form, ConfigField, ConfigFormState};
use crate::logs::{render_log_pane, LogEntryView, LogPaneState};
use crate::readouts::{render_readout_deck, ReadoutCard};
use crate::sparkline::{render_sparkline, SparklineSeries};
use crate::table::{render_virtual_table, TuiTableModel, TuiTableState};
use crate::theme::TuiPalette;
use crate::widgets::{render_status_header, truncate_chars, HeaderStatus};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use serde::{Deserialize, Serialize};

/// Sentinel tab index produced by [`map_key_event`] for `Tab` (cycle to next tab).
pub const TAB_CYCLE_NEXT: usize = usize::MAX;

/// Workspace tabs shared by all Pandora TUI shells.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TuiTab {
    #[default]
    Overview,
    Table,
    Logs,
    Plots,
    Config,
}

impl TuiTab {
    pub const ALL: [Self; 5] = [
        Self::Overview,
        Self::Table,
        Self::Logs,
        Self::Plots,
        Self::Config,
    ];

    pub const fn index(self) -> usize {
        match self {
            Self::Overview => 0,
            Self::Table => 1,
            Self::Logs => 2,
            Self::Plots => 3,
            Self::Config => 4,
        }
    }

    pub const fn from_index(idx: usize) -> Self {
        match idx % 5 {
            1 => Self::Table,
            2 => Self::Logs,
            3 => Self::Plots,
            4 => Self::Config,
            _ => Self::Overview,
        }
    }

    pub const fn next(self) -> Self {
        Self::from_index(self.index() + 1)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "1:Overview",
            Self::Table => "2:Table",
            Self::Logs => "3:Logs",
            Self::Plots => "4:Plots",
            Self::Config => "5:Config",
        }
    }
}

/// High-level operator action mapped from a keyboard event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TuiAction {
    Quit,
    EmergencyStandby,
    StartOrRun,
    PauseOrResume,
    Stop,
    SwitchTab(usize),
    NavUp,
    NavDown,
    PageUp,
    PageDown,
    ToggleFollow,
    Help,
    None,
}

/// Pure keymap function shared by all four Pandora TUI executables.
///
/// Key release events map to [`TuiAction::None`].
pub fn map_key_event(key: KeyEvent) -> TuiAction {
    if key.kind == KeyEventKind::Release {
        return TuiAction::None;
    }

    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('c') | KeyCode::Char('C') => TuiAction::Quit,
            KeyCode::Char('e') | KeyCode::Char('E') => TuiAction::EmergencyStandby,
            _ => TuiAction::None,
        };
    }

    match key.code {
        KeyCode::Esc => TuiAction::EmergencyStandby,
        KeyCode::Char('q') | KeyCode::Char('Q') => TuiAction::Quit,
        KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Char('r') | KeyCode::Char('R') => {
            TuiAction::StartOrRun
        }
        KeyCode::Char('p') | KeyCode::Char('P') => TuiAction::PauseOrResume,
        KeyCode::Char('x') | KeyCode::Char('X') => TuiAction::Stop,
        KeyCode::Char('1') => TuiAction::SwitchTab(0),
        KeyCode::Char('2') => TuiAction::SwitchTab(1),
        KeyCode::Char('3') => TuiAction::SwitchTab(2),
        KeyCode::Char('4') => TuiAction::SwitchTab(3),
        KeyCode::Char('5') => TuiAction::SwitchTab(4),
        KeyCode::Tab => TuiAction::SwitchTab(TAB_CYCLE_NEXT),
        KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => TuiAction::NavUp,
        KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => TuiAction::NavDown,
        KeyCode::PageUp => TuiAction::PageUp,
        KeyCode::PageDown => TuiAction::PageDown,
        KeyCode::Char('f') | KeyCode::Char('F') => TuiAction::ToggleFollow,
        KeyCode::Char('?') | KeyCode::Char('h') | KeyCode::Char('H') | KeyCode::F(1) => {
            TuiAction::Help
        }
        _ => TuiAction::None,
    }
}

/// Renderer-independent frame data consumed by [`render_app_frame`].
#[derive(Debug, Clone)]
pub struct TuiFrameModel {
    pub header: HeaderStatus,
    pub status_banner: String,
    pub progress: Option<(f32, String)>,
    pub readouts: Vec<ReadoutCard>,
    pub sparklines: Vec<SparklineSeries>,
    pub table: TuiTableModel,
    pub logs: Vec<LogEntryView>,
    pub config_fields: Vec<ConfigField>,
    pub extra_footer_hint: Option<String>,
}

/// Mutable UI interaction state persisted across TUI frames.
#[derive(Debug, Clone, Default)]
pub struct TuiShellState {
    pub active_tab: TuiTab,
    pub table_state: TuiTableState,
    pub log_state: LogPaneState,
    pub config_state: ConfigFormState,
    pub show_help: bool,
    pub last_feedback: String,
}

impl TuiShellState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Applies local navigation, tab switching, log follow, and help actions to the shell state.
    /// Returns `true` if the action was a shell-local UI action.
    pub fn apply_action(&mut self, action: TuiAction) -> bool {
        match action {
            TuiAction::SwitchTab(idx) => {
                self.show_help = false;
                self.active_tab = if idx == TAB_CYCLE_NEXT {
                    self.active_tab.next()
                } else {
                    TuiTab::from_index(idx)
                };
                self.last_feedback = format!("Tab: {}", self.active_tab.label());
                true
            }
            TuiAction::ToggleFollow => {
                self.log_state.toggle_follow();
                self.last_feedback = if self.log_state.follow_tail {
                    "Log tail follow: ON".to_string()
                } else {
                    "Log tail follow: PAUSED".to_string()
                };
                true
            }
            TuiAction::Help => {
                self.show_help = !self.show_help;
                true
            }
            TuiAction::NavUp => {
                match self.active_tab {
                    TuiTab::Logs => self.log_state.scroll_up(1),
                    _ => self.table_state.select_prev(),
                }
                true
            }
            TuiAction::NavDown => {
                match self.active_tab {
                    TuiTab::Logs => self.log_state.scroll_down(1),
                    _ => self.table_state.select_next(),
                }
                true
            }
            TuiAction::PageUp => {
                match self.active_tab {
                    TuiTab::Logs => self.log_state.page_up(),
                    _ => self.table_state.page_up(0),
                }
                true
            }
            TuiAction::PageDown => {
                match self.active_tab {
                    TuiTab::Logs => self.log_state.page_down(),
                    _ => self.table_state.page_down(0),
                }
                true
            }
            _ => false,
        }
    }
}

fn render_tab_bar(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &TuiFrameModel,
    state: &TuiShellState,
    palette: TuiPalette,
) {
    if area.width < 4 || area.height == 0 {
        return;
    }
    let mut spans = Vec::new();
    for tab in TuiTab::ALL {
        let st = if tab == state.active_tab && !state.show_help {
            palette.tab_active_style()
        } else {
            palette.tab_inactive_style()
        };
        spans.push(Span::styled(format!(" {} ", tab.label()), st));
        spans.push(Span::raw(" "));
    }
    if let Some((frac, ref label)) = model.progress {
        spans.push(Span::styled(
            format!("| {:.0}% {} ", frac.clamp(0.0, 1.0) * 100.0, label),
            palette.reference_style(),
        ));
    } else if !model.status_banner.is_empty() {
        spans.push(Span::styled(
            format!("| {}", model.status_banner),
            palette.muted_style(),
        ));
    }
    let line = Line::from(spans);
    frame.render_widget(Paragraph::new(line).style(palette.panel_style()), area);
}

fn render_help_view(frame: &mut Frame<'_>, area: Rect, palette: TuiPalette) {
    let keymap_lines = vec![
        Line::from(Span::styled(
            "Pandora Terminal UI Keymap",
            palette.reference_style().add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
        Line::from("  Esc / Ctrl+E     Emergency Standby (STBY / Outputs OFF)"),
        Line::from("  s / r            Start campaign / Run sweep or monitor"),
        Line::from("  p                Pause or Resume active campaign"),
        Line::from("  x                Stop active operation"),
        Line::from(
            "  1..5 / Tab       Switch workspace tab (Overview / Table / Logs / Plots / Config)",
        ),
        Line::from("  Left/Right/Enter Edit settings in 5:Config (Ctrl+S saves to disk)"),
        Line::from("  Up / Down / j/k  Navigate table rows or scroll logs"),
        Line::from("  PgUp / PgDn      Page up / down"),
        Line::from("  f                Toggle log tail-follow"),
        Line::from("  ? / h / F1       Toggle this help view"),
        Line::from("  q / Ctrl+C       Quit TUI cleanly (stops Web UI & parks hardware)"),
    ];
    let block = Block::default()
        .title(" About & Help ")
        .borders(Borders::ALL)
        .border_style(palette.active_border_style())
        .style(palette.panel_style());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let full_logo = crate::ascii_logo_lines(inner.width.saturating_sub(62), inner.height);
    if full_logo.len() > 1 && inner.width >= 120 {
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Min(58), Constraint::Length(60)])
            .split(inner);
        frame.render_widget(Paragraph::new(keymap_lines), cols[0]);
        let logo_lines: Vec<Line<'_>> = full_logo
            .into_iter()
            .map(|l| Line::from(Span::styled(l, palette.source_style())))
            .collect();
        frame.render_widget(Paragraph::new(logo_lines), cols[1]);
    } else {
        let mut lines = vec![
            Line::from(Span::styled(
                crate::PANDORA_COMPACT_BANNER,
                palette.source_style().add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
        ];
        lines.extend(keymap_lines);
        frame.render_widget(Paragraph::new(lines), inner);
    }
}

fn render_plots_grid(
    frame: &mut Frame<'_>,
    area: Rect,
    sparklines: &[SparklineSeries],
    palette: TuiPalette,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }
    if sparklines.is_empty() {
        let block = Block::default()
            .title(" Live Sparklines ")
            .borders(Borders::ALL)
            .border_style(palette.border_style())
            .style(palette.panel_style());
        frame.render_widget(
            Paragraph::new("No measurement series available yet")
                .style(palette.muted_style())
                .block(block),
            area,
        );
        return;
    }

    let shown = &sparklines[..sparklines.len().min(4)];
    if shown.len() >= 2 && area.width >= 60 && area.height < 12 {
        let constraints: Vec<Constraint> = shown.iter().map(|_| Constraint::Fill(1)).collect();
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(constraints)
            .split(area);
        for (series, rect) in shown.iter().zip(cols.iter()) {
            render_sparkline(frame, *rect, series, palette);
        }
    } else {
        let constraints: Vec<Constraint> = shown.iter().map(|_| Constraint::Fill(1)).collect();
        let rows = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);
        for (series, rect) in shown.iter().zip(rows.iter()) {
            render_sparkline(frame, *rect, series, palette);
        }
    }
}

fn render_overview_workspace(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &TuiFrameModel,
    state: &mut TuiShellState,
    palette: TuiPalette,
) {
    if area.width < 4 || area.height < 3 {
        return;
    }

    let deck_h = if model.readouts.is_empty() {
        0
    } else if area.width < 60 {
        (model.readouts.len() as u16 * 3).min(area.height.saturating_sub(3).max(3))
    } else {
        5.min(area.height)
    };

    if area.height <= deck_h + 2 {
        render_readout_deck(frame, area, &model.readouts, palette);
        return;
    }

    let v_chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(deck_h), Constraint::Min(3)])
        .split(area);

    render_readout_deck(frame, v_chunks[0], &model.readouts, palette);

    let lower = v_chunks[1];
    if lower.width >= 80 && lower.height >= 10 {
        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
            .split(lower);

        let left_v = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(5), Constraint::Min(4)])
            .split(h_chunks[0]);

        if let Some(first_spark) = model.sparklines.first() {
            render_sparkline(frame, left_v[0], first_spark, palette);
        } else {
            render_plots_grid(frame, left_v[0], &model.sparklines, palette);
        }
        render_virtual_table(
            frame,
            left_v[1],
            &model.table,
            &mut state.table_state,
            palette,
        );
        render_log_pane(
            frame,
            h_chunks[1],
            &model.logs,
            &mut state.log_state,
            palette,
        );
    } else if lower.height >= 7 {
        let split = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Fill(1), Constraint::Fill(1)])
            .split(lower);
        if let Some(first_spark) = model.sparklines.first() {
            render_sparkline(frame, split[0], first_spark, palette);
        } else {
            render_virtual_table(
                frame,
                split[0],
                &model.table,
                &mut state.table_state,
                palette,
            );
        }
        render_log_pane(frame, split[1], &model.logs, &mut state.log_state, palette);
    } else {
        render_log_pane(frame, lower, &model.logs, &mut state.log_state, palette);
    }
}

fn render_footer(
    frame: &mut Frame<'_>,
    area: Rect,
    model: &TuiFrameModel,
    state: &TuiShellState,
    palette: TuiPalette,
) {
    if area.width < 4 || area.height == 0 {
        return;
    }
    let legend = "[Esc] STBY  [s/r] Start  [p] Pause  [x] Stop  [1-5/Tab] Tabs  [f] Follow  [?] Help  [q] Quit";
    let mut text = legend.to_string();
    if let Some(ref extra) = model.extra_footer_hint {
        text.push_str("  |  ");
        text.push_str(extra);
    }
    if !state.last_feedback.is_empty() {
        text.push_str("  |  ");
        text.push_str(&state.last_feedback);
    }
    let line = Line::from(Span::styled(
        truncate_chars(&text, area.width as usize),
        palette.muted_style(),
    ));
    frame.render_widget(Paragraph::new(line).style(palette.panel_style()), area);
}

/// Renders the complete multi-tab Pandora TUI frame into `frame`.
pub fn render_app_frame(
    frame: &mut Frame<'_>,
    model: &TuiFrameModel,
    state: &mut TuiShellState,
    palette: TuiPalette,
) {
    let area = frame.area();
    if area.width < 4 || area.height < 4 {
        return;
    }

    frame.render_widget(Block::default().style(palette.canvas_style()), area);

    let header_h = if area.height >= 10 { 3 } else { 1 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_h),
            Constraint::Length(1),
            Constraint::Min(3),
            Constraint::Length(1),
        ])
        .split(area);

    render_status_header(frame, chunks[0], &model.header, palette);
    render_tab_bar(frame, chunks[1], model, state, palette);

    if state.show_help {
        render_help_view(frame, chunks[2], palette);
    } else {
        match state.active_tab {
            TuiTab::Overview => {
                render_overview_workspace(frame, chunks[2], model, state, palette);
            }
            TuiTab::Table => {
                render_virtual_table(
                    frame,
                    chunks[2],
                    &model.table,
                    &mut state.table_state,
                    palette,
                );
            }
            TuiTab::Logs => {
                render_log_pane(frame, chunks[2], &model.logs, &mut state.log_state, palette);
            }
            TuiTab::Plots => {
                render_plots_grid(frame, chunks[2], &model.sparklines, palette);
            }
            TuiTab::Config => {
                render_config_form(
                    frame,
                    chunks[2],
                    &model.config_fields,
                    &mut state.config_state,
                    palette,
                );
            }
        }
    }

    render_footer(frame, chunks[3], model, state, palette);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::readouts::ReadoutRole;
    use crate::table::TuiTableColumn;
    use crate::terminal::render_to_test_buffer;
    use crate::theme::HardwareBadgeKind;
    use chrono::Utc;
    use pandora_core::LogLevel;
    use pandora_datavisualization::Cell;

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

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn sample_model() -> TuiFrameModel {
        let mut header = HeaderStatus::new("Pandora-57xx");
        header.hardware_state_label = "STANDBY".to_string();
        header.hardware_badge = HardwareBadgeKind::Standby;
        header.web_url = Some("http://127.0.0.1:6380".to_string());

        TuiFrameModel {
            header,
            status_banner: "Ready".to_string(),
            progress: Some((0.5, "Verification 12/24".to_string())),
            readouts: vec![
                ReadoutCard::new(ReadoutRole::Source, "Fluke 5720A")
                    .with_reading("+10.000 000", "V", "Range: 11V | 4W")
                    .with_badge(HardwareBadgeKind::Standby, "STANDBY"),
                ReadoutCard::new(ReadoutRole::Reference, "HP 3458A")
                    .with_reading("+10.000 002", "V", "NPLC 100 | 0.12 ppm")
                    .with_badge(HardwareBadgeKind::Measuring, "MEASURING"),
            ],
            sparklines: vec![SparklineSeries::new(
                "Error (ppm)",
                "ppm",
                vec![0.1, -0.2, 0.3, 0.05],
            )],
            table: TuiTableModel::new(
                "Results",
                vec![
                    TuiTableColumn::new("Point", 12),
                    TuiTableColumn::new("Err", 10),
                ],
                vec![vec![Cell::text("10 V"), Cell::number("+0.20", 0.2, "ppm")]],
            ),
            logs: vec![LogEntryView::new(
                Utc::now(),
                LogLevel::Info,
                "TX",
                "OUT 10 V",
            )],
            config_fields: vec![
                ConfigField::section("Bench"),
                ConfigField::toggle("sim", "Simulated", true, "Simulation mode"),
            ],
            extra_footer_hint: None,
        }
    }

    #[test]
    fn keymap_maps_safety_navigation_and_tab_bindings() {
        assert_eq!(
            map_key_event(key(KeyCode::Esc)),
            TuiAction::EmergencyStandby
        );
        assert_eq!(
            map_key_event(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL)),
            TuiAction::EmergencyStandby
        );
        assert_eq!(map_key_event(key(KeyCode::Char('q'))), TuiAction::Quit);
        assert_eq!(
            map_key_event(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            TuiAction::Quit
        );
        assert_eq!(
            map_key_event(key(KeyCode::Char('s'))),
            TuiAction::StartOrRun
        );
        assert_eq!(
            map_key_event(key(KeyCode::Char('r'))),
            TuiAction::StartOrRun
        );
        assert_eq!(
            map_key_event(key(KeyCode::Char('p'))),
            TuiAction::PauseOrResume
        );
        assert_eq!(map_key_event(key(KeyCode::Char('x'))), TuiAction::Stop);
        assert_eq!(
            map_key_event(key(KeyCode::Char('f'))),
            TuiAction::ToggleFollow
        );
        assert_eq!(
            map_key_event(key(KeyCode::Char('1'))),
            TuiAction::SwitchTab(0)
        );
        assert_eq!(
            map_key_event(key(KeyCode::Char('4'))),
            TuiAction::SwitchTab(3)
        );
        assert_eq!(
            map_key_event(key(KeyCode::Tab)),
            TuiAction::SwitchTab(TAB_CYCLE_NEXT)
        );
        assert_eq!(map_key_event(key(KeyCode::Up)), TuiAction::NavUp);
        assert_eq!(map_key_event(key(KeyCode::Char('j'))), TuiAction::NavDown);
        assert_eq!(map_key_event(key(KeyCode::PageUp)), TuiAction::PageUp);
        assert_eq!(map_key_event(key(KeyCode::PageDown)), TuiAction::PageDown);

        // Release events must be ignored
        let mut rel = key(KeyCode::Esc);
        rel.kind = KeyEventKind::Release;
        assert_eq!(map_key_event(rel), TuiAction::None);
    }

    #[test]
    fn app_frame_renders_all_tabs_at_standard_and_narrow_viewports() {
        let model = sample_model();
        let mut state = TuiShellState::new();

        for tab in TuiTab::ALL {
            state.active_tab = tab;
            let buf_std = render_to_test_buffer(120, 36, |frame| {
                render_app_frame(frame, &model, &mut state, TuiPalette::METRIC_DARK);
            });
            let std_text = buffer_text(&buf_std);
            assert!(std_text.contains("Pandora-57xx"));
            assert!(std_text.contains("1:Overview"));
            assert!(std_text.contains("[Esc] STBY"));

            let buf_narrow = render_to_test_buffer(40, 14, |frame| {
                render_app_frame(frame, &model, &mut state, TuiPalette::METRIC_DARK);
            });
            let narrow_text = buffer_text(&buf_narrow);
            assert!(narrow_text.contains("Pandora-57xx"));
        }

        // Toggle help overlay
        state.apply_action(TuiAction::Help);
        let buf_help = render_to_test_buffer(120, 36, |frame| {
            render_app_frame(frame, &model, &mut state, TuiPalette::METRIC_DARK);
        });
        assert!(buffer_text(&buf_help).contains("Pandora Terminal UI Keymap"));
    }
}
