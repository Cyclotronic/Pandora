//! Configurable Single / Dual / Multi-VI curve display grid for `Pandora - Characterization`.
//!
//! Sized to accommodate the maximum concurrent channel capacity of the largest supported
//! modular mainframe or multi-SMU bench (`MAX_VI_DISPLAY_PANES = 8`, e.g. a fully populated
//! 8-slot HP / Agilent 4142B or multi-instrument SMU bench).

use crate::theme::{self, Palette};
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_plot::{HLine, Legend, Line, LineStyle, MarkerShape, PlotPoints, Points};
use pandora_core::ppa_datalogger::{PpaDatalogPoint, SharedThermalSync};
use pandora_core::vi_tracer::{ViCurveTrace, ViSamplePoint, ViTracerConfig};
use pandora_instruments::smu::{SmuChannelSpec, SmuSourceMode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum concurrent VI display panes (sized for an 8-slot modular mainframe or multi-SMU bench).
pub const MAX_VI_DISPLAY_PANES: usize = 8;

const VI_PLOT_IDS: [&str; MAX_VI_DISPLAY_PANES] = [
    "vi_tracer_xy_plot_0",
    "vi_tracer_xy_plot_1",
    "vi_tracer_xy_plot_2",
    "vi_tracer_xy_plot_3",
    "vi_tracer_xy_plot_4",
    "vi_tracer_xy_plot_5",
    "vi_tracer_xy_plot_6",
    "vi_tracer_xy_plot_7",
];
const VI_ANALYSIS_TIME_PLOT_ID: &str = "vi_tracer_analysis_time_plot";
const VI_ANALYSIS_TEMP_PLOT_ID: &str = "vi_tracer_analysis_temp_plot";
const VI_ANALYSIS_REL_PLOT_ID: &str = "vi_tracer_analysis_rel_plot";

/// Active chart view mode in the VI-Tracer workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViAnalysisViewMode {
    #[default]
    IvCurves,
    TimeSeries,
    VsTemperature,
    RelativeReference,
}

impl ViAnalysisViewMode {
    pub const ALL: [Self; 4] = [
        Self::IvCurves,
        Self::TimeSeries,
        Self::VsTemperature,
        Self::RelativeReference,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::IvCurves => "I-V Curves",
            Self::TimeSeries => "Time Series",
            Self::VsTemperature => "vs Temperature",
            Self::RelativeReference => "Relative / Reference",
        }
    }
}

/// Selectable reference datastream for VI-Tracer relative deviation charts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViReferenceStream {
    #[default]
    TraceMean,
    FirstPoint,
    PinnedGoldenRef,
    ManualNominal,
    DataloggerSlot(String),
}

impl ViReferenceStream {
    pub fn label(&self, dl_labels: &BTreeMap<String, String>) -> String {
        match self {
            Self::TraceMean => "Mean of Active Trace".to_string(),
            Self::FirstPoint => "First Point (t₀)".to_string(),
            Self::PinnedGoldenRef => "Pinned Golden Reference".to_string(),
            Self::ManualNominal => "Manual Nominal Value".to_string(),
            Self::DataloggerSlot(slot) => {
                let lbl = dl_labels.get(slot).cloned().unwrap_or_else(|| slot.clone());
                format!("Datalogger: {lbl}")
            }
        }
    }
}

/// Selectable temperature source for VI-Tracer vs-Temperature correlation charts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViTempSource {
    #[default]
    ThermalARef,
    ThermalAPv,
    ThermalBRef,
    ThermalBPv,
}

impl ViTempSource {
    pub const ALL: [Self; 4] = [
        Self::ThermalARef,
        Self::ThermalAPv,
        Self::ThermalBRef,
        Self::ThermalBPv,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ThermalARef => "Thermal Control A (Ref Sensor)",
            Self::ThermalAPv => "Thermal Control A (TEC PV)",
            Self::ThermalBRef => "Thermal Control B (Ref Sensor)",
            Self::ThermalBPv => "Thermal Control B (TEC PV)",
        }
    }
}

/// Relative display unit for the VI-Tracer Relative / Reference chart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViRelativeUnit {
    #[default]
    Ppm,
    Percent,
    DeltaAbsolute,
}

impl ViRelativeUnit {
    pub const ALL: [Self; 3] = [Self::Ppm, Self::Percent, Self::DeltaAbsolute];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ppm => "ppm",
            Self::Percent => "%",
            Self::DeltaAbsolute => "Δ Absolute",
        }
    }
}

/// Computes padded autoscale bounds `(x_bounds, y_bounds)` from all finite active points.
pub fn compute_auto_bounds(
    pts: &[[f64; 2]],
    default_x: (f64, f64),
    default_y: (f64, f64),
) -> ((f64, f64), (f64, f64)) {
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;
    for &[x, y] in pts {
        if x.is_finite() && y.is_finite() {
            x_min = x_min.min(x);
            x_max = x_max.max(x);
            y_min = y_min.min(y);
            y_max = y_max.max(y);
        }
    }
    if !x_min.is_finite() || !x_max.is_finite() || !y_min.is_finite() || !y_max.is_finite() {
        return (default_x, default_y);
    }
    let dx = x_max - x_min;
    let pad_x = if dx.abs() > 1e-15 {
        dx * 0.05
    } else {
        (x_min.abs() * 0.05).max(1.0)
    };
    let dy = y_max - y_min;
    let pad_y = if dy.abs() > 1e-15 {
        dy * 0.08
    } else {
        (y_min.abs() * 0.05).max(1e-3)
    };
    (
        (x_min - pad_x, x_max + pad_x),
        (y_min - pad_y, y_max + pad_y),
    )
}

/// High-level display layout mode for the VI-Tracer plot workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ViDisplayLayout {
    #[default]
    Single,
    DualSideBySide,
    DualStacked,
    MultiGrid,
}

