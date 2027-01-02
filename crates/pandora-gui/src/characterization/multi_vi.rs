//! Configurable Single / Dual / Multi-VI curve display grid for `Pandora - Characterization`.
//!
//! Sized to accommodate the maximum concurrent channel capacity of the largest supported
//! modular mainframe or multi-SMU bench (`MAX_VI_DISPLAY_PANES = 8`, e.g. a fully populated
//! 8-slot HP / Agilent 4142B or multi-instrument SMU bench).

use crate::theme::Palette;
use eframe::egui::{self, Color32, CornerRadius, RichText, Stroke};
use egui_plot::{Legend, Line, LineStyle, MarkerShape, Plot, PlotBounds, PlotPoints, Points};
use pandora_core::vi_tracer::{ViCurveTrace, ViSamplePoint, ViTracerConfig};
use pandora_instruments::smu::{SmuChannelSpec, SmuSourceMode};
use serde::{Deserialize, Serialize};

/// Maximum concurrent VI display panes (sized for an 8-slot modular mainframe or multi-SMU bench).
pub const MAX_VI_DISPLAY_PANES: usize = 8;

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
}

impl ViAxisQuantity {
    pub const ALL: [Self; 5] = [
        Self::VoltageV,
        Self::CurrentA,
        Self::PowerW,
        Self::StepParam,
        Self::ConductanceS,
    ];

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::VoltageV => "Voltage (V)",
            Self::CurrentA => "Current (I)",
            Self::PowerW => "Power (P)",
            Self::StepParam => "Step (Ib / Vgs)",
            Self::ConductanceS => "Conductance (I/V)",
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

/// Complete Multi-VI display manager state (up to `MAX_VI_DISPLAY_PANES = 8` concurrent plots).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ViMultiDisplayConfig {
    pub layout: ViDisplayLayout,
    pub multi_pane_count: usize,
    pub panes: Vec<ViDisplayPaneConfig>,
}

impl Default for ViMultiDisplayConfig {
    fn default() -> Self {
        Self {
            layout: ViDisplayLayout::Single,
            multi_pane_count: 4,
            panes: (0..MAX_VI_DISPLAY_PANES)
                .map(ViDisplayPaneConfig::default_for_index)
                .collect(),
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

/// Renders the Multi-VI toolbar + configurable Single / Dual / Multi-VI (up to 8) plot grid.
#[allow(clippy::too_many_arguments)]
pub fn draw_multi_vi_workspace(
    ctx: &egui::Context,
    ui: &mut egui::Ui,
    pal: &Palette,
    cfg: &ViTracerConfig,
    multi: &mut ViMultiDisplayConfig,
    live_traces: &[ViCurveTrace],
    reference_traces: &mut Vec<ViCurveTrace>,
    running: bool,
) {
    multi.ensure_capacity();
    let channels = cfg.active_channels();

    // Compact layout & reference toolbar
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("VI Display:").strong());
        for layout in ViDisplayLayout::ALL {
            if ui
                .selectable_label(multi.layout == layout, layout.label())
                .clicked()
            {
                multi.layout = layout;
            }
        }
        if multi.layout == ViDisplayLayout::MultiGrid {
            ui.separator();
            ui.label("Panes:");
            ui.add(
                egui::DragValue::new(&mut multi.multi_pane_count)
                    .range(1..=MAX_VI_DISPLAY_PANES)
                    .speed(0.1),
            );
        }
        if ui
            .button(format!("Match HW Channels ({})", channels.len()))
            .on_hover_text(
                "Scale VI display panes to the active instrument/mainframe channel count (up to 8)",
            )
            .clicked()
        {
            multi.match_hardware_channels(&channels);
        }
        ui.separator();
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

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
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
                        crate::theme::combo_box(format!("vi_pane_ch_{}", pane.pane_index))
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
                        crate::theme::combo_box(format!("vi_pane_x_{}", pane.pane_index))
                            .selected_text(pane.x_quantity.short_label())
                            .show_ui(ui, |ui| {
                                for q in ViAxisQuantity::ALL {
                                    ui.selectable_value(&mut pane.x_quantity, q, q.short_label());
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label("Y Axis:");
                        crate::theme::combo_box(format!("vi_pane_y_{}", pane.pane_index))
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

            let plot_id = format!("vi_tracer_xy_plot_{}", pane.pane_index);
            let mut plot = Plot::new(plot_id.clone())
                .width(inner_w)
                .height(inner_h)
                .x_axis_label(x_label)
                .y_axis_label(y_label)
                .y_grid_spacer(crate::theme::bounded_dynamic_y_grid_spacer(inner_h, None))
                .y_axis_formatter(crate::theme::bounded_dynamic_y_axis_formatter(None))
                .legend(Legend::default());
            if pane.fixed_bounds && pane.x_max > pane.x_min && pane.y_max > pane.y_min {
                plot = plot.auto_bounds(egui::Vec2b::new(false, false));
            }

            let resp = plot.show(ui, |plot_ui| {
                if pane.fixed_bounds && pane.x_max > pane.x_min && pane.y_max > pane.y_min {
                    plot_ui.set_plot_bounds(PlotBounds::from_min_max(
                        [pane.x_min, pane.y_min],
                        [pane.x_max, pane.y_max],
                    ));
                }
                crate::theme::apply_standalone_axis_locks(plot_ui, &plot_id);

                // Optional golden reference trace overlay (dashed)
                if pane.show_reference_overlay && !reference_traces.is_empty() {
                    for (idx, tr) in reference_traces.iter().enumerate() {
                        let pts: Vec<[f64; 2]> = tr
                            .points
                            .iter()
                            .map(|p| {
                                [
                                    pane.x_quantity.extract(p, pane.log_x),
                                    pane.y_quantity.extract(p, pane.log_y),
                                ]
                            })
                            .collect();
                        plot_ui.line(
                            Line::new(PlotPoints::new(pts))
                                .name(format!("Ref: {}", tr.label))
                                .color(pal.text_muted)
                                .style(LineStyle::dashed_dense())
                                .width(1.3_f32),
                        );
                        let _ = idx;
                    }
                }

                // Live traces + compliance markers + hover/context-menu points
                let mut comp_pts = Vec::new();
                let mut hover_pts = Vec::new();
                for (idx, tr) in live_traces.iter().enumerate() {
                    let col = trace_colors[idx % trace_colors.len()];
                    let pts: Vec<[f64; 2]> = tr
                        .points
                        .iter()
                        .map(|p| {
                            let xv = pane.x_quantity.extract(p, pane.log_x);
                            let yv = pane.y_quantity.extract(p, pane.log_y);
                            if p.compliance_hit {
                                comp_pts.push([xv, yv]);
                            }
                            hover_pts.push(crate::theme::GenericPlotPoint {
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
                            [xv, yv]
                        })
                        .collect();
                    plot_ui.line(
                        Line::new(PlotPoints::new(pts))
                            .name(tr.label.clone())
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
                crate::theme::snap_generic_plot_point(plot_ui, pal, &hover_pts)
            });
            crate::theme::draw_plot_reset_zoom_button(ui, pal, &resp.response, &plot_id, 0);
            let _ = crate::theme::handle_generic_plot_hover_and_context_menu(
                &resp.response,
                pal,
                resp.inner.as_ref(),
                &plot_id,
            );
            plot_h_measured = resp.response.rect.height();
            plot_right_measured = resp.response.rect.right();
        });

    (plot_h_measured, plot_right_measured)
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