impl ViDisplayLayout {
    pub const ALL: [Self; 4] = [
        Self::Single,
        Self::DualSideBySide,
        Self::DualStacked,
        Self::MultiGrid,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Single => "Single VI",
            Self::DualSideBySide => "Dual VI (Side-by-Side)",
            Self::DualStacked => "Dual VI (Stacked)",
            Self::MultiGrid => "Multi-VI Grid (up to 8)",
        }
    }

    /// Returns `(columns, rows)` for the requested active pane count (`1..=MAX_VI_DISPLAY_PANES`).
    pub fn grid_dimensions(self, active_panes: usize) -> (usize, usize) {
        let count = active_panes.clamp(1, MAX_VI_DISPLAY_PANES);
        match self {
            Self::Single => (1, 1),
            Self::DualSideBySide => (2, 1),
            Self::DualStacked => (1, 2),
            Self::MultiGrid => match count {
                1 => (1, 1),
                2 => (2, 1),
                3 | 4 => (2, 2),
                5 | 6 => (3, 2),
                _ => (4, 2),
            },
        }
    }
}

/// Physical quantity plotted on a VI pane's X or Y axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ViAxisQuantity {
    VoltageV,
    CurrentA,
    PowerW,
    StepParam,
    ConductanceS,
    ResistanceOhm,
}

impl ViAxisQuantity {
    pub const ALL: [Self; 6] = [
        Self::VoltageV,
        Self::CurrentA,
        Self::PowerW,
        Self::StepParam,
        Self::ConductanceS,
        Self::ResistanceOhm,
    ];

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::VoltageV => "Voltage (V)",
            Self::CurrentA => "Current (I)",
            Self::PowerW => "Power (P)",
            Self::StepParam => "Step (Ib / Vgs)",
            Self::ConductanceS => "Conductance (I/V)",
            Self::ResistanceOhm => "Resistance (V/I)",
        }
    }

    pub fn axis_label(self, log_scale: bool) -> String {
        if log_scale {
            format!("log10(|{}|)", self.short_label())
        } else {
            self.short_label().to_string()
        }
    }

    pub fn extract(self, pt: &ViSamplePoint, log_scale: bool) -> f64 {
        let raw = match self {
            Self::VoltageV => pt.v_measured,
            Self::CurrentA => pt.i_measured,
            Self::PowerW => pt.power_w,
            Self::StepParam => pt.step_value,
            Self::ConductanceS => {
                if pt.v_measured.abs() > 1e-12 {
                    pt.i_measured / pt.v_measured
                } else {
                    0.0
                }
            }
            Self::ResistanceOhm => {
                if pt.i_measured.abs() > 1e-15 {
                    pt.v_measured / pt.i_measured
                } else {
                    0.0
                }
            }
        };
        if log_scale {
            raw.abs().max(1e-15).log10()
        } else {
            raw
        }
    }
}

/// Independent configuration for a single VI display pane.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViDisplayPaneConfig {
    pub pane_index: usize,
    pub title: String,
    #[serde(default)]
    pub custom_title: bool,
    /// Bound hardware channel / slot ID (`0` = follow active primary sweep channel).
    pub bound_channel_id: u8,
    pub x_quantity: ViAxisQuantity,
    pub y_quantity: ViAxisQuantity,
    pub log_x: bool,
    pub log_y: bool,
    pub fixed_bounds: bool,
    pub x_min: f64,
    pub x_max: f64,
    pub y_min: f64,
    pub y_max: f64,
    pub show_reference_overlay: bool,
    pub show_compliance_markers: bool,
}

impl ViDisplayPaneConfig {
    pub fn default_for_index(idx: usize) -> Self {
        // Give Pane 2 a complementary default (Log |I| vs V) when Dual/Multi is opened
        let (title, x_q, y_q, log_y) = match idx {
            0 => (
                "VI-1 (Primary I-V)".to_string(),
                ViAxisQuantity::VoltageV,
                ViAxisQuantity::CurrentA,
                false,
            ),
            1 => (
                "VI-2 (Log |I| vs V)".to_string(),
                ViAxisQuantity::VoltageV,
                ViAxisQuantity::CurrentA,
                true,
            ),
            2 => (
                "VI-3 (Power P vs V)".to_string(),
                ViAxisQuantity::VoltageV,
                ViAxisQuantity::PowerW,
                false,
            ),
            _ => (
                format!("VI-{} (Channel {})", idx + 1, idx + 1),
                ViAxisQuantity::VoltageV,
                ViAxisQuantity::CurrentA,
                false,
            ),
        };
        Self {
            pane_index: idx,
            title,
            custom_title: false,
            bound_channel_id: if idx == 0 { 0 } else { (idx + 1) as u8 },
            x_quantity: x_q,
            y_quantity: y_q,
            log_x: false,
            log_y,
            fixed_bounds: false,
            x_min: -10.0,
            x_max: 10.0,
            y_min: -0.1,
            y_max: 0.1,
            show_reference_overlay: true,
            show_compliance_markers: true,
        }
    }
}

/// Complete Multi-VI display manager state (up to `MAX_VI_DISPLAY_PANES = 8` concurrent plots)
/// plus VI-Tracer analysis chart settings (Time Series, vs Temperature, Relative / Reference).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViMultiDisplayConfig {
    pub layout: ViDisplayLayout,
    pub multi_pane_count: usize,
    pub panes: Vec<ViDisplayPaneConfig>,
    #[serde(default)]
    pub view_mode: ViAnalysisViewMode,
    #[serde(default = "default_analysis_y")]
    pub analysis_y_quantity: ViAxisQuantity,
    #[serde(default)]
    pub analysis_temp_source: ViTempSource,
    #[serde(default)]
    pub analysis_ref_stream: ViReferenceStream,
    #[serde(default)]
    pub analysis_rel_unit: ViRelativeUnit,
    #[serde(default = "default_manual_nominal")]
    pub analysis_manual_nominal: f64,
    #[serde(default)]
    pub analysis_show_temp_overlay: bool,
}

fn default_analysis_y() -> ViAxisQuantity {
    ViAxisQuantity::CurrentA
}

fn default_manual_nominal() -> f64 {
    1.0
}

impl Default for ViMultiDisplayConfig {
    fn default() -> Self {
        Self {
            layout: ViDisplayLayout::Single,
            multi_pane_count: 4,
            panes: (0..MAX_VI_DISPLAY_PANES)
                .map(ViDisplayPaneConfig::default_for_index)
                .collect(),
            view_mode: ViAnalysisViewMode::IvCurves,
            analysis_y_quantity: ViAxisQuantity::CurrentA,
            analysis_temp_source: ViTempSource::ThermalARef,
            analysis_ref_stream: ViReferenceStream::TraceMean,
            analysis_rel_unit: ViRelativeUnit::Ppm,
            analysis_manual_nominal: 1.0,
            analysis_show_temp_overlay: false,
        }
    }
}

impl ViMultiDisplayConfig {
    /// Ensures all `MAX_VI_DISPLAY_PANES` pane slots exist.
    pub fn ensure_capacity(&mut self) {
        while self.panes.len() < MAX_VI_DISPLAY_PANES {
            let idx = self.panes.len();
            self.panes.push(ViDisplayPaneConfig::default_for_index(idx));
        }
    }

    /// Returns the number of visible VI panes for the current layout mode.
    pub fn visible_pane_count(&self) -> usize {
        match self.layout {
            ViDisplayLayout::Single => 1,
            ViDisplayLayout::DualSideBySide | ViDisplayLayout::DualStacked => 2,
            ViDisplayLayout::MultiGrid => self.multi_pane_count.clamp(1, MAX_VI_DISPLAY_PANES),
        }
    }

    /// Scales the display grid to match the active hardware channel count (up to 8 panes)
    /// and binds each pane sequentially to its corresponding channel/slot ID.
    pub fn match_hardware_channels(&mut self, channels: &[SmuChannelSpec]) {
        self.ensure_capacity();
        let n = channels.len().clamp(1, MAX_VI_DISPLAY_PANES);
        self.multi_pane_count = n;
        self.layout = match n {
            1 => ViDisplayLayout::Single,
            2 => ViDisplayLayout::DualSideBySide,
            _ => ViDisplayLayout::MultiGrid,
        };
        for (idx, ch) in channels.iter().take(MAX_VI_DISPLAY_PANES).enumerate() {
            let pane = &mut self.panes[idx];
            pane.bound_channel_id = ch.channel_id;
            pane.title = format!("VI-{} ({})", idx + 1, ch.module_label);
            pane.custom_title = false;
        }
    }

    /// Refreshes non-custom pane titles and channel bindings whenever the user reconfigures
    /// the target instrument family, series model, or modular slots so stale labels never linger.
    pub fn sync_with_instrument(&mut self, cfg: &ViTracerConfig) {
        self.ensure_capacity();
        let channels = cfg.active_channels();
        let inst = cfg.active_instrument_summary();
        for (idx, pane) in self.panes.iter_mut().enumerate() {
            if let Some(ch) = channels.get(idx) {
                if pane.bound_channel_id != 0 {
                    pane.bound_channel_id = ch.channel_id;
                }
                if !pane.custom_title {
                    pane.title = format!("VI-{} — {}", idx + 1, ch.module_label);
                }
            } else {
                if pane.bound_channel_id != 0
                    && !channels
                        .iter()
                        .any(|c| c.channel_id == pane.bound_channel_id)
                {
                    pane.bound_channel_id = 0;
                }
                if !pane.custom_title {
                    pane.title = match idx {
                        0 => format!("VI-1 ({inst} Primary I-V)"),
                        1 => format!("VI-2 ({inst} Log |I| vs V)"),
                        2 => format!("VI-3 ({inst} Power P vs V)"),
                        _ => format!("VI-{} ({inst})", idx + 1),
                    };
                }
            }
        }
    }
}

/// Renders the Multi-VI toolbar + configurable Single / Dual / Multi-VI (up to 8) plot grid
/// and additional analysis charts (Time Series, vs Temperature, Relative / Reference).
#[allow(clippy::too_many_arguments)]
pub fn draw_multi_vi_workspace(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    pal: &Palette,
    cfg: &ViTracerConfig,
    multi: &mut ViMultiDisplayConfig,
    live_traces: &[ViCurveTrace],
    reference_traces: &mut Vec<ViCurveTrace>,
    thermal_sync: &SharedThermalSync,
    datalog_samples: &BTreeMap<String, Vec<PpaDatalogPoint>>,
    datalog_labels: &BTreeMap<String, String>,
    running: bool,
) {
    multi.ensure_capacity();
    let channels = cfg.active_channels();

    // Top view selector + layout & reference toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Chart View:").strong());
        for mode in ViAnalysisViewMode::ALL {
            if ui
                .selectable_label(multi.view_mode == mode, mode.label())
                .clicked()
            {
                multi.view_mode = mode;
            }
        }
        ui.separator();
        if multi.view_mode == ViAnalysisViewMode::IvCurves {
            ui.label(RichText::new("Layout:").strong());
            for layout in ViDisplayLayout::ALL {
                if ui
                    .selectable_label(multi.layout == layout, layout.label())
                    .clicked()
                {
                    multi.layout = layout;
                }
            }
            if multi.layout == ViDisplayLayout::MultiGrid {
                ui.label("Panes:");
                ui.add(
                    egui::DragValue::new(&mut multi.multi_pane_count)
                        .range(1..=MAX_VI_DISPLAY_PANES)
                        .speed(0.1),
                );
            }
            if ui
                .button(format!("Match HW ({})", channels.len()))
                .on_hover_text(
                    "Scale VI display panes to the active instrument/mainframe channel count (up to 8)",
                )
                .clicked()
            {
                multi.match_hardware_channels(&channels);
            }
            ui.separator();
        }
        if ui
            .add_enabled(!live_traces.is_empty(), egui::Button::new("Pin Golden Ref"))
            .on_hover_text("Snapshot current traces as dashed golden reference overlay")
            .clicked()
        {
            *reference_traces = live_traces.to_vec();
        }
        if !reference_traces.is_empty() && ui.button("Clear Ref").clicked() {
            reference_traces.clear();
        }
    });
    ui.add_space(4.0);

    if multi.view_mode != ViAnalysisViewMode::IvCurves {
        draw_vi_analysis_chart(
            ctx,
            ui,
            pal,
            multi,
            live_traces,
            reference_traces,
            thermal_sync,
            datalog_samples,
            datalog_labels,
        );
        return;
    }

    let visible = multi.visible_pane_count();
    let (cols, rows) = multi.layout.grid_dimensions(visible);
    let avail = ui.available_size();
    let gap = 6.0_f32;
    let total_w = (avail.x - 18.0).max(240.0);
    let cell_w = ((total_w - gap * (cols.saturating_sub(1) as f32)) / cols as f32).max(140.0);
    let total_h = avail.y.max(240.0);
    let cell_h = ((total_h - gap * (rows.saturating_sub(1) as f32)) / rows as f32).max(185.0);

    let mut primary_plot_height = 0.0_f32;
    let mut max_plot_right = 0.0_f32;

    theme::begin_plot_safe_scroll_area(ui).show(ui, |ui| {
        for row in 0..rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for col in 0..cols {
                    let idx = row * cols + col;
                    if idx >= visible {
                        break;
                    }
                    let pane = &mut multi.panes[idx];
                    let (h, right_x) = ui
                        .allocate_ui_with_layout(
                            egui::vec2(cell_w, cell_h),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_max_width(cell_w);
                                ui.set_max_height(cell_h);
                                draw_single_vi_pane(
                                    ui,
                                    pal,
                                    cfg,
                                    &channels,
                                    pane,
                                    live_traces,
                                    reference_traces,
                                    running,
                                    cell_w,
                                    cell_h,
                                )
                            },
                        )
                        .inner;
                    if idx == 0 {
                        primary_plot_height = h;
                    }
                    max_plot_right = max_plot_right.max(right_x);
                }
            });
            if row + 1 < rows {
                ui.add_space(gap);
            }
        }
    });

    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("vi_tracer_plot_height"), primary_plot_height);
        d.insert_temp(egui::Id::new("vi_tracer_plot_max_right"), max_plot_right);
        d.insert_temp(egui::Id::new("vi_tracer_visible_panes"), visible);
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_single_vi_pane(
    ui: &mut egui::Ui,
    pal: &Palette,
    cfg: &ViTracerConfig,
    channels: &[SmuChannelSpec],
    pane: &mut ViDisplayPaneConfig,
    live_traces: &[ViCurveTrace],
    reference_traces: &[ViCurveTrace],
    running: bool,
    cell_w: f32,
    cell_h: f32,
) -> (f32, f32) {
    let trace_colors = [
        Color32::from_rgb(56, 189, 248),
        Color32::from_rgb(52, 211, 153),
        Color32::from_rgb(251, 191, 36),
        Color32::from_rgb(244, 114, 182),
        Color32::from_rgb(167, 139, 250),
        Color32::from_rgb(251, 146, 60),
        Color32::from_rgb(45, 212, 191),
    ];

    let comp_hits: usize = live_traces
        .iter()
        .flat_map(|t| t.points.iter())
        .filter(|p| p.compliance_hit)
        .count();
    let comp_kind = if cfg.primary.source_mode == SmuSourceMode::Voltage {
        "I-LIMIT"
    } else {
        "V-LIMIT"
    };
    let active_ch_id = if pane.bound_channel_id == 0 {
        cfg.primary.channel_id
    } else {
        pane.bound_channel_id
    };
    let inst_summary = cfg.active_instrument_summary();
    let bound_label = format!("{inst_summary} · CH{active_ch_id}");

    let mut plot_h_measured = 0.0_f32;
    let mut plot_right_measured = 0.0_f32;
    let inner_w = (cell_w - 22.0).max(110.0);
    let inner_h = (cell_h - 52.0).max(120.0);

    egui::Frame::group(ui.style())
        .fill(pal.card_bg)
        .stroke(Stroke::new(
            1.0_f32,
            if comp_hits > 0 {
                pal.hv_danger
            } else {
                pal.border
            },
        ))
        .corner_radius(CornerRadius::same(6))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_min_height((cell_h - 14.0).max(160.0));

            // Compact pane header: Title + Bound Channel + Compliance/State cue + Config menu
            // Uses horizontal_wrapped + max_width so long instrument/model labels never push panes off-screen.
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(inner_w);
                ui.label(
                    RichText::new(&pane.title)
                        .strong()
                        .size(12.0)
                        .color(pal.table_chart_title),
                );
                ui.label(
                    RichText::new(format!("[{bound_label}]"))
                        .monospace()
                        .size(10.5)
                        .color(pal.cyan),
                );
                if comp_hits > 0 {
                    ui.label(
                        RichText::new(format!("{comp_kind} ({comp_hits})"))
                            .monospace()
                            .strong()
                            .size(10.5)
                            .color(pal.hv_danger),
                    );
                } else {
                    ui.label(
                        RichText::new(if running { "LIVE" } else { "READY" })
                            .monospace()
                            .size(10.5)
                            .color(if running { pal.source_digits } else { pal.good }),
                    );
                }
                ui.menu_button("⚙", |ui| {
                    ui.set_min_width(230.0);
                    ui.label(RichText::new("Pane Binding & Axes").strong());
                    ui.horizontal(|ui| {
                        ui.label("Title:");
                        if ui.text_edit_singleline(&mut pane.title).changed() {
                            pane.custom_title = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("Channel:");
                        egui::ComboBox::from_id_salt(format!("vi_pane_ch_{}", pane.pane_index))
                            .selected_text(if pane.bound_channel_id == 0 {
                                "Active Primary".to_string()
                            } else {
                                format!("CH{}", pane.bound_channel_id)
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut pane.bound_channel_id,
                                    0,
                                    "Active Primary",
                                );
                                for ch in channels {
                                    ui.selectable_value(
                                        &mut pane.bound_channel_id,
                                        ch.channel_id,
                                        format!("CH{} — {}", ch.channel_id, ch.module_label),
                                    );
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("X Axis:");
                        egui::ComboBox::from_id_salt(format!("vi_pane_x_{}", pane.pane_index))
                            .selected_text(pane.x_quantity.short_label())
                            .show_ui(ui, |ui| {
                                for q in ViAxisQuantity::ALL {
                                    ui.selectable_value(&mut pane.x_quantity, q, q.short_label());
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Y Axis:");
                        egui::ComboBox::from_id_salt(format!("vi_pane_y_{}", pane.pane_index))
                            .selected_text(pane.y_quantity.short_label())
                            .show_ui(ui, |ui| {
                                for q in ViAxisQuantity::ALL {
                                    ui.selectable_value(&mut pane.y_quantity, q, q.short_label());
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut pane.log_x, "Log X");
                        ui.checkbox(&mut pane.log_y, "Log Y");
                    });
                    ui.checkbox(&mut pane.show_reference_overlay, "Golden Ref Overlay");
                    ui.checkbox(&mut pane.show_compliance_markers, "Compliance Markers");
                    ui.checkbox(&mut pane.fixed_bounds, "Fixed Bounds");
                    if pane.fixed_bounds {
                        ui.horizontal(|ui| {
                            ui.label("X:");
                            ui.add(egui::DragValue::new(&mut pane.x_min).speed(0.1));
                            ui.label("..");
                            ui.add(egui::DragValue::new(&mut pane.x_max).speed(0.1));
                        });
                        ui.horizontal(|ui| {
                            ui.label("Y:");
                            ui.add(egui::DragValue::new(&mut pane.y_min).speed(1e-3));
                            ui.label("..");
                            ui.add(egui::DragValue::new(&mut pane.y_max).speed(1e-3));
                        });
                    }
                });
            });

            let x_label = if pane.pane_index == 0
                && pane.x_quantity == ViAxisQuantity::VoltageV
                && !pane.log_x
            {
                format!("{} — {inst_summary}", cfg.topology.x_axis_label())
            } else {
                pane.x_quantity.axis_label(pane.log_x)
            };
            let y_label = if pane.pane_index == 0
                && pane.y_quantity == ViAxisQuantity::CurrentA
                && !pane.log_y
            {
                cfg.topology.y_axis_label().to_string()
            } else {
                pane.y_quantity.axis_label(pane.log_y)
            };

            let plot_id = VI_PLOT_IDS[pane.pane_index.min(MAX_VI_DISPLAY_PANES - 1)];

            // Pre-extract all points so default autoscale bounds fit active data accurately
            let mut all_pts_for_bounds: Vec<[f64; 2]> = Vec::new();
            let mut ref_series: Vec<(String, Vec<[f64; 2]>)> = Vec::new();
            if pane.show_reference_overlay && !reference_traces.is_empty() {
                for tr in reference_traces {
                    let pts: Vec<[f64; 2]> = tr
                        .points
                        .iter()
                        .map(|p| {
                            let pt = [
                                pane.x_quantity.extract(p, pane.log_x),
                                pane.y_quantity.extract(p, pane.log_y),
                            ];
                            all_pts_for_bounds.push(pt);
                            pt
                        })
                        .collect();
                    ref_series.push((format!("Ref: {}", tr.label), pts));
                }
            }
            let mut comp_pts = Vec::new();
            let mut hover_pts = Vec::new();
            let mut live_series: Vec<(String, Color32, Vec<[f64; 2]>)> = Vec::new();
            for (idx, tr) in live_traces.iter().enumerate() {
                let col = trace_colors[idx % trace_colors.len()];
                let pts: Vec<[f64; 2]> = tr
                    .points
                    .iter()
                    .map(|p| {
                        let xv = pane.x_quantity.extract(p, pane.log_x);
                        let yv = pane.y_quantity.extract(p, pane.log_y);
                        let pt = [xv, yv];
                        all_pts_for_bounds.push(pt);
                        if p.compliance_hit {
                            comp_pts.push(pt);
                        }
                        hover_pts.push(theme::GenericPlotPoint {
                            x: xv,
                            y: yv,
                            color: col,
                            series_name: tr.label.clone(),
                            title: format!("Pt #{} (Trace {})", p.point_idx + 1, tr.trace_idx + 1),
                            details: format!(
                                "V_force: {:.6e} V | V_meas: {:.6e} V\nI_meas: {:.6e} A | P: {:.4e} W{}",
                                p.v_forced,
                                p.v_measured,
                                p.i_measured,
                                p.power_w,
                                if p.compliance_hit { "\n[COMPLIANCE LIMIT]" } else { "" }
                            ),
                            raw_value: format!("{:.12e}", yv),
                            record_idx: None,
                        });
                        pt
                    })
                    .collect();
                live_series.push((tr.label.clone(), col, pts));
            }

            let (auto_x, auto_y) = compute_auto_bounds(&all_pts_for_bounds, (-1.0, 1.0), (-0.01, 0.01));
            let (preset_x, preset_y) =
                if pane.fixed_bounds && pane.x_max > pane.x_min && pane.y_max > pane.y_min {
                    (Some((pane.x_min, pane.x_max)), Some((pane.y_min, pane.y_max)))
                } else {
                    (None, None)
                };

            let resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                theme::interactive_plot(plot_id, 0)
                    .width(inner_w)
                    .height(inner_h)
                    .x_axis_label(x_label)
                    .y_axis_label(y_label)
                    .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(inner_h, None))
                    .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                    .legend(Legend::default())
                    .show(ui, |plot_ui| {
                        theme::apply_plot_zoom_and_preset_bounds(
                            plot_ui, plot_id, 0, auto_x, auto_y, preset_x, preset_y,
                        );
                        for (name, pts) in ref_series {
                            plot_ui.line(
                                Line::new(PlotPoints::new(pts))
                                    .name(name)
                                    .color(pal.text_muted)
                                    .style(LineStyle::dashed_dense())
                                    .width(1.3_f32),
                            );
                        }
                        for (name, col, pts) in live_series {
                            plot_ui.line(
                                Line::new(PlotPoints::new(pts))
                                    .name(name)
                                    .color(col)
                                    .width(2.0_f32),
                            );
                        }
                        if pane.show_compliance_markers && !comp_pts.is_empty() {
                            plot_ui.points(
                                Points::new(PlotPoints::new(comp_pts))
                                    .name(comp_kind)
                                    .shape(MarkerShape::Cross)
                                    .radius(4.5_f32)
                                    .color(pal.hv_danger),
                            );
                        }
                        theme::snap_generic_plot_point(plot_ui, pal, &hover_pts)
                    })
            });
            theme::draw_plot_reset_zoom_button(ui, pal, &resp.response, plot_id, 0);
            let _ = theme::handle_generic_plot_hover_and_context_menu(
                &resp.response,
                pal,
                resp.inner.as_ref(),
                plot_id,
            );
            plot_h_measured = resp.response.rect.height();
            plot_right_measured = resp.response.rect.right();
        });

    (plot_h_measured, plot_right_measured)
}

/// Renders the additional VI-Tracer analysis charts:
/// - Time Series (V, I, P, R, G vs elapsed time + optional Thermal A/B overlay)
/// - vs Temperature (correlated against selectable Thermal A/B Ref/PV sensor)
/// - Relative / Reference (ppm / % / Δ against selectable Trace Mean, First Point,
///   Pinned Golden Reference, Manual Nominal, or active Datalogger channel).
#[allow(clippy::too_many_arguments)]
fn draw_vi_analysis_chart(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    pal: &Palette,
    multi: &mut ViMultiDisplayConfig,
    live_traces: &[ViCurveTrace],
    reference_traces: &[ViCurveTrace],
    thermal_sync: &SharedThermalSync,
    datalog_samples: &BTreeMap<String, Vec<PpaDatalogPoint>>,
    datalog_labels: &BTreeMap<String, String>,
) {
    let trace_colors = [
        Color32::from_rgb(56, 189, 248),
        Color32::from_rgb(52, 211, 153),
        Color32::from_rgb(251, 191, 36),
        Color32::from_rgb(244, 114, 182),
        Color32::from_rgb(167, 139, 250),
        Color32::from_rgb(251, 146, 60),
    ];

    // Flatten chronological samples for time-series / temperature / relative analysis
    let t0 = live_traces
        .iter()
        .flat_map(|t| t.points.iter())
        .map(|p| p.timestamp)
        .min();

    // Analysis controls bar
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Quantity:").strong());
        egui::ComboBox::from_id_salt("vi_analysis_y_qty")
            .selected_text(multi.analysis_y_quantity.short_label())
            .show_ui(ui, |ui| {
                for q in ViAxisQuantity::ALL {
                    ui.selectable_value(&mut multi.analysis_y_quantity, q, q.short_label());
                }
            });

        match multi.view_mode {
            ViAnalysisViewMode::TimeSeries => {
                ui.checkbox(
                    &mut multi.analysis_show_temp_overlay,
                    "Overlay Thermal A/B Temp (°C)",
                );
            }
            ViAnalysisViewMode::VsTemperature => {
                ui.separator();
                ui.label(RichText::new("Temperature Source:").strong());
                egui::ComboBox::from_id_salt("vi_analysis_temp_src")
                    .selected_text(multi.analysis_temp_source.label())
                    .show_ui(ui, |ui| {
                        for src in ViTempSource::ALL {
                            ui.selectable_value(&mut multi.analysis_temp_source, src, src.label());
                        }
                    });
            }
            ViAnalysisViewMode::RelativeReference => {
                ui.separator();
                ui.label(RichText::new("Reference Datastream:").strong());
                egui::ComboBox::from_id_salt("vi_analysis_ref_stream")
                    .selected_text(multi.analysis_ref_stream.label(datalog_labels))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut multi.analysis_ref_stream,
                            ViReferenceStream::TraceMean,
                            "Mean of Active Trace",
                        );
                        ui.selectable_value(
                            &mut multi.analysis_ref_stream,
                            ViReferenceStream::FirstPoint,
                            "First Point (t₀)",
                        );
                        ui.selectable_value(
                            &mut multi.analysis_ref_stream,
                            ViReferenceStream::PinnedGoldenRef,
                            "Pinned Golden Reference",
                        );
                        ui.selectable_value(
                            &mut multi.analysis_ref_stream,
                            ViReferenceStream::ManualNominal,
                            "Manual Nominal Value",
                        );
                        for (slot, lbl) in datalog_labels {
                            ui.selectable_value(
                                &mut multi.analysis_ref_stream,
                                ViReferenceStream::DataloggerSlot(slot.clone()),
                                format!("Datalogger: {lbl}"),
                            );
                        }
                    });
                if multi.analysis_ref_stream == ViReferenceStream::ManualNominal {
                    ui.label("Nominal:");
                    ui.add(
                        egui::DragValue::new(&mut multi.analysis_manual_nominal)
                            .speed(1e-3)
                            .max_decimals(8),
                    );
                }
                ui.separator();
                ui.label("Unit:");
                for u in ViRelativeUnit::ALL {
                    ui.selectable_value(&mut multi.analysis_rel_unit, u, u.label());
                }
            }
            ViAnalysisViewMode::IvCurves => {}
        }
    });
    ui.add_space(4.0);

    let plot_h = theme::resizable_chart_height(ui, "vi_analysis_chart_h", 380.0, 200.0, 900.0);
    let snap_a = thermal_sync.snapshot_a();
    let snap_b = thermal_sync.snapshot_b();

    let mut measured_h = 0.0_f32;
    let mut measured_right = 0.0_f32;

    match multi.view_mode {
        ViAnalysisViewMode::TimeSeries => {
            let mut all_pts: Vec<[f64; 2]> = Vec::new();
            let mut series: Vec<(String, Color32, Vec<[f64; 2]>)> = Vec::new();
            for (idx, tr) in live_traces.iter().enumerate() {
                let col = trace_colors[idx % trace_colors.len()];
                let pts: Vec<[f64; 2]> = tr
                    .points
                    .iter()
                    .enumerate()
                    .map(|(pi, p)| {
                        let elapsed = t0
                            .map(|t| (p.timestamp - t).num_milliseconds() as f64 * 1e-3)
                            .unwrap_or(pi as f64);
                        let y = multi.analysis_y_quantity.extract(p, false);
                        let pt = [elapsed, y];
                        all_pts.push(pt);
                        pt
                    })
                    .collect();
                series.push((tr.label.clone(), col, pts));
            }
            let (auto_x, auto_y) = compute_auto_bounds(&all_pts, (0.0, 10.0), (-0.01, 0.01));
            let resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                theme::interactive_plot(VI_ANALYSIS_TIME_PLOT_ID, 0)
                    .height(plot_h)
                    .legend(Legend::default())
                    .x_axis_label("Elapsed Time (s)")
                    .y_axis_label(multi.analysis_y_quantity.short_label())
                    .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(plot_h, None))
                    .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                    .show(ui, |plot_ui| {
                        theme::apply_time_plot_zoom_and_bounds(
                            plot_ui,
                            VI_ANALYSIS_TIME_PLOT_ID,
                            0,
                            auto_x,
                            auto_y,
                            None,
                            None,
                        );
                        for (name, col, pts) in series {
                            plot_ui.line(
                                Line::new(PlotPoints::new(pts))
                                    .name(name)
                                    .color(col)
                                    .width(2.0_f32),
                            );
                        }
                        if multi.analysis_show_temp_overlay {
                            if let Some(ta) = snap_a.ref_temp_c.or(snap_a.pv_temp_c) {
                                plot_ui.hline(
                                    HLine::new(ta)
                                        .name(format!("Thermal A: {ta:.3} °C"))
                                        .style(LineStyle::dashed_dense())
                                        .color(Color32::from_rgb(251, 146, 60)),
                                );
                            }
                            if let Some(tb) = snap_b.ref_temp_c.or(snap_b.pv_temp_c) {
                                plot_ui.hline(
                                    HLine::new(tb)
                                        .name(format!("Thermal B: {tb:.3} °C"))
                                        .style(LineStyle::dotted_dense())
                                        .color(Color32::from_rgb(167, 139, 250)),
                                );
                            }
                        }
                    })
            });
            theme::draw_plot_reset_zoom_button(
                ui,
                pal,
                &resp.response,
                VI_ANALYSIS_TIME_PLOT_ID,
                0,
            );
            measured_h = resp.response.rect.height();
            measured_right = resp.response.rect.right();
        }
        ViAnalysisViewMode::VsTemperature => {
            let live_temp = match multi.analysis_temp_source {
                ViTempSource::ThermalARef => snap_a.ref_temp_c.or(snap_a.pv_temp_c),
                ViTempSource::ThermalAPv => snap_a.pv_temp_c,
                ViTempSource::ThermalBRef => snap_b.ref_temp_c.or(snap_b.pv_temp_c),
                ViTempSource::ThermalBPv => snap_b.pv_temp_c,
            };
            // Gather paired (T, Y) points from Datalogger temperature-synced records if available,
            // or pair live VI-Tracer traces against current Thermal A/B reading.
            let mut all_pts: Vec<[f64; 2]> = Vec::new();
            let mut series: Vec<(String, Color32, Vec<[f64; 2]>)> = Vec::new();

            if let Some(t_c) = live_temp {
                for (idx, tr) in live_traces.iter().enumerate() {
                    let col = trace_colors[idx % trace_colors.len()];
                    let pts: Vec<[f64; 2]> = tr
                        .points
                        .iter()
                        .map(|p| {
                            let y = multi.analysis_y_quantity.extract(p, false);
                            let pt = [t_c, y];
                            all_pts.push(pt);
                            pt
                        })
                        .collect();
                    series.push((tr.label.clone(), col, pts));
                }
            }
            for (idx, (slot, dl_pts)) in datalog_samples.iter().enumerate() {
                let pts: Vec<[f64; 2]> = dl_pts
                    .iter()
                    .filter_map(|p| {
                        let temp = match multi.analysis_temp_source {
                            ViTempSource::ThermalARef | ViTempSource::ThermalAPv => {
                                p.thermal_a_temp_c
                            }
                            ViTempSource::ThermalBRef | ViTempSource::ThermalBPv => {
                                p.thermal_b_temp_c
                            }
                        }?;
                        let pt = [temp, p.sample.value];
                        all_pts.push(pt);
                        Some(pt)
                    })
                    .collect();
                if !pts.is_empty() {
                    let lbl = datalog_labels
                        .get(slot)
                        .cloned()
                        .unwrap_or_else(|| slot.clone());
                    series.push((
                        format!("Datalog: {lbl}"),
                        trace_colors[(idx + 2) % trace_colors.len()],
                        pts,
                    ));
                }
            }
            if all_pts.is_empty() {
                ui.label(
                    RichText::new(
                        "Activate Thermal Control A or B alongside VI-Tracer / Datalogger to correlate measurements against temperature.",
                    )
                    .size(12.0)
                    .color(pal.text_muted),
                );
            }
            let (auto_x, auto_y) = compute_auto_bounds(&all_pts, (18.0, 28.0), (-0.01, 0.01));
            let resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                theme::interactive_plot(VI_ANALYSIS_TEMP_PLOT_ID, 0)
                    .height(plot_h)
                    .legend(Legend::default())
                    .x_axis_label(format!("{} (°C)", multi.analysis_temp_source.label()))
                    .y_axis_label(multi.analysis_y_quantity.short_label())
                    .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(plot_h, None))
                    .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                    .show(ui, |plot_ui| {
                        theme::apply_plot_zoom_and_preset_bounds(
                            plot_ui,
                            VI_ANALYSIS_TEMP_PLOT_ID,
                            0,
                            auto_x,
                            auto_y,
                            None,
                            None,
                        );
                        for (name, col, pts) in series {
                            plot_ui.points(
                                Points::new(PlotPoints::new(pts))
                                    .name(name)
                                    .radius(3.2_f32)
                                    .color(col),
                            );
                        }
                    })
            });
            theme::draw_plot_reset_zoom_button(
                ui,
                pal,
                &resp.response,
                VI_ANALYSIS_TEMP_PLOT_ID,
                0,
            );
            measured_h = resp.response.rect.height();
            measured_right = resp.response.rect.right();
        }
        ViAnalysisViewMode::RelativeReference => {
            let mut all_pts: Vec<[f64; 2]> = Vec::new();
            let mut series: Vec<(String, Color32, Vec<[f64; 2]>)> = Vec::new();

            let rel_val = |val: f64, ref_v: f64, unit: ViRelativeUnit| -> f64 {
                match unit {
                    ViRelativeUnit::Ppm => {
                        if ref_v.abs() > 1e-15 {
                            ((val - ref_v) / ref_v.abs()) * 1e6
                        } else {
                            0.0
                        }
                    }
                    ViRelativeUnit::Percent => {
                        if ref_v.abs() > 1e-15 {
                            ((val - ref_v) / ref_v.abs()) * 100.0
                        } else {
                            0.0
                        }
                    }
                    ViRelativeUnit::DeltaAbsolute => val - ref_v,
                }
            };

            for (idx, tr) in live_traces.iter().enumerate() {
                if tr.points.is_empty() {
                    continue;
                }
                let col = trace_colors[idx % trace_colors.len()];
                let vals: Vec<f64> = tr
                    .points
                    .iter()
                    .map(|p| multi.analysis_y_quantity.extract(p, false))
                    .collect();
                let trace_mean = vals.iter().sum::<f64>() / (vals.len() as f64);
                let first_v = vals[0];
                let dl_ref_vals: Option<Vec<f64>> = match &multi.analysis_ref_stream {
                    ViReferenceStream::DataloggerSlot(slot) => datalog_samples
                        .get(slot)
                        .filter(|v| !v.is_empty())
                        .map(|v| v.iter().map(|p| p.sample.value).collect()),
                    _ => None,
                };
                let golden_tr = reference_traces
                    .get(idx)
                    .or_else(|| reference_traces.first());

                let pts: Vec<[f64; 2]> = tr
                    .points
                    .iter()
                    .enumerate()
                    .map(|(pi, p)| {
                        let v = vals[pi];
                        let ref_v = match &multi.analysis_ref_stream {
                            ViReferenceStream::TraceMean => trace_mean,
                            ViReferenceStream::FirstPoint => first_v,
                            ViReferenceStream::ManualNominal => multi.analysis_manual_nominal,
                            ViReferenceStream::PinnedGoldenRef => golden_tr
                                .and_then(|gt| gt.points.get(pi))
                                .map(|gp| multi.analysis_y_quantity.extract(gp, false))
                                .unwrap_or(trace_mean),
                            ViReferenceStream::DataloggerSlot(_) => dl_ref_vals
                                .as_ref()
                                .and_then(|rv| rv.get(pi).or_else(|| rv.last()).copied())
                                .unwrap_or(trace_mean),
                        };
                        let x = p.v_measured;
                        let y = rel_val(v, ref_v, multi.analysis_rel_unit);
                        let pt = [x, y];
                        all_pts.push(pt);
                        pt
                    })
                    .collect();
                series.push((tr.label.clone(), col, pts));
            }

            let (auto_x, auto_y) = compute_auto_bounds(&all_pts, (-1.0, 1.0), (-10.0, 10.0));
            let resp = theme::with_subtle_plot_grid(ui, pal, |ui| {
                theme::interactive_plot(VI_ANALYSIS_REL_PLOT_ID, 0)
                    .height(plot_h)
                    .legend(Legend::default())
                    .x_axis_label("Measured Voltage (V)")
                    .y_axis_label(format!(
                        "Relative {} ({})",
                        multi.analysis_y_quantity.short_label(),
                        multi.analysis_rel_unit.label()
                    ))
                    .y_grid_spacer(theme::bounded_dynamic_y_grid_spacer(plot_h, None))
                    .y_axis_formatter(theme::bounded_dynamic_y_axis_formatter(None))
                    .show(ui, |plot_ui| {
                        theme::apply_plot_zoom_and_preset_bounds(
                            plot_ui,
                            VI_ANALYSIS_REL_PLOT_ID,
                            0,
                            auto_x,
                            auto_y,
                            None,
                            None,
                        );
                        plot_ui.hline(
                            HLine::new(0.0)
                                .name("Zero Reference")
                                .style(LineStyle::dashed_dense())
                                .color(pal.text_muted),
                        );
                        for (name, col, pts) in series {
                            plot_ui.line(
                                Line::new(PlotPoints::new(pts))
                                    .name(name)
                                    .color(col)
                                    .width(2.0_f32),
                            );
                        }
                    })
            });
            theme::draw_plot_reset_zoom_button(ui, pal, &resp.response, VI_ANALYSIS_REL_PLOT_ID, 0);
            measured_h = resp.response.rect.height();
            measured_right = resp.response.rect.right();
        }
        ViAnalysisViewMode::IvCurves => {}
    }

    theme::resizable_chart_handle(ui, "vi_analysis_chart_h", 380.0, 200.0, 900.0, pal);

    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("vi_tracer_plot_height"), measured_h);
        d.insert_temp(egui::Id::new("vi_tracer_plot_max_right"), measured_right);
        d.insert_temp(egui::Id::new("vi_tracer_visible_panes"), 1usize);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use pandora_instruments::smu::{Hp4142ModuleKind, Hp4142SlotConfig};

    #[test]
    fn multi_vi_grid_scales_up_to_8_hardware_channels() {
        let full_rack = Hp4142SlotConfig {
            slots: [Hp4142ModuleKind::Hp41421BMpsmu; 8],
        };
        let channels = full_rack.active_channels();
        assert_eq!(channels.len(), 8);

        let mut cfg = ViMultiDisplayConfig::default();
        cfg.match_hardware_channels(&channels);
        assert_eq!(cfg.layout, ViDisplayLayout::MultiGrid);
        assert_eq!(cfg.visible_pane_count(), 8);
        assert_eq!(cfg.layout.grid_dimensions(8), (4, 2));
        assert_eq!(cfg.panes[7].bound_channel_id, 8);
    }

    #[test]
    fn dual_layouts_compute_expected_dimensions() {
        assert_eq!(ViDisplayLayout::Single.grid_dimensions(1), (1, 1));
        assert_eq!(ViDisplayLayout::DualSideBySide.grid_dimensions(2), (2, 1));
        assert_eq!(ViDisplayLayout::DualStacked.grid_dimensions(2), (1, 2));
        assert_eq!(ViDisplayLayout::MultiGrid.grid_dimensions(4), (2, 2));
        assert_eq!(ViDisplayLayout::MultiGrid.grid_dimensions(6), (3, 2));
    }

    #[test]
    fn axis_quantity_extracts_linear_and_log_values() {
        let pt = ViSamplePoint {
            run_id: 1,
            trace_idx: 0,
            point_idx: 0,
            timestamp: Utc::now(),
            step_value: 2.5,
            v_forced: 5.0,
            v_measured: 5.0,
            i_measured: 1e-3,
            power_w: 5e-3,
            compliance_hit: false,
            annotation: None,
        };
        assert!((ViAxisQuantity::VoltageV.extract(&pt, false) - 5.0).abs() < 1e-9);
        assert!((ViAxisQuantity::CurrentA.extract(&pt, true) - (-3.0)).abs() < 1e-9);
        assert!((ViAxisQuantity::PowerW.extract(&pt, false) - 5e-3).abs() < 1e-9);
        assert!((ViAxisQuantity::ConductanceS.extract(&pt, false) - 2e-4).abs() < 1e-9);
    }
}
