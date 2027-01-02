//! Workspace 5: Multi-Unit HP/Agilent/Keysight 3458A `CAL? 72` & `U180` Long-Term Stability,
//! Tempco Projection, Short-Term Noise, and NPLC Aperture-Linearity Monitor.
//! Runs continuously in the background on a dedicated worker thread before, during, and after
//! calibration campaigns, with crash/reboot-resilient CSV logging and external log ingestion.

use crate::app::{Cal5700App, Cal72SlotUiState, DriftLabSubView, EndpointFormState};
use crate::grid::{Cell, Grid};
use crate::panels::cal72_analyzer_ui::Cal72AnalyzerPanel;
use crate::theme::{
    apply_plot_zoom_and_preset_bounds, apply_time_axis_plot_zoom_and_bounds,
    begin_plot_safe_scroll_area, bounded_dynamic_y_axis_formatter, bounded_dynamic_y_grid_spacer,
    card_frame, configure_time_axis_plot, decimate_minmax_pts, draw_external_legend, draw_pill,
    draw_plot_reset_zoom_button, handle_graph_point_context_menu, interactive_plot,
    mark_scroll_content_origin, remaining_viewport_height, set_plot_x_link_group,
    show_snapped_hover_tooltip, snap_plot_cursor, with_subtle_plot_grid, GraphPointContextAction,
    GraphPointContextTarget, LegendGlyph, Palette, SnapSeries, SnappedDatapoint,
};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{GridMark, HLine, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon};
use pandora_core::{
    analyze_slot_with_limit, available_constants_in_samples, canonical_constant_key_for_index,
    constant_display_label, constant_short_title, hp3458a_constant_official_name,
    hp3458a_constant_source_group, Cal72PollMode, Cal72SlotAnalysis, EngineCommand,
    ExternalLogFormat, U180HealthVerdict, APERTURE_OFFSET_WATCH_PPM, NOISE_WATCH_NPLC100_PPM,
};
use pandora_transport::{DiscoveredResource, EndpointConfig};
use std::ops::RangeInclusive;

pub struct Cal72MonitorPanel;

/// Returns the UNIX timestamp (seconds) of the first valid measurement sample in `eff_samples`,
/// matching `reanchor_samples_at_epoch` so legacy `FAULT` rows never shift `Temp-Norm` traces or
/// hover `Elapsed` readouts.
pub(crate) fn slot_origin_unix_for(eff_samples: &[pandora_core::Cal72Sample]) -> Option<f64> {
    eff_samples
        .iter()
        .find(|p| p.has_valid_cal72())
        .or_else(|| eff_samples.iter().find(|p| !p.is_fault()))
        .or_else(|| eff_samples.first())
        .map(|p| pandora_core::datetime_to_unix_secs(p.timestamp_utc))
}

/// Resolves the UNIX origin timestamp for the hovered series in Stacked Monitor `Timestamp` mode
/// so hover `Elapsed` readouts reflect the hovered slot's own Epoch / Origin.
pub(crate) fn resolve_hovered_slot_origin_unix(
    slots: &[Cal72SlotUiState],
    series_name: &str,
    fallback_unix: f64,
) -> f64 {
    let matched = slots
        .iter()
        .find(|s| s.visible_on_plot && !s.samples.is_empty() && series_name.starts_with(&s.label))
        .or_else(|| {
            slots.iter().find(|s| {
                s.visible_on_plot && !s.samples.is_empty() && series_name.contains(&s.label)
            })
        });
    matched
        .and_then(|s| {
            s.epoch_origin_utc
                .map(pandora_core::datetime_to_unix_secs)
                .or_else(|| slot_origin_unix_for(s.epoch_samples()))
        })
        .unwrap_or(fallback_unix)
}

/// Resolves the SN18A drift-limit cone origin in Stacked Monitor `Timestamp` mode.
/// When a unified global UTC Epoch is active, anchors the cone to that shared UTC epoch.
/// Otherwise falls back to the focused / sole custom-epoch visible slot.
pub(crate) fn resolve_sn18a_cone_origin_unix(
    slots: &[Cal72SlotUiState],
    selected_slot_idx: usize,
    fallback_unix: f64,
) -> f64 {
    if let Some(t_epoch) = slots
        .iter()
        .find(|s| s.visible_on_plot && s.epoch_origin_utc.is_some())
        .and_then(|s| s.epoch_origin_utc)
    {
        return pandora_core::datetime_to_unix_secs(t_epoch);
    }
    let custom_visible: Vec<(usize, &Cal72SlotUiState)> = slots
        .iter()
        .enumerate()
        .filter(|(_, s)| s.visible_on_plot && !s.samples.is_empty() && s.has_custom_epoch())
        .collect();
    if custom_visible.is_empty() {
        return fallback_unix;
    }
    if let Some(focused) = slots.get(selected_slot_idx) {
        if focused.visible_on_plot && !focused.samples.is_empty() && focused.has_custom_epoch() {
            if let Some(orig) = slot_origin_unix_for(focused.epoch_samples()) {
                return orig;
            }
        }
    }
    if custom_visible.len() == 1 {
        if let Some(orig) = slot_origin_unix_for(custom_visible[0].1.epoch_samples()) {
            return orig;
        }
    }
    if let Some(focused) = slots.get(selected_slot_idx) {
        if focused.visible_on_plot && !focused.samples.is_empty() {
            if let Some(orig) = slot_origin_unix_for(focused.epoch_samples()) {
                return orig;
            }
        }
    }
    fallback_unix
}

/// Resolves a snapped 3458A plot point to its exact `(slot_idx, sample_idx)` and UTC timestamp.
pub(crate) fn resolve_cal72_context_target(
    slots: &[Cal72SlotUiState],
    snap: &SnappedDatapoint,
    time_mode: pandora_core::GraphTimeAxisMode,
    x_is_temp: bool,
    fixed_slot: Option<usize>,
) -> Option<GraphPointContextTarget> {
    let slot_idx = if let Some(idx) = fixed_slot {
        (idx < slots.len() && !slots[idx].samples.is_empty()).then_some(idx)?
    } else {
        slots
            .iter()
            .enumerate()
            .find(|(_, s)| !s.samples.is_empty() && snap.series_name.starts_with(&s.label))
            .or_else(|| {
                slots
                    .iter()
                    .enumerate()
                    .find(|(_, s)| !s.samples.is_empty() && snap.series_name.contains(&s.label))
            })
            .or_else(|| {
                slots
                    .iter()
                    .enumerate()
                    .find(|(_, s)| s.visible_on_plot && !s.samples.is_empty())
            })
            .map(|(i, _)| i)?
    };

    let slot = &slots[slot_idx];
    let origin_idx = slot.effective_epoch_idx();
    let origin_t0 = slot.epoch_origin_utc.or_else(|| {
        slot.samples[origin_idx..]
            .iter()
            .find(|s| s.has_valid_cal72())
            .or_else(|| slot.samples.get(origin_idx))
            .map(|s| s.timestamp_utc)
    });
    let rel_secs = |s: &pandora_core::Cal72Sample| -> f64 {
        if let Some(t0) = origin_t0 {
            if slot.epoch_origin_utc.is_some() || origin_idx > 0 {
                return ((s.timestamp_utc - t0).num_milliseconds() as f64 / 1_000.0).max(0.0);
            }
        }
        (s.elapsed_hours * 3_600.0).max(0.0)
    };
    let (local_idx, sample) = slot.samples[origin_idx..]
        .iter()
        .enumerate()
        .filter(|(_, s)| {
            !s.is_fault()
                && if x_is_temp {
                    s.temp_c.is_finite()
                } else {
                    s.has_valid_cal72() || s.temp_c.is_finite()
                }
        })
        .min_by(|(_, a), (_, b)| {
            let da = if x_is_temp {
                (a.temp_c - snap.x).abs()
            } else if time_mode.is_timestamp() {
                (pandora_core::datetime_to_unix_secs(a.timestamp_utc) - snap.x).abs()
            } else {
                (rel_secs(a) - snap.x).abs()
            };
            let db = if x_is_temp {
                (b.temp_c - snap.x).abs()
            } else if time_mode.is_timestamp() {
                (pandora_core::datetime_to_unix_secs(b.timestamp_utc) - snap.x).abs()
            } else {
                (rel_secs(b) - snap.x).abs()
            };
            da.total_cmp(&db)
        })?;
    let sample_idx = origin_idx + local_idx;

    Some(GraphPointContextTarget {
        series_name: snap.series_name.clone(),
        color: snap.color,
        timestamp_utc: sample
            .timestamp_utc
            .format("%Y-%m-%d %H:%M:%S UTC")
            .to_string(),
        elapsed_label: pandora_core::format_elapsed_engineering(rel_secs(sample)),
        slot_idx,
        sample_idx,
        has_custom_epoch: slot.has_custom_epoch(),
    })
}

/// Applies the user's chosen right-click graph point context menu action.
pub(crate) fn apply_graph_point_action(
    app: &mut Cal5700App,
    action: Option<GraphPointContextAction>,
) {
    match action {
        Some(GraphPointContextAction::CopyTimestamp(ts)) => {
            app.push_log(
                pandora_core::LogLevel::Info,
                format!("Copied sample timestamp to clipboard: {ts}"),
            );
        }
        Some(GraphPointContextAction::ShowInTable {
            slot_idx,
            sample_idx,
        }) => {
            app.jump_to_cal72_table_sample(slot_idx, sample_idx);
        }
        Some(GraphPointContextAction::Annotate {
            slot_idx,
            sample_idx,
        }) => {
            app.jump_to_cal72_annotate_sample(slot_idx, sample_idx);
        }
        Some(GraphPointContextAction::SetEpochOrigin {
            slot_idx,
            sample_idx,
        }) => {
            app.set_cal72_epoch_origin(slot_idx, sample_idx);
        }
        Some(GraphPointContextAction::ResetEpochOrigin { .. }) => {
            app.reset_cal72_epoch_origin(None);
        }
        None => {}
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Cal72YModeUiState {
    pub absolute_mode: bool,
    pub fixed_span_enabled: bool,
    pub fixed_span_ppm: f64,
    pub fixed_span_abs: f64,
    pub last_abs_key: String,
    pub thp_submode: usize,
}

impl Default for Cal72YModeUiState {
    fn default() -> Self {
        Self {
            absolute_mode: false,
            fixed_span_enabled: false,
            fixed_span_ppm: 1.0,
            fixed_span_abs: 0.000_010,
            last_abs_key: String::new(),
            thp_submode: 0,
        }
    }
}

pub(crate) fn load_y_mode_state(ctx: &egui::Context) -> Cal72YModeUiState {
    ctx.data(|d| {
        d.get_temp::<Cal72YModeUiState>(egui::Id::new("cal72_y_mode_ui_state"))
            .unwrap_or_default()
    })
}

pub(crate) fn save_y_mode_state(ctx: &egui::Context, st: Cal72YModeUiState) {
    ctx.data_mut(|d| {
        d.insert_temp(egui::Id::new("cal72_y_mode_ui_state"), st);
    });
}

pub(crate) fn constant_unit_suffix(key: &str) -> &'static str {
    let trimmed = key.trim();
    if matches!(trimmed, "CAL2" | "CAL_7V") || trimmed == "CAL2_LTZ" {
        return " V";
    }
    if matches!(trimmed, "CAL1" | "CAL_40K") {
        return " Ω";
    }
    if matches!(
        trimmed,
        "CAL175_ACAL_DCV_TEMP"
            | "CAL176_ACAL_OHMS_TEMP"
            | "CAL176_ACAL_TEMP"
            | "CAL177_ACAL_AC_TEMP"
            | "CAL59_CAL10V_TEMP"
            | "CAL59_EXT_TEMP"
    ) {
        return " °C";
    }
    if let Some(rest) = trimmed.strip_prefix("CAL") {
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(idx) = digits.parse::<u16>() {
            return match idx {
                1 => " Ω",
                2 => " V",
                58..=60 | 175..=177 => " °C",
                _ => "",
            };
        }
    }
    ""
}

pub(crate) fn format_abs_y_tick(mark: GridMark, range: &RangeInclusive<f64>) -> String {
    let v = mark.value;
    let span = (range.end() - range.start()).abs().max(1e-15);
    if v != 0.0 && (v.abs() >= 1e7 || v.abs() < 1e-4) {
        return format!("{v:.6E}");
    }
    let decimals = ((-span.log10()).ceil() as i32 + 2).clamp(2, 10) as usize;
    format!("{v:.decimals$}")
}

pub(crate) fn format_abs_value_with_unit(val: f64, unit_suffix: &str) -> String {
    if val != 0.0 && (val.abs() >= 1e7 || val.abs() < 1e-4) {
        format!("{val:.8E}{unit_suffix}")
    } else if val.abs() >= 1000.0 {
        format!("{val:.4}{unit_suffix}")
    } else if val.abs() >= 10.0 {
        format!("{val:.6}{unit_suffix}")
    } else {
        format!("{val:.8}{unit_suffix}")
    }
}

const SIM_PROFILES: [(&str, &str); 4] = [
    (
        "hp3458a_ref",
        "Ref Grade Opt 002 (+0.015 ppm/d, -0.11 ppm/°C)",
    ),
    (
        "hp3458a_good",
        "Healthy Standard (-0.042 ppm/d, -0.24 ppm/°C)",
    ),
    (
        "hp3458a_sn18a",
        "SN18A U180 Drift (+0.68 ppm/d > 0.43 limit)",
    ),
    (
        "hp3458a_tempco",
        "Elevated Tempco (-0.15 ppm/d, -0.62 ppm/°C)",
    ),
];

impl Cal72MonitorPanel {
    pub fn slot_color(idx: usize, is_dark: bool) -> Color32 {
        // Okabe-Ito color-vision-deficiency-safe 6-unit palette
        let light_cols = [
            Color32::from_rgb(0, 114, 178),  // Okabe Blue
            Color32::from_rgb(0, 148, 108),  // Okabe Bluish-Green
            Color32::from_rgb(198, 93, 0),   // Okabe Orange / Amber
            Color32::from_rgb(162, 59, 128), // Okabe Reddish-Purple
            Color32::from_rgb(3, 105, 161),  // Deep Cyan-Blue
            Color32::from_rgb(185, 56, 12),  // Okabe Vermilion
        ];
        let dark_cols = [
            Color32::from_rgb(86, 180, 233),  // Okabe Sky Blue (#56B4E9)
            Color32::from_rgb(0, 196, 143),   // Okabe Bluish-Green (#00C48F)
            Color32::from_rgb(230, 159, 0),   // Okabe Orange (#E69F00)
            Color32::from_rgb(204, 121, 167), // Okabe Reddish-Purple (#CC79A7)
            Color32::from_rgb(56, 189, 248),  // Bright Cyan
            Color32::from_rgb(240, 110, 52),  // Okabe Vermilion
        ];
        if is_dark {
            dark_cols[idx % dark_cols.len()]
        } else {
            light_cols[idx % light_cols.len()]
        }
    }

    pub fn verdict_colors(verdict: U180HealthVerdict, pal: &Palette) -> (Color32, Color32) {
        match verdict {
            U180HealthVerdict::CollectingBaseline | U180HealthVerdict::WarmingUpNominal => {
                (pal.accent_fg(), pal.accent_soft_bg)
            }
            U180HealthVerdict::ReferenceGrade => (Color32::WHITE, pal.good),
            U180HealthVerdict::HealthyPass => (Color32::WHITE, pal.pass),
            U180HealthVerdict::MarginalWatch => (Color32::from_rgb(20, 20, 20), pal.weak),
            U180HealthVerdict::Sn18aDriftFail | U180HealthVerdict::CriticalHardwareFault => {
                (Color32::WHITE, pal.bad)
            }
        }
    }

    fn verdict_severity_rank(verdict: U180HealthVerdict) -> u8 {
        match verdict {
            U180HealthVerdict::CriticalHardwareFault => 6,
            U180HealthVerdict::Sn18aDriftFail => 5,
            U180HealthVerdict::MarginalWatch => 4,
            U180HealthVerdict::HealthyPass => 3,
            U180HealthVerdict::ReferenceGrade => 2,
            U180HealthVerdict::WarmingUpNominal => 1,
            U180HealthVerdict::CollectingBaseline => 0,
        }
    }

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if let DriftLabSubView::UnitAnalyzer(open_idx) = app.drift_subview {
            Cal72AnalyzerPanel::show(app, ui, pal, open_idx);
            return;
        }

        let scroll_out = begin_plot_safe_scroll_area(ui)
            .id_salt("cal72_monitor_main_scroll")
            .show(ui, |ui| {
                mark_scroll_content_origin(ui);
                match app.drift_subview {
                    DriftLabSubView::StackedMonitor => {
                        Self::show_stacked_graphs_card(app, ui, pal);
                    }
                    DriftLabSubView::SetupAndSchedule => {
                        Self::show_setup_and_import_drawer(app, ui, pal);
                    }
                    DriftLabSubView::Datalogger => {
                        crate::panels::datalogger_3458a::Datalogger3458aPanel::show(app, ui, pal);
                    }
                    DriftLabSubView::TempcoAndTables => {
                        Self::show_tables_and_projections_card(app, ui, pal);
                    }
                    DriftLabSubView::SessionAndImport => {
                        Self::show_session_and_import_workspace(app, ui, pal);
                    }
                    DriftLabSubView::Adjustment => {
                        crate::panels::service_3458a::Service3458aPanel::show_adjustment(
                            app, ui, pal,
                        );
                    }
                    DriftLabSubView::Service => {
                        crate::panels::service_3458a::Service3458aPanel::show_service(app, ui, pal);
                    }
                    DriftLabSubView::GpibBusMonitor | DriftLabSubView::WebAndService => {}
                    DriftLabSubView::UnitAnalyzer(idx) => {
                        Cal72AnalyzerPanel::show(app, ui, pal, idx);
                    }
                }
            });
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                egui::Id::new("cal72_monitor_scroll_active"),
                (scroll_out.content_size.y, scroll_out.inner_rect.height()),
            );
        });

        Cal72AnalyzerPanel::show_file_browser_modal(app, ui.ctx(), pal);
    }

    fn show_session_and_import_workspace(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let total_pts: usize = app.cal72_slots.iter().map(|s| s.samples.len()).sum();
        let resolved_dir = pandora_transport::resolve_app_path(std::path::Path::new(
            app.cal72_log_dir_text.trim(),
        ));

        ui.heading(RichText::new("Session & Data Import").color(pal.table_chart_title));
        ui.label(
            RichText::new(
                "Reload saved 3458A stability CSV histories, archive and start a fresh Day-0 session, or import external DMM logs for analysis.",
            )
            .color(pal.text_secondary),
        );
        ui.add_space(10.0);

        // Card 1: Session Data Reload & New Fresh Session
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Session Data Reload & Fresh Session")
                        .size(15.5)
                        .strong()
                        .color(pal.text_primary),
                );
                draw_pill(
                    ui,
                    &format!("{total_pts} loaded samples"),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("Active log directory: {}", resolved_dir.display()))
                    .monospace()
                    .size(11.8)
                    .color(pal.text_muted),
            );
            ui.add_space(8.0);

            ui.horizontal_wrapped(|ui| {
                let reload_btn = egui::Button::new(
                    RichText::new("Session Data Reload (Reload Saved CSVs from Disk)")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.accent);
                if ui
                    .add(reload_btn)
                    .on_hover_text("Reload all saved per-slot session CSV files from the active log directory without resetting Day-0")
                    .clicked()
                {
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::LoadOrResumeCal72Session {
                            log_dir: resolved_dir.clone(),
                            allow_auto_resume: false,
                        });
                }

                let fresh_btn = egui::Button::new(
                    RichText::new("New Fresh Session (Archive CSVs & Reset Day-0)...")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.fail);
                if ui
                    .add(fresh_btn)
                    .on_hover_text("Archive current session CSVs into a timestamped backup folder and reset Day-0 baselines")
                    .clicked()
                {
                    app.fresh_session_modal_open = true;
                }
            });
        });

        ui.add_space(12.0);

        // Card 2: Import Data for Analysis (all supported log importers + example templates)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new("Import Data for Analysis")
                    .size(15.5)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.label(
                RichText::new(
                    "Import external 3458A CAL? 72 / stability logs or DSV datasets into any meter slot for drift, tempco, and Allan deviation analysis.",
                )
                .size(12.0)
                .color(pal.text_secondary),
            );
            ui.add_space(8.0);

            ui.label(
                RichText::new("Supported Log Importers:")
                    .size(12.5)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for fmt in [
                    ExternalLogFormat::AutoDetect,
                    ExternalLogFormat::IanJohnstonWinGpib,
                    ExternalLogFormat::Tin3458aDiag,
                    ExternalLogFormat::XdevsX18Dsv,
                    ExternalLogFormat::XdevsLegacyKeyValDsv,
                    ExternalLogFormat::TestController,
                    ExternalLogFormat::GenericDelimited,
                ] {
                    if ui.button(fmt.menu_label()).clicked() {
                        app.open_import_modal_for_format(fmt);
                    }
                }
            });

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(6.0);

            ui.label(
                RichText::new("Save Example Import Template:")
                    .size(12.5)
                    .strong()
                    .color(pal.text_primary),
            );
            ui.label(
                RichText::new(
                    "Generate a ready-to-edit example file showing expected columns and formatting for any supported external format.",
                )
                .size(11.8)
                .color(pal.text_muted),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for fmt in [
                    ExternalLogFormat::GenericDelimited,
                    ExternalLogFormat::IanJohnstonWinGpib,
                    ExternalLogFormat::Tin3458aDiag,
                    ExternalLogFormat::XdevsX18Dsv,
                    ExternalLogFormat::XdevsLegacyKeyValDsv,
                    ExternalLogFormat::TestController,
                ] {
                    if ui.button(fmt.menu_label()).clicked() {
                        app.save_import_format_template(fmt);
                    }
                }
            });
        });
    }

    fn draw_help_badge(ui: &mut egui::Ui, pal: &Palette, tooltip: &str) {
        let lbl = egui::Label::new(
            RichText::new("(?)")
                .monospace()
                .size(12.0)
                .strong()
                .color(pal.accent_fg()),
        )
        .sense(egui::Sense::hover());
        ui.add(lbl).on_hover_text(tooltip);
    }

    fn draw_empty_plot_waiting_overlay(
        ui: &egui::Ui,
        plot_rect: egui::Rect,
        y_axis_gutter: f32,
        pal: &Palette,
        headline: &str,
        subline: &str,
    ) {
        let canvas_left = (plot_rect.left() + y_axis_gutter).min(plot_rect.right() - 20.0);
        let canvas =
            egui::Rect::from_min_max(egui::pos2(canvas_left, plot_rect.top()), plot_rect.max);
        if canvas.width() < 120.0 || canvas.height() < 56.0 {
            return;
        }
        let painter = ui.painter_at(canvas);
        let head_galley = painter.layout_no_wrap(
            headline.to_string(),
            egui::FontId::proportional(13.0),
            pal.text_primary,
        );
        let sub_galley = painter.layout_no_wrap(
            subline.to_string(),
            egui::FontId::proportional(11.4),
            pal.text_muted,
        );
        let box_w = (head_galley.size().x.max(sub_galley.size().x) + 32.0)
            .min((canvas.width() - 16.0).max(80.0));
        let box_h = head_galley.size().y + sub_galley.size().y + 20.0;
        let card = egui::Rect::from_center_size(canvas.center(), egui::vec2(box_w, box_h));
        let bg = if pal.is_dark {
            Color32::from_rgba_unmultiplied(20, 26, 36, 236)
        } else {
            Color32::from_rgba_unmultiplied(248, 250, 252, 240)
        };
        painter.rect_filled(card, CornerRadius::same(7), bg);
        painter.rect_stroke(
            card,
            CornerRadius::same(7),
            Stroke::new(1.0_f32, pal.border_strong),
            egui::StrokeKind::Inside,
        );
        let head_pos = egui::pos2(
            card.center().x - head_galley.size().x * 0.5,
            card.top() + 8.0,
        );
        let sub_pos = egui::pos2(
            card.center().x - sub_galley.size().x * 0.5,
            head_pos.y + head_galley.size().y + 4.0,
        );
        painter.galley(head_pos, head_galley, pal.text_primary);
        painter.galley(sub_pos, sub_galley, pal.text_muted);
    }

    fn show_setup_and_import_drawer(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal_wrapped(|ui| {
                ui.heading(
            RichText::new("Meters, Parallel ACAL Schedule & I/O Timeouts")
                .color(pal.table_chart_title),
        );
            });
            ui.add_space(6.0);

            let slot_conflicts = app.build_cal72_config().duplicate_endpoint_conflicts();
            if !slot_conflicts.is_empty() {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(220, 38, 38, 28))
                    .stroke(Stroke::new(1.5_f32, pal.hv_danger))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("Duplicate 3458A Slot Connection Endpoint")
                                .size(13.5)
                                .strong()
                                .color(pal.hv_danger),
                        );
                        for c in &slot_conflicts {
                            ui.label(
                                RichText::new(&c.message)
                                    .size(12.0)
                                    .color(pal.text_primary),
                            );
                        }
                    });
                ui.add_space(6.0);
            }

            // 1. Schedule, Mode, Timeouts & Parallel ACAL Wait
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Cycle Mode:").strong());
                let poll_modes = [
                    Cal72PollMode::AcalDcvAndQuery,
                    Cal72PollMode::AcalAllAndQuery,
                    Cal72PollMode::PassiveReadOnly,
                ];
                let poll_cb = egui::ComboBox::from_id_salt("cal72_poll_mode")
                    .selected_text(match app.cal72_poll_mode {
                        Cal72PollMode::AcalDcvAndQuery => "Parallel ACAL DCV + All CAL? Constants",
                        Cal72PollMode::AcalAllAndQuery => "Parallel ACAL ALL + All CAL? Constants",
                        Cal72PollMode::PassiveReadOnly => "Passive Read-Only (No ACAL)",
                    })
                    .width(265.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut app.cal72_poll_mode,
                            Cal72PollMode::AcalDcvAndQuery,
                            "Parallel ACAL DCV + Read All CAL? Constants (Recommended)",
                        );
                        ui.selectable_value(
                            &mut app.cal72_poll_mode,
                            Cal72PollMode::AcalAllAndQuery,
                            "Parallel ACAL ALL + Read All CAL? Constants (DCV + OHMS + AC)",
                        );
                        ui.selectable_value(
                            &mut app.cal72_poll_mode,
                            Cal72PollMode::PassiveReadOnly,
                            "Passive Read-Only (TEMP? + All CAL? Constants, No ACAL)",
                        );
                    });
                let cur_pm = poll_modes
                    .iter()
                    .position(|m| *m == app.cal72_poll_mode)
                    .unwrap_or(0);
                if let Some(next_pm) = crate::panels::wheel_step_index(
                    ui,
                    poll_cb.response.rect,
                    cur_pm,
                    poll_modes.len(),
                ) {
                    app.cal72_poll_mode = poll_modes[next_pm];
                }

                ui.separator();
                ui.label(RichText::new("Interval:").strong());
                let mut schedule_changed = false;
                for &(mins, lbl) in &[
                    (60u32, "1h"),
                    (240, "4h"),
                    (360, "6h"),
                    (720, "12h"),
                    (1440, "24h"),
                ] {
                    let active = app.cal72_interval_minutes == mins;
                    if ui.selectable_label(active, lbl).clicked() && app.cal72_interval_minutes != mins
                    {
                        app.cal72_interval_minutes = mins;
                        schedule_changed = true;
                    }
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut app.cal72_interval_minutes)
                            .range(1..=10080)
                            .suffix(" min"),
                    )
                    .changed()
                {
                    schedule_changed = true;
                }

                let any_sim = app
                    .cal72_slots
                    .iter()
                    .any(|s| s.enabled && s.ep_form.backend_idx == 4);
                if any_sim {
                    ui.label("Sim Tick:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut app.cal72_sim_accel_secs)
                                .range(1..=3600)
                                .suffix(" s"),
                        )
                        .changed()
                    {
                        schedule_changed = true;
                    }
                }
                if schedule_changed && app.cal72_active {
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::UpdateCal72Schedule {
                            interval_minutes: app.cal72_interval_minutes.max(1),
                            sim_accelerated_secs: app.cal72_sim_accel_secs,
                        });
                }

                ui.separator();
                ui.label("CSV Folder:");
                ui.add(
                    egui::TextEdit::singleline(&mut app.cal72_log_dir_text).desired_width(135.0),
                );
                if ui.small_button("Reload CSVs").clicked() {
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::LoadOrResumeCal72Session {
                            log_dir: pandora_transport::resolve_app_path(std::path::Path::new(
                                app.cal72_log_dir_text.trim(),
                            )),
                            allow_auto_resume: false,
                        });
                }
            });

            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("I/O Timeout:").strong());
                ui.add(
                    egui::DragValue::new(&mut app.cal72_io_timeout_secs)
                        .range(2..=4_294_967)
                        .suffix(" s"),
                );
                Self::draw_help_badge(
                    ui,
                    pal,
                    "Socket/RPC timeout per command. If a VXI-11, Prologix, or VISA instrument does not reply within this limit, monitoring immediately aborts all operations and reports the exact device, gateway, GPIB bus, and PAD.",
                );

                ui.separator();
                ui.label(RichText::new("Parallel ACAL DCV Wait:").strong());
                ui.add(
                    egui::DragValue::new(&mut app.cal72_acal_dcv_wait_secs)
                        .range(10..=1800)
                        .suffix(" s"),
                );
                ui.label(RichText::new("ACAL ALL Wait:").strong());
                ui.add(
                    egui::DragValue::new(&mut app.cal72_acal_all_wait_secs)
                        .range(30..=3600)
                        .suffix(" s"),
                );
                Self::draw_help_badge(
                    ui,
                    pal,
                    "Multi-meter parallel ACAL procedure: sends INBUF ON + ACAL across all enabled 3458As first, waits this duration simultaneously (interruptible within 200 ms via STOP ALL), verifies IEEE-488 STB bit 4 (Ready), then reads ERRSTR?, TEMP?, and all CAL? constants sequentially.",
                );

                ui.separator();
                ui.label(RichText::new("Drift Limit:").strong());
                let mut lim_changed = false;
                for &(preset_lim, chip) in &[
                    (0.025_f64, "0.025"),
                    (0.05_f64, "0.05 (Lab)"),
                    (0.43_f64, "0.43 (SN18A)"),
                ] {
                    if ui
                        .selectable_label(
                            (app.cal72_drift_limit_ppm_day - preset_lim).abs() < 0.002,
                            chip,
                        )
                        .clicked()
                    {
                        app.cal72_drift_limit_ppm_day = preset_lim;
                        lim_changed = true;
                    }
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut app.cal72_drift_limit_ppm_day)
                            .speed(0.005)
                            .range(0.005..=50.0)
                            .fixed_decimals(3)
                            .suffix(" ppm/d"),
                    )
                    .changed()
                {
                    lim_changed = true;
                }
                if lim_changed {
                    app.recompute_all_slot_verdicts();
                }
            });

            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Optional Front-Short Probes:").strong());
                ui.checkbox(
                    &mut app.cal72_run_noise_probe,
                    "Zero-Short DCV 10V Noise",
                );
                Self::draw_help_badge(
                    ui,
                    pal,
                    "Requires a low-thermal copper short on the 3458A Front HI-LO terminals! Measures N samples on the 10 V DCV range after ACAL to log A3 ADC RMS noise and 1-step Allan deviation. Keep OFF when measuring live external references or open terminals.",
                );
                if app.cal72_run_noise_probe {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Integration Time (NPLC):").strong());
                for &nplc in &[10.0_f64, 100.0] {
                    if ui.selectable_label((app.cal72_noise_nplc - nplc).abs() < 0.1, format!("{nplc:.0}")).clicked() {
                        app.cal72_noise_nplc = nplc;
                    }
                }

                let ms = app.cal72_noise_nplc * (1000.0 / 60.0);
                let nmrr = if app.cal72_noise_nplc >= 1.0 { "≥60 dB" } else { "None" };
                ui.label(RichText::new(format!("Aperture: {:.1} ms @ 60 Hz • NMRR: {}", ms, nmrr)).size(12.2).color(pal.text_muted));

                ui.label("Samples:");
                ui.add(egui::DragValue::new(&mut app.cal72_noise_samples).range(3..=100));
            });
                }

                ui.separator();
                ui.checkbox(
                    &mut app.cal72_run_aperture_probe,
                    "Zero-Short NPLC 1 vs 100 Linearity",
                );
                Self::draw_help_badge(
                    ui,
                    pal,
                    "Requires a Front HI-LO short! Compares DCV 10V zero readings at NPLC 1 vs NPLC 100 to detect A3 U180 switch charge-injection nonlinearity (>0.25 ppm). Keep OFF unless inputs are shorted.",
                );

                ui.separator();
                ui.checkbox(
                    &mut app.cal72_auto_resume_on_launch,
                    "Resume Schedule on App Restart",
                );
                Self::draw_help_badge(
                    ui,
                    pal,
                    "When enabled, if the host PC reboots while a multi-week stability run is active, relaunching 3458aStudy automatically reloads the CSV history and resumes scheduled ACAL cycles.",
                );
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Lab Environmental Sensors:").strong());
                ui.label(
                    RichText::new(app.config.lab_config.sensors.summary_badge())
                        .color(pal.text_muted),
                );
                if ui
                    .small_button("Configure in Lab Configuration...")
                    .on_hover_text(
                        "Configure Lab Details, T/RH/P Sensors, Optional Weather, and Graph/Report Inclusion in the unified Lab Configuration panel",
                    )
                    .clicked()
                {
                    app.lab_config_ui.open = true;
                }
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // 2. Multi-3458A Slot Cards (4 default slots, `+ Add 3458A Unit` supports any N!)
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Monitored 3458A Instruments ({} configured — select up to 4 primary or add more)",
                        app.cal72_slots.len()
                    ))
                    .strong(),
                );
                if ui.small_button("+ Add 3458A Slot").clicked() {
                    let next_num = app.cal72_slots.len() + 1;
                    let pad = (21 + next_num as u8).min(30);
                    let use_sim = app
                        .cal72_slots
                        .first()
                        .is_some_and(|s| s.ep_form.backend_idx == 4);
                    let mut ep = EndpointFormState::default_meter(use_sim);
                    ep.visa_resource = format!("GPIB0::{pad}::INSTR");
                    ep.prologix_pad = pad;
                    ep.usb_pad = pad;
                    ep.vxi11_pad = pad;
                    ep.sim_pad = pad;
                    ep.sim_profile = "hp3458a_good".into();
                    let lim = app.cal72_drift_limit_ppm_day;
                    app.cal72_slots.push(Cal72SlotUiState {
                        slot_id: format!("slot_{next_num}"),
                        label: format!("3458A #{next_num}"),
                        enabled: true,
                        visible_on_plot: true,
                        ep_form: ep,
                        csv_path: None,
                        samples: Vec::new(),
                        analysis: analyze_slot_with_limit(&format!("slot_{next_num}"), &[], lim),
                        confirm_reset_armed: false,
                        blank_display: false,
                        keep_display_name: false,
                        display_state: None,
                        display_pending: false,
                        epoch_origin_idx: None,
                        epoch_origin_utc: app.cal72_epoch_origin_utc,
                        cached_available_constants: Vec::new(),
                        cached_epoch_samples: Vec::new(),
                        last_fault: None,
                    });
                }
                if ui.small_button("Scan VISA").clicked() {
                    let _ = app.channels.cmd_tx.send(EngineCommand::ScanVisaResources);
                }
                if ui
                    .small_button("+ Scan GPIB Bus (ID? / *IDN?)...")
                    .on_hover_text("Open the non-invasive GPIB Bus Scanner (PAD 1..30) to discover 3458A units even with dark/dead displays")
                    .clicked()
                {
                    app.open_gpib_bus_scanner(crate::app::GpibScannerReturnTarget::MetersAndSchedule);
                }
            });

            ui.add_space(6.0);
            let discovered = app.discovered_visa.clone();
            let mut remove_idx: Option<usize> = None;
            let mut reset_idx: Option<usize> = None;
            let mut open_deep_idx: Option<usize> = None;
            let mut toggle_disp_idx: Option<usize> = None;
            let mut validate_slot_req: Option<(usize, bool)> = None;
            let mut restore_disp_slot_idx: Option<usize> = None;
            let mut keep_name_changed = false;

            let slot_count = app.cal72_slots.len();
            let row_pairs = slot_count.div_ceil(2);
            for pair_r in 0..row_pairs {
                ui.columns(2, |cols| {
                    for (sub_c, col_ui) in cols.iter_mut().enumerate().take(2) {
                        let s_idx = pair_r * 2 + sub_c;
                        if s_idx >= app.cal72_slots.len() {
                            continue;
                        }
                        let col_swatch = Self::slot_color(s_idx, pal.is_dark);
                        let can_remove = s_idx >= 4;
                        let cycle_active = app.cal72_polling_now;
                        let val_key = format!("cal72_{}", app.cal72_slots[s_idx].slot_id);
                        let val_res = app.validation_results.get(&val_key).cloned();
                        let val_pending = app.validation_pending.contains(&val_key);
                        let slot = &mut app.cal72_slots[s_idx];
                        Self::show_compact_slot_card(
                            col_ui,
                            pal,
                            s_idx,
                            col_swatch,
                            can_remove,
                            cycle_active,
                            slot,
                            &discovered,
                            val_res.as_ref(),
                            val_pending,
                            &mut remove_idx,
                            &mut reset_idx,
                            &mut open_deep_idx,
                            &mut toggle_disp_idx,
                            &mut validate_slot_req,
                            &mut restore_disp_slot_idx,
                            &mut keep_name_changed,
                        );
                    }
                });
                if pair_r + 1 < row_pairs {
                    ui.add_space(6.0);
                }
            }

            if keep_name_changed {
                app.persist_local_state();
            }
            if let Some((vi, identify)) = validate_slot_req {
                if let Some(slot) = app.cal72_slots.get(vi) {
                    let key = format!("cal72_{}", slot.slot_id);
                    app.validation_pending.insert(key.clone());
                    let lbl = identify
                        .then(|| slot.label.clone())
                        .filter(|s| !s.trim().is_empty());
                    let _ = app.channels.cmd_tx.send(EngineCommand::ValidateInstrument {
                        target_key: key,
                        kind: pandora_instruments::InstrumentProbeKind::Hp3458A,
                        endpoint: slot.ep_form.to_endpoint(),
                        display_label: lbl,
                        timeout_secs: u64::from(app.cal72_io_timeout_secs.max(2)),
                    });
                }
            }
            if let Some(ri) = restore_disp_slot_idx {
                if let Some(slot) = app.cal72_slots.get(ri) {
                    let key = format!("cal72_{}", slot.slot_id);
                    app.validation_pending.insert(key.clone());
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::RestoreInstrumentDisplay {
                            target_key: key,
                            kind: pandora_instruments::InstrumentProbeKind::Hp3458A,
                            endpoint: slot.ep_form.to_endpoint(),
                            timeout_secs: u64::from(app.cal72_io_timeout_secs.max(2)),
                        });
                }
            }

            if let Some(ti) = toggle_disp_idx {
                if let Some(slot) = app.cal72_slots.get_mut(ti) {
                    slot.display_pending = true;
                    let _ = app
                        .channels
                        .cmd_tx
                        .send(EngineCommand::SetCal72SlotDisplayBlank {
                            slot_id: slot.slot_id.clone(),
                            endpoint: slot.ep_form.to_endpoint(),
                            label: slot.label.clone(),
                            blank_display: slot.blank_display,
                        });
                }
                app.persist_local_state();
            }

            if let Some(di) = open_deep_idx {
                app.open_deep_analyzer(di);
            }

            if let Some(ri) = reset_idx {
                let cfg = app.build_cal72_config();
                let _ = app
                    .channels
                    .cmd_tx
                    .send(EngineCommand::ArchiveAndResetCal72Slot {
                        config: cfg,
                        slot_index: ri,
                    });
            }
            if let Some(rem) = remove_idx {
                app.remove_cal72_slot(rem);
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);

            // 3. Clean Single-Action External Log Import + Saveable Format Templates
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("External Historical Logs & Templates:").strong());
                if ui
                    .button(RichText::new("Open Log Importer (CSV / DSV / WinGPIB / xDevs)...").strong())
                    .on_hover_text(
                        "Import Ian Johnston WinGPIB, tin-/3458a_diag, xDevs X18, xDevs legacy (do not use), or TestController logs",
                    )
                    .clicked()
                {
                    app.cal72_file_browser_open = true;
                }

                ui.menu_button("Save Format Template v", |ui| {
                    ui.set_min_width(275.0);
                    for fmt in [
                        ExternalLogFormat::GenericDelimited,
                        ExternalLogFormat::IanJohnstonWinGpib,
                        ExternalLogFormat::Tin3458aDiag,
                        ExternalLogFormat::XdevsX18Dsv,
                        ExternalLogFormat::XdevsLegacyKeyValDsv,
                        ExternalLogFormat::TestController,
                    ] {
                        if ui.button(fmt.menu_label()).clicked() {
                            app.save_import_format_template(fmt);
                            ui.close_menu();
                        }
                    }
                });
                ui.label(
                    RichText::new(
                        "Writes an annotated example file to the CSV folder so custom scripts can match column names cleanly.",
                    )
                    .size(12.0)
                    .color(pal.text_muted),
                );
            });
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn show_compact_slot_card(
        ui: &mut egui::Ui,
        pal: &Palette,
        idx: usize,
        swatch: Color32,
        can_remove: bool,
        cycle_active: bool,
        slot: &mut Cal72SlotUiState,
        discovered: &[DiscoveredResource],
        validation_result: Option<&pandora_instruments::InstrumentValidationResult>,
        validation_pending: bool,
        remove_idx: &mut Option<usize>,
        reset_idx: &mut Option<usize>,
        open_deep_idx: &mut Option<usize>,
        toggle_disp_idx: &mut Option<usize>,
        validate_slot_req: &mut Option<(usize, bool)>,
        restore_disp_slot_idx: &mut Option<usize>,
        keep_name_changed: &mut bool,
    ) {
        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(
                if slot.enabled { 1.3_f32 } else { 1.0_f32 },
                if slot.enabled { swatch } else { pal.border },
            ))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(&mut slot.enabled, "");
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 5.0, swatch);
                    ui.add(egui::TextEdit::singleline(&mut slot.label).desired_width(145.0));

                    let (v_fg, v_bg) = Self::verdict_colors(slot.analysis.verdict, pal);
                    draw_pill(ui, slot.analysis.verdict.badge_text(), v_fg, v_bg);

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button(RichText::new("Analyze ->").strong())
                            .on_hover_text("Open per-unit Deep Stability & U180 Analyzer (windowing, same-TEMP? matching, projections, Allan dev)")
                            .clicked()
                        {
                            *open_deep_idx = Some(idx);
                        }
                        if can_remove && ui.small_button("Remove").clicked() {
                            *remove_idx = Some(idx);
                        }
                        if !slot.samples.is_empty() {
                            if slot.confirm_reset_armed {
                                if ui
                                    .small_button(RichText::new("Confirm Archive").color(pal.bad))
                                    .clicked()
                                {
                                    slot.confirm_reset_armed = false;
                                    *reset_idx = Some(idx);
                                }
                                if ui.small_button("Cancel").clicked() {
                                    slot.confirm_reset_armed = false;
                                }
                            } else if ui
                                .small_button("Archive & Reset")
                                .on_hover_text(
                                    "Renames current CSV to .bak.csv and starts a fresh baseline",
                                )
                                .clicked()
                            {
                                slot.confirm_reset_armed = true;
                            }
                        }
                    });
                });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    let b_names = [
                        "VISA",
                        "Prologix TCP",
                        "Prologix USB",
                        "VXI-11",
                        "Simulated",
                        "LXI Raw",
                        "LXI VXI-11",
                    ];
                    let cur_b = slot.ep_form.backend_idx.min(6);
                    egui::ComboBox::from_id_salt(format!("c72_bk_{idx}"))
                        .selected_text(b_names[cur_b])
                        .width(108.0)
                        .show_ui(ui, |ui| {
                            for (bi, b_lbl) in b_names.iter().enumerate() {
                                ui.selectable_value(&mut slot.ep_form.backend_idx, bi, *b_lbl);
                            }
                        });

                    match slot.ep_form.backend_idx {
                        0 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.visa_resource)
                                    .hint_text("GPIB0::22::INSTR")
                                    .desired_width(155.0),
                            );
                            if !discovered.is_empty() {
                                egui::ComboBox::from_id_salt(format!("c72_vp_{idx}"))
                                    .selected_text("Pick...")
                                    .width(70.0)
                                    .show_ui(ui, |ui| {
                                        for d in discovered {
                                            if let EndpointConfig::Visa { ref resource } =
                                                d.endpoint
                                            {
                                                if ui.selectable_label(false, &d.label).clicked() {
                                                    slot.ep_form.visa_resource = resource.clone();
                                                }
                                            }
                                        }
                                    });
                            }
                        }
                        1 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.prologix_host)
                                    .desired_width(105.0),
                            );
                            ui.label(":");
                            ui.add(
                                egui::DragValue::new(&mut slot.ep_form.prologix_port)
                                    .range(1..=65535),
                            );
                            ui.label("PAD");
                            ui.add(
                                egui::DragValue::new(&mut slot.ep_form.prologix_pad).range(0..=30),
                            );
                        }
                        2 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.usb_port_name)
                                    .desired_width(72.0),
                            );
                            ui.label("PAD");
                            ui.add(egui::DragValue::new(&mut slot.ep_form.usb_pad).range(0..=30));
                        }
                        3 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.vxi11_host)
                                    .hint_text("host")
                                    .desired_width(105.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.vxi11_interface)
                                    .desired_width(52.0),
                            );
                            ui.label("PAD");
                            ui.add(egui::DragValue::new(&mut slot.ep_form.vxi11_pad).range(0..=30));
                        }
                        5 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.lxi_host)
                                    .hint_text("192.0.2.10")
                                    .desired_width(105.0),
                            );
                            ui.label(":");
                            ui.add(
                                egui::DragValue::new(&mut slot.ep_form.lxi_port).range(1..=65535),
                            );
                            egui::ComboBox::from_id_salt(format!("c72_lxi_t_{idx}"))
                                .selected_text(slot.ep_form.lxi_terminator.short_label())
                                .width(68.0)
                                .show_ui(ui, |ui| {
                                    for term in pandora_transport::LxiTerminator::ALL {
                                        ui.selectable_value(
                                            &mut slot.ep_form.lxi_terminator,
                                            term,
                                            term.short_label(),
                                        );
                                    }
                                });
                        }
                        6 => {
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.lxi_host)
                                    .hint_text("192.0.2.10")
                                    .desired_width(105.0),
                            );
                            ui.add(
                                egui::TextEdit::singleline(&mut slot.ep_form.lxi_vxi11_device)
                                    .hint_text("inst0")
                                    .desired_width(68.0),
                            );
                        }
                        _ => {
                            let cur_prof = SIM_PROFILES
                                .iter()
                                .find(|(k, _)| slot.ep_form.sim_profile.eq_ignore_ascii_case(k))
                                .map(|(_, desc)| *desc)
                                .unwrap_or(slot.ep_form.sim_profile.as_str());
                            egui::ComboBox::from_id_salt(format!("c72_sp_{idx}"))
                                .selected_text(cur_prof)
                                .width(205.0)
                                .show_ui(ui, |ui| {
                                    for (prof_k, prof_desc) in SIM_PROFILES {
                                        if ui
                                            .selectable_label(
                                                slot.ep_form
                                                    .sim_profile
                                                    .eq_ignore_ascii_case(prof_k),
                                                prof_desc,
                                            )
                                            .clicked()
                                        {
                                            slot.ep_form.sim_profile = prof_k.to_string();
                                        }
                                    }
                                });
                            ui.label("PAD");
                            ui.add(egui::DragValue::new(&mut slot.ep_form.sim_pad).range(0..=30));
                        }
                    }

                    ui.menu_button(
                        RichText::new("Display options").size(11.5),
                        |ui| {
                            ui.set_min_width(210.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Front Panel VFD:")
                                        .size(11.5)
                                        .color(pal.text_secondary),
                                );
                                if crate::theme::draw_vfd_toggle(
                                    ui,
                                    pal,
                                    &mut slot.blank_display,
                                    slot.display_state,
                                    slot.display_pending,
                                    cycle_active,
                                    "Toggle this 3458A's front-panel VFD between ON (`DISP ON`) and OFF (`DISP OFF,' '`). Verified live via `DISP?`; restores `DISP ON` on Stop, Abort, Disconnect, or Release to Local.",
                                )
                                .is_some()
                                {
                                    *toggle_disp_idx = Some(idx);
                                }
                            });
                            if ui
                                .checkbox(
                                    &mut slot.keep_display_name,
                                    RichText::new("Keep display name").size(11.5),
                                )
                                .on_hover_text(
                                    "Keep this slot's label shown on the 3458A VFD (DISP MSG) while active; restores DISP ON on Stop/Disconnect.",
                                )
                                .changed()
                            {
                                *keep_name_changed = true;
                            }
                            ui.separator();
                            if ui
                                .add_enabled(
                                    !validation_pending && !slot.label.trim().is_empty(),
                                    egui::Button::new(
                                        RichText::new("Identify (DISP MSG)").size(11.2),
                                    ),
                                )
                                .on_hover_text(
                                    "Validate and display this slot's label on the 3458A front panel (DISP MSG).",
                                )
                                .clicked()
                            {
                                *validate_slot_req = Some((idx, true));
                                ui.close_menu();
                            }
                            if ui
                                .add_enabled(
                                    !validation_pending,
                                    egui::Button::new(
                                        RichText::new("Restore VFD (DISP ON)").size(11.2),
                                    ),
                                )
                                .on_hover_text("Restore normal 3458A display (DISP ON).")
                                .clicked()
                            {
                                *restore_disp_slot_idx = Some(idx);
                                ui.close_menu();
                            }
                        },
                    );
                });
                ui.add_space(3.0);
                ui.horizontal_wrapped(|ui| {
                    let test_lbl = if validation_pending {
                        "Validating..."
                    } else {
                        "Test / Validate"
                    };
                    if ui
                        .add_enabled(!validation_pending, egui::Button::new(RichText::new(test_lbl).size(11.2)))
                        .on_hover_text("Non-disruptive ReadOnly probe: queries ID?, REV?, and CALSTR?.")
                        .clicked()
                    {
                        *validate_slot_req = Some((idx, false));
                    }
                });
                if let Some(res) = validation_result {
                    ui.label(
                        RichText::new(res.summary_line())
                            .size(11.0)
                            .color(if res.ok { pal.good } else { pal.bad }),
                    );
                }
            });
    }

    fn show_stacked_graphs_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let total_samples: usize = app.cal72_slots.iter().map(|s| s.samples.len()).sum();
            let max_span_d = app
                .cal72_slots
                .iter()
                .map(|s| s.analysis.elapsed_days)
                .fold(0.0_f64, f64::max);

            // Top Header (single-source-of-truth session actions live in the global top command bar)
            let active_const_title = constant_short_title(&app.cal72_monitor_constant_key);
            let visible_names: Vec<String> = app
                .cal72_slots
                .iter()
                .filter(|s| s.visible_on_plot && !s.samples.is_empty())
                .map(|s| s.label.clone())
                .collect();
            let meters_summary = if visible_names.is_empty() {
                "Multi-3458A Fleet".to_string()
            } else if visible_names.len() <= 3 {
                visible_names.join(", ")
            } else {
                format!("{} + {} more", visible_names[..2].join(", "), visible_names.len() - 2)
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("{meters_summary} — {active_const_title} Stability"))
                        .size(20.5)
                        .strong()
                        .color(pal.table_chart_title),
                );
                if app.cal72_active {
                    draw_pill(ui, "SESSION LIVE", Color32::WHITE, pal.good);
                } else if total_samples > 0 {
                    draw_pill(
                        ui,
                        &format!("PAUSED • {total_samples} SAMPLES ({max_span_d:.1}d)"),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
                    draw_pill(
                        ui,
                        "LIVE HARDWARE STATE UNKNOWN (UNPOLLED)",
                        Color32::from_rgb(20, 20, 20),
                        pal.weak,
                    );
                } else {
                    draw_pill(ui, "CLEAN DAY-0 SESSION", pal.accent_fg(), pal.accent_soft_bg);
                    draw_pill(
                        ui,
                        "LIVE HARDWARE STATE UNKNOWN (UNPOLLED)",
                        Color32::from_rgb(20, 20, 20),
                        pal.weak,
                    );
                }
                if total_samples > 0
                    && ui
                        .small_button("Tempco & Tables ->")
                        .on_hover_text("Open multi-unit Tempco regressions, projections, and constant tables")
                        .clicked()
                {
                    app.drift_subview = DriftLabSubView::TempcoAndTables;
                }
            });

            // Metrologically ranked Hero Triage Strip (uses temperature-decoupled U180 drift + verdict severity!)
            let attention = app
                .cal72_slots
                .iter()
                .enumerate()
                .filter(|(_, s)| !s.samples.is_empty())
                .max_by(|(_, a), (_, b)| {
                    let ra = Self::verdict_severity_rank(a.analysis.verdict);
                    let rb = Self::verdict_severity_rank(b.analysis.verdict);
                    let da = a
                        .analysis
                        .temp_decoupled_ppm_per_day
                        .or(a.analysis.sn18a_endpoint_ppm_per_day)
                        .unwrap_or(0.0)
                        .abs();
                    let db = b
                        .analysis
                        .temp_decoupled_ppm_per_day
                        .or(b.analysis.sn18a_endpoint_ppm_per_day)
                        .unwrap_or(0.0)
                        .abs();
                    ra.cmp(&rb).then_with(|| da.total_cmp(&db))
                });

            if let Some((idx, slot)) = attention {
                let a = &slot.analysis;
                let rate_opt = a
                    .temp_decoupled_ppm_per_day
                    .or(a.sn18a_endpoint_ppm_per_day);
                let rate_txt = match (rate_opt, a.alpha_ci95_ppm_per_day) {
                    (Some(r), Some(ci)) => format!("{r:+.3} ± {ci:.3} ppm/day"),
                    (Some(r), None) => format!("{r:+.3} ppm/day"),
                    _ => "Collecting baseline".to_string(),
                };
                let rate_col = match rate_opt {
                    Some(r) if r.abs() > app.cal72_drift_limit_ppm_day => pal.bad,
                    Some(r) if r.abs() > app.cal72_drift_limit_ppm_day * 0.60 => pal.weak,
                    Some(_) => pal.good,
                    None => pal.text_secondary,
                };
                let (v_fg, v_bg) = Self::verdict_colors(a.verdict, pal);
                ui.add_space(4.0);
                let mut open_attn = false;
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.weak("Priority Watch (Temp-Normalized U180):");
                            ui.label(
                                RichText::new(&slot.label)
                                    .strong()
                                    .color(Self::slot_color(idx, pal.is_dark)),
                            );
                            draw_pill(ui, a.verdict.badge_text(), v_fg, v_bg);
                            ui.label(
                                RichText::new(rate_txt)
                                    .monospace()
                                    .size(16.5)
                                    .strong()
                                    .color(rate_col),
                            );
                            if let (Some(tc), Some(r2)) = (a.tempco_ppm_per_c, a.bivariate_r2) {
                                ui.weak(format!("• β = {tc:+.2} ppm/°C (R² = {r2:.2})"));
                            }
                            if ui.small_button(RichText::new("Deep Analyze ->").strong()).clicked() {
                                open_attn = true;
                            }
                        });
                    });
                if open_attn {
                    app.open_deep_analyzer(idx);
                    return;
                }
            } else {
                ui.add_space(4.0);
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            if app.cal72_polling_now {
                                draw_pill(
                                    ui,
                                    "POLLING FIRST SAMPLE",
                                    Color32::from_rgb(20, 20, 20),
                                    Color32::from_rgb(251, 191, 36),
                                );
                                ui.label(
                                    RichText::new(&app.cal72_status_text)
                                        .strong()
                                        .color(pal.text_primary),
                                );
                            } else if app.cal72_active {
                                draw_pill(ui, "SESSION ARMED", Color32::WHITE, pal.good);
                                ui.label(
                                    RichText::new(&app.cal72_status_text)
                                        .color(pal.text_secondary),
                                );
                            } else {
                                ui.label(
                                    RichText::new(
                                        "No samples recorded in this session yet — start scheduled ACAL polling, poll once now, or import an existing 3458A log:",
                                    )
                                    .color(pal.text_secondary),
                                );
                                let cal72_conflicts =
                                    app.build_cal72_config().duplicate_endpoint_conflicts();
                                let has_cal72_conflict = !cal72_conflicts.is_empty();
                                let start_btn = egui::Button::new(
                                    RichText::new("Start Session")
                                        .strong()
                                        .color(Color32::WHITE),
                                )
                                .fill(if has_cal72_conflict {
                                    pal.border
                                } else {
                                    Color32::from_rgb(16, 163, 104)
                                });
                                if ui
                                    .add_enabled(!has_cal72_conflict, start_btn)
                                    .on_disabled_hover_text(
                                        "Resolve duplicate 3458A slot endpoints in Configure Meters & Schedule first",
                                    )
                                    .clicked()
                                {
                                    let cfg = app.build_cal72_config();
                                    app.persist_local_state();
                                    let _ = app
                                        .channels
                                        .cmd_tx
                                        .send(EngineCommand::StartCal72Monitor {
                                            config: cfg,
                                            capture_immediately: true,
                                        });
                                }
                            }
                            let has_cal72_conflict = !app
                                .build_cal72_config()
                                .duplicate_endpoint_conflicts()
                                .is_empty();
                            if ui
                                .add_enabled(
                                    !app.cal72_polling_now && !has_cal72_conflict,
                                    egui::Button::new("Poll Once Now"),
                                )
                                .on_disabled_hover_text(
                                    "Resolve duplicate 3458A slot endpoints before polling",
                                )
                                .clicked()
                            {
                                let cfg = app.build_cal72_config();
                                app.persist_local_state();
                                let _ = app.channels.cmd_tx.send(
                                    EngineCommand::TriggerCal72PollNow { config: cfg },
                                );
                            }
                            if ui.button("Configure Meters & Schedule").clicked() {
                                app.drift_subview = DriftLabSubView::SetupAndSchedule;
                            }
                            if ui.button("Import External 3458A Log...").clicked() {
                                app.open_import_modal_for_format(ExternalLogFormat::AutoDetect);
                            }
                            if ui
                                .button("Export RAW data")
                                .on_hover_text(
                                    "Export all captured raw CAL? 72 / stability samples from the active slot to a portable .raw.json file",
                                )
                                .clicked()
                            {
                                if let Some(slot) = app.cal72_slots.first() {
                                    let out_dir = pandora_transport::resolve_app_path(
                                        &app.config.output_dir,
                                    );
                                    let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                                    let def_name = format!("3458a_cal72_raw_{ts}.raw.json");
                                    let chosen = match crate::file_dialog::pick_save_dataset_json(
                                        Some(&out_dir),
                                        &def_name,
                                    ) {
                                        crate::file_dialog::DialogOutcome::Selected(p) => Some(p),
                                        crate::file_dialog::DialogOutcome::FallbackModalNeeded => {
                                            Some(out_dir.join(&def_name))
                                        }
                                        crate::file_dialog::DialogOutcome::Cancelled => None,
                                    };
                                    if let Some(path) = chosen {
                                        let raw_file = pandora_core::PandoraRawDataFile::new(
                                            "Pandora-3458A",
                                            pandora_core::PandoraRawDataPayload::Cal72Monitor {
                                                slot_label: slot.label.clone(),
                                                samples: slot.samples.clone(),
                                            },
                                        );
                                        let n_raw = raw_file.total_raw_samples;
                                        match pandora_core::save_raw_data_file(&path, &raw_file) {
                                            Ok(written) => app.push_log(
                                                pandora_core::LogLevel::Success,
                                                format!(
                                                    "Exported RAW CAL? 72 data ({n_raw} samples) -> {}",
                                                    written.display()
                                                ),
                                            ),
                                            Err(e) => app.push_log(
                                                pandora_core::LogLevel::Error,
                                                format!("RAW CAL? 72 export failed: {e}"),
                                            ),
                                        }
                                    }
                                }
                            }
                            if ui
                                .button("Import RAW data")
                                .on_hover_text(
                                    "Import a Pandora-3458A Stability Monitor .raw.json file into slot 1",
                                )
                                .clicked()
                            {
                                let out_dir = pandora_transport::resolve_app_path(
                                    &app.config.output_dir,
                                );
                                if let crate::file_dialog::DialogOutcome::Selected(path) =
                                    crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                                {
                                    match pandora_core::load_raw_data_file(&path) {
                                        Ok(raw_file) => match raw_file.payload {
                                            pandora_core::PandoraRawDataPayload::Cal72Monitor {
                                                samples,
                                                ..
                                            } => {
                                                let n_raw = samples.len();
                                                if let Some(slot) = app.cal72_slots.first_mut() {
                                                    slot.samples = samples;
                                                    slot.analysis = pandora_core::analyze_slot(
                                                        &slot.slot_id,
                                                        &slot.samples,
                                                    );
                                                    app.push_log(
                                                        pandora_core::LogLevel::Success,
                                                        format!(
                                                            "Imported RAW CAL? 72 data ({n_raw} samples) <- {}",
                                                            path.display()
                                                        ),
                                                    );
                                                }
                                            }
                                            _ => app.push_log(
                                                pandora_core::LogLevel::Warn,
                                                "Selected RAW file is not a 3458A CAL? 72 dataset."
                                                    .to_string(),
                                            ),
                                        },
                                        Err(e) => app.push_log(
                                            pandora_core::LogLevel::Error,
                                            format!("RAW CAL? 72 import failed: {e}"),
                                        ),
                                    }
                                }
                            }
                        });
                    });
            }

            ui.add_space(7.0);
            let mut open_unit_btn: Option<usize> = None;
            let mut available_consts: Vec<(String, String, usize)> = Vec::new();
            for s in &app.cal72_slots {
                for (k, lbl, cnt) in s.available_constants() {
                    if let Some(existing) = available_consts.iter_mut().find(|(ek, _, _)| ek == k) {
                        existing.2 = existing.2.max(*cnt);
                    } else {
                        available_consts.push((k.clone(), lbl.clone(), *cnt));
                    }
                }
            }
            if available_consts.is_empty() {
                available_consts = available_constants_in_samples(&[]);
            }

            ui.horizontal_wrapped(|ui| {
                for (i, slot) in app.cal72_slots.iter_mut().enumerate() {
                    if slot.enabled || !slot.samples.is_empty() {
                        let sc = Self::slot_color(i, pal.is_dark);
                        ui.checkbox(
                            &mut slot.visible_on_plot,
                            RichText::new(&slot.label).strong().color(sc),
                        );
                        if ui
                            .small_button("Performance Metrics ->")
                            .on_hover_text("Open per-unit Performance Metrics & Tempco Analyzer")
                            .clicked()
                        {
                            open_unit_btn = Some(i);
                        }
                    }
                }
            });
            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Constant:").size(12.0).strong().color(pal.text_secondary));
                let cur_c_lbl = available_consts
                    .iter()
                    .find(|(k, _, _)| k == &app.cal72_monitor_constant_key)
                    .map(|(_, l, _)| l.clone())
                    .unwrap_or_else(|| constant_display_label(&app.cal72_monitor_constant_key));
                let stack_wheel_keys: Vec<String> = available_consts
                    .iter()
                    .filter(|(_, _, cnt)| !app.cal72_const_populated_only || *cnt > 0)
                    .map(|(k, _, _)| k.clone())
                    .collect();
                let stack_cb = egui::ComboBox::from_id_salt("stack_const_sel")
                    .selected_text(&cur_c_lbl)
                    .width(245.0)
                    .height(420.0)
                    .show_ui(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut app.cal72_const_search_filter)
                                    .hint_text("Filter 1..253 or name...")
                                    .desired_width(155.0),
                            );
                            if !app.cal72_const_search_filter.is_empty()
                                && ui.small_button("x").clicked()
                            {
                                app.cal72_const_search_filter.clear();
                            }
                            ui.checkbox(&mut app.cal72_const_populated_only, "Has data");
                        });
                        ui.separator();
                        let q = app.cal72_const_search_filter.trim().to_ascii_lowercase();
                        egui::ScrollArea::vertical()
                            .id_salt("stack_const_scroll_253")
                            .max_height(330.0)
                            .show(ui, |ui| {
                                for (k, l, cnt) in &available_consts {
                                    if app.cal72_const_populated_only && *cnt == 0 {
                                        continue;
                                    }
                                    if !q.is_empty()
                                        && !l.to_ascii_lowercase().contains(&q)
                                        && !k.to_ascii_lowercase().contains(&q)
                                    {
                                        continue;
                                    }
                                    let item_txt = if *cnt > 0 {
                                        RichText::new(format!("{l}  (n={cnt})"))
                                    } else {
                                        RichText::new(format!("{l}  (0)")).color(pal.text_muted)
                                    };
                                    if ui
                                        .selectable_value(
                                            &mut app.cal72_monitor_constant_key,
                                            k.clone(),
                                            item_txt,
                                        )
                                        .changed()
                                    {
                                        app.reset_plot_zoom();
                                    }
                                }
                            });
                    });
                if !stack_wheel_keys.is_empty() {
                    let cur_idx = stack_wheel_keys
                        .iter()
                        .position(|k| k == &app.cal72_monitor_constant_key)
                        .unwrap_or(0);
                    if let Some(next_idx) = crate::panels::wheel_step_index(
                        ui,
                        stack_cb.response.rect,
                        cur_idx,
                        stack_wheel_keys.len(),
                    ) {
                        app.cal72_monitor_constant_key = stack_wheel_keys[next_idx].clone();
                        app.reset_plot_zoom();
                    }
                }

                ui.separator();
                ui.selectable_value(
                    &mut app.cal72_stack_per_unit_cards,
                    false,
                    "Shared Overlay",
                );
                ui.selectable_value(
                    &mut app.cal72_stack_per_unit_cards,
                    true,
                    "Small Multiples",
                );
                ui.separator();
                ui.checkbox(&mut app.cal72_show_temp_decoupled, "Temp-Normalized");
                ui.checkbox(
                    &mut app.cal72_show_sn18a_cone,
                    format!("±{:.3} Limit Cone", app.cal72_drift_limit_ppm_day),
                );
                ui.menu_button("More v", |ui| {
                    ui.checkbox(&mut app.cal72_plot_x_days, "X-Axis in Days");
                    ui.checkbox(
                        &mut app.cal72_show_tempco_scatter,
                        "Show Detrended Tempco Scatter",
                    );
                });
            });

            // Independent X & Y Scale Bar + Y Mode (Δ ppm vs Absolute Value) + Fixed Y Span
            let mut y_mode = load_y_mode_state(ui.ctx());
            let unit_suffix = constant_unit_suffix(&app.cal72_monitor_constant_key);
            let ref_c0 = app
                .cal72_slots
                .iter()
                .filter(|s| s.visible_on_plot && !s.samples.is_empty())
                .find_map(|s| {
                    s.samples
                        .iter()
                        .find_map(|p| p.constant_value(&app.cal72_monitor_constant_key))
                        .filter(|v| v.abs() > 1e-15)
                })
                .unwrap_or(1.0);
            if y_mode.last_abs_key != app.cal72_monitor_constant_key {
                y_mode.last_abs_key = app.cal72_monitor_constant_key.clone();
                y_mode.fixed_span_abs = (ref_c0.abs() * 2e-6).max(1e-9);
            }

            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Y Mode:").size(12.0).strong().color(pal.text_secondary));
                if ui
                    .selectable_value(&mut y_mode.absolute_mode, false, "Δ ppm")
                    .changed()
                {
                    app.cal72_custom_y_enabled = false;
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }
                if ui
                    .selectable_value(&mut y_mode.absolute_mode, true, "Absolute Value")
                    .changed()
                {
                    app.cal72_custom_y_enabled = false;
                    app.cal72_y_scale_preset = None;
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }

                ui.separator();
                ui.label(RichText::new("Plot Scale:").size(12.0).strong().color(pal.text_secondary));
                let is_auto = app.cal72_y_scale_preset.is_none()
                    && !app.cal72_custom_y_enabled
                    && !app.cal72_custom_x_enabled
                    && !y_mode.fixed_span_enabled;
                if ui.selectable_label(is_auto, "Auto-Fit").clicked() {
                    y_mode.fixed_span_enabled = false;
                    app.reset_plot_zoom();
                }
                if !y_mode.absolute_mode {
                    for &span_ppm in &[0.2_f64, 0.5, 1.0, 2.0, 5.0, 10.0] {
                        let active = app
                            .cal72_y_scale_preset
                            .is_some_and(|v| (v - span_ppm).abs() < 1e-4)
                            && !app.cal72_custom_y_enabled
                            && !y_mode.fixed_span_enabled;
                        if ui
                            .selectable_label(active, format!("±{span_ppm} ppm"))
                            .clicked()
                        {
                            y_mode.fixed_span_enabled = false;
                            app.cal72_custom_y_enabled = false;
                            app.cal72_y_scale_preset = Some(span_ppm);
                            app.cal72_plot_bounds_nonce =
                                app.cal72_plot_bounds_nonce.wrapping_add(1);
                        }
                    }
                }
                if ui
                    .checkbox(&mut y_mode.fixed_span_enabled, "Fixed Y Span:")
                    .changed()
                {
                    if y_mode.fixed_span_enabled {
                        app.cal72_custom_y_enabled = false;
                        app.cal72_y_scale_preset = None;
                    }
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }
                if y_mode.absolute_mode {
                    let abs_suffix = if unit_suffix.is_empty() {
                        " ±abs".to_string()
                    } else {
                        format!(" ±{}", unit_suffix.trim())
                    };
                    let abs_speed = (ref_c0.abs() * 1e-7).max(1e-9);
                    if ui
                        .add(
                            egui::DragValue::new(&mut y_mode.fixed_span_abs)
                                .speed(abs_speed)
                                .range(1e-12..=1e12)
                                .max_decimals(9)
                                .prefix("±")
                                .suffix(abs_suffix),
                        )
                        .changed()
                    {
                        y_mode.fixed_span_enabled = true;
                        app.cal72_custom_y_enabled = false;
                        app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                    }
                } else if ui
                    .add(
                        egui::DragValue::new(&mut y_mode.fixed_span_ppm)
                            .speed(0.05)
                            .range(0.001..=10000.0)
                            .fixed_decimals(3)
                            .prefix("±")
                            .suffix(" ppm"),
                    )
                    .changed()
                {
                    y_mode.fixed_span_enabled = true;
                    app.cal72_custom_y_enabled = false;
                    app.cal72_y_scale_preset = None;
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }

                if ui
                    .small_button("Reset Zoom")
                    .on_hover_text(
                        "Wheel: Y-Axis Zoom • Shift+Wheel: X-Axis Zoom • Drag: Pan • Right-Drag: Box Zoom",
                    )
                    .clicked()
                {
                    y_mode.fixed_span_enabled = false;
                    app.reset_plot_zoom();
                }

                ui.separator();
                crate::panels::options_drawer::OptionsDrawerPanel::show_time_axis_segmented(
                    app, ui, pal,
                );

                ui.separator();
                ui.label(
                    RichText::new("Global Epoch (UTC):")
                        .size(11.5)
                        .color(pal.text_muted),
                );
                let ep_resp = ui.add(
                    egui::TextEdit::singleline(&mut app.cal72_epoch_input_text)
                        .desired_width(162.0)
                        .hint_text("YYYY-MM-DD HH:MM:SS UTC"),
                );
                let enter_apply =
                    ep_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if ui
                    .small_button("Set Epoch")
                    .on_hover_text(
                        "Apply a shared UTC Epoch / Origin across all graphed meters and series (YYYY-MM-DD HH:MM:SS UTC or YYYY-MM-DD)",
                    )
                    .clicked()
                    || enter_apply
                {
                    if let Some(parsed_utc) =
                        pandora_core::parse_epoch_utc_input(&app.cal72_epoch_input_text)
                    {
                        app.set_cal72_epoch_origin_utc(parsed_utc, None);
                    } else if !app.cal72_epoch_input_text.trim().is_empty() {
                        app.push_log(
                            pandora_core::LogLevel::Warn,
                            format!(
                                "Invalid UTC Epoch timestamp '{}'. Expected YYYY-MM-DD HH:MM:SS UTC (or YYYY-MM-DD).",
                                app.cal72_epoch_input_text.trim()
                            ),
                        );
                    }
                }
                if let Some(global_utc) = app.cal72_epoch_origin_utc {
                    draw_pill(
                        ui,
                        &format!(
                            "Global Epoch: {}",
                            global_utc.format("%Y-%m-%d %H:%M:%S UTC")
                        ),
                        pal.weak,
                        pal.card_alt_bg,
                    );
                    if ui
                        .button(
                            RichText::new("Reset Epoch / Origin to Start")
                                .size(11.8)
                                .strong()
                                .color(pal.weak),
                        )
                        .on_hover_text(
                            "Restore elapsed time (Day 0.000) and baseline (Δ = 0.000 ppm) to the first recorded sample across all meters (raw CSV untouched)",
                        )
                        .clicked()
                    {
                        app.reset_cal72_epoch_origin(None);
                    }
                } else {
                    let active_epochs: Vec<String> = app
                        .cal72_slots
                        .iter()
                        .filter_map(|s| {
                            s.epoch_indicator_label()
                                .map(|lbl| format!("{}: {lbl}", s.label))
                        })
                        .collect();
                    if !active_epochs.is_empty() {
                        draw_pill(
                            ui,
                            &format!("Custom Epoch / Origin — {}", active_epochs.join(" | ")),
                            pal.weak,
                            pal.card_alt_bg,
                        );
                        if ui
                            .button(
                                RichText::new("Reset Epoch / Origin to Start")
                                    .size(11.8)
                                    .strong()
                                    .color(pal.weak),
                            )
                            .on_hover_text(
                                "Restore elapsed time (Day 0.000) and baseline (Δ = 0.000 ppm) to the first recorded sample for all units (raw CSV untouched)",
                            )
                            .clicked()
                        {
                            app.reset_cal72_epoch_origin(None);
                        }
                    }
                }

                ui.label(
                    RichText::new(
                        "Wheel: Y Zoom • Shift+Wheel: X Zoom • Drag: Pan (t >= 0) • Right-Drag: Box",
                    )
                    .size(12.0)
                    .color(pal.text_muted),
                );
            });
            save_y_mode_state(ui.ctx(), y_mode.clone());

            if let Some(u_idx) = open_unit_btn {
                app.open_deep_analyzer(u_idx);
                return;
            }
            if app.cal72_stack_per_unit_cards {
                ui.add_space(6.0);
                Self::show_per_unit_stacked_cards(app, ui, pal);
                ui.add_space(6.0);
                Self::show_recent_readings_chevron(app, ui, pal);
                return;
            }

            ui.add_space(5.0);
            let time_mode = app.graph_time_axis_mode;
            let nonce = app.cal72_plot_bounds_nonce ^ ((time_mode.is_elapsed() as u64) << 40);
            let time_link = egui::Id::new(("cal72_linked_time_x", nonce));
            let global_origin_unix = app
                .cal72_slots
                .iter()
                .filter(|s| s.visible_on_plot)
                .filter_map(|s| slot_origin_unix_for(s.epoch_samples()))
                .fold(f64::INFINITY, f64::min);
            let global_origin_unix = if global_origin_unix.is_finite() {
                global_origin_unix
            } else {
                ui.ctx().data_mut(|d| {
                    *d.get_temp_mut_or_insert_with(
                        egui::Id::new(("cal72_overlay_empty_ts_anchor", nonce)),
                        || pandora_core::datetime_to_unix_secs(chrono::Utc::now()),
                    )
                })
            };

            let mut x_min = f64::INFINITY;
            let mut x_max = f64::NEG_INFINITY;
            for s in app.cal72_slots.iter().filter(|s| s.visible_on_plot) {
                for p in s.epoch_samples() {
                    if p.is_fault() || (!p.has_valid_cal72() && !p.temp_c.is_finite()) {
                        continue;
                    }
                    let x = if time_mode.is_timestamp() {
                        pandora_core::datetime_to_unix_secs(p.timestamp_utc)
                    } else {
                        (p.elapsed_hours * 3_600.0).max(0.0)
                    };
                    if x.is_finite() {
                        x_min = x_min.min(x);
                        x_max = x_max.max(x);
                    }
                }
            }
            if !x_min.is_finite() || !x_max.is_finite() {
                if time_mode.is_timestamp() {
                    x_min = global_origin_unix;
                    x_max = global_origin_unix + 3_600.0;
                } else {
                    x_min = 0.0;
                    x_max = 3_600.0;
                }
            }
            let x_span_secs = (x_max - x_min).max(60.0);
            let x_pad = (x_span_secs * 0.02).max(1.0);
            let fallback_x = if time_mode.is_elapsed() {
                (0.0, (x_max + x_pad).max(60.0))
            } else {
                (x_min - x_pad * 0.5, x_max + x_pad)
            };

            let is_cal72_key = app
                .cal72_monitor_constant_key
                .eq_ignore_ascii_case("CAL72");

            // Build external legend entries outside the plot canvas!
            let mut ext_legend_owned: Vec<(LegendGlyph, String)> = Vec::new();
            let mut min_y_obs = if y_mode.absolute_mode {
                f64::INFINITY
            } else {
                -0.15_f64
            };
            let mut max_y_obs = if y_mode.absolute_mode {
                f64::NEG_INFINITY
            } else {
                0.15_f64
            };
            let mut min_temp_obs = f64::INFINITY;
            let mut max_temp_obs = f64::NEG_INFINITY;
            for (i, slot) in app.cal72_slots.iter().enumerate() {
                if !slot.visible_on_plot || slot.samples.is_empty() {
                    continue;
                }
                let eff_samples = slot.epoch_samples();
                let col = Self::slot_color(i, pal.is_dark);
                let rate_s = if let Some(r) = slot.analysis.temp_decoupled_ppm_per_day {
                    format!(" ({r:+.3} ppm/d)")
                } else if eff_samples.len() == 1 {
                    let s0 = &eff_samples[0];
                    if let Some(cv) = s0.constant_value(&app.cal72_monitor_constant_key) {
                        format!(
                            " (Day-0 baseline: {}, {:.1} °C, n=1)",
                            format_abs_value_with_unit(cv, unit_suffix),
                            s0.temp_c
                        )
                    } else {
                        format!(" (Day-0 baseline: {:.1} °C, n=1)", s0.temp_c)
                    }
                } else {
                    format!(" (n={})", eff_samples.len())
                };
                ext_legend_owned.push((
                    LegendGlyph::SolidLine(col),
                    format!("{}{}", slot.label, rate_s),
                ));
                if let Some(c0) = eff_samples
                    .iter()
                    .find_map(|s| s.constant_value(&app.cal72_monitor_constant_key))
                    .filter(|v| v.abs() > 1e-15)
                {
                    for s in eff_samples {
                        if s.temp_c.is_finite() {
                            min_temp_obs = min_temp_obs.min(s.temp_c);
                            max_temp_obs = max_temp_obs.max(s.temp_c);
                        }
                        if let Some(cv) = s.constant_value(&app.cal72_monitor_constant_key) {
                            let y = if y_mode.absolute_mode {
                                cv
                            } else {
                                ((cv - c0) / c0) * 1e6
                            };
                            min_y_obs = min_y_obs.min(y);
                            max_y_obs = max_y_obs.max(y);
                        }
                    }
                    if is_cal72_key && app.cal72_show_temp_decoupled {
                        for &(_, cp) in &slot.analysis.temp_compensated_trace {
                            let y = if y_mode.absolute_mode {
                                c0 * (1.0 + cp * 1e-6)
                            } else {
                                cp
                            };
                            min_y_obs = min_y_obs.min(y);
                            max_y_obs = max_y_obs.max(y);
                        }
                    }
                }
            }
            if !min_y_obs.is_finite() || !max_y_obs.is_finite() {
                min_y_obs = ref_c0 * (1.0 - 0.15e-6);
                max_y_obs = ref_c0 * (1.0 + 0.15e-6);
            }
            let y_pad_obs = if y_mode.absolute_mode {
                ((max_y_obs - min_y_obs) * 0.14).max(ref_c0.abs() * 0.06e-6)
            } else {
                ((max_y_obs - min_y_obs) * 0.14).max(0.06)
            };
            if !min_temp_obs.is_finite() || !max_temp_obs.is_finite() {
                min_temp_obs = 34.0;
                max_temp_obs = 36.0;
            }
            let temp_pad_obs = ((max_temp_obs - min_temp_obs) * 0.18).max(0.5);

            if is_cal72_key && app.cal72_show_temp_decoupled {
                ext_legend_owned.push((
                    LegendGlyph::DashedLine(pal.text_secondary),
                    "Dashed = Temp-Normalized".into(),
                ));
            }
            if app.cal72_show_sn18a_cone {
                ext_legend_owned.push((
                    LegendGlyph::DottedLine(pal.bad),
                    format!("±{:.3} ppm/d Limit Cone", app.cal72_drift_limit_ppm_day),
                ));
            }

            let any_noise_data = app.cal72_slots.iter().any(|s| {
                s.visible_on_plot
                    && s.samples.iter().any(|p| {
                        p.rms_noise_ppm.is_some()
                            || p.nplc1_vs_100_ppm.is_some()
                            || p.allan_dev_ppm.is_some()
                    })
            });
            let any_thp_data = app.cal72_slots.iter().any(|s| {
                s.visible_on_plot
                    && s.samples.iter().any(|p| {
                        p.env_temp_c.is_some()
                            || p.env_rh_pct.is_some()
                            || p.env_pressure_hpa.is_some()
                    })
            });

            // --- STACK 1: Selected Constant Relative Change (ppm) or Absolute Value ---
            let stack1_title = if y_mode.absolute_mode {
                let u = if unit_suffix.is_empty() {
                    ""
                } else {
                    unit_suffix.trim()
                };
                if u.is_empty() {
                    format!("1. {meters_summary} — {active_const_title} Absolute Value")
                } else {
                    format!("1. {meters_summary} — {active_const_title} Absolute Value ({u})")
                }
            } else {
                format!(
                    "1. {meters_summary} — {active_const_title} Relative Change from Day-0 Baseline (ppm)"
                )
            };
            ui.label(
                RichText::new(stack1_title)
                    .size(12.6)
                    .strong()
                    .color(pal.text_primary),
            );
            let ext_refs: Vec<(LegendGlyph, &str)> = ext_legend_owned
                .iter()
                .map(|(g, s)| (*g, s.as_str()))
                .collect();
            if !ext_refs.is_empty() {
                draw_external_legend(ui, pal, &ext_refs);
            }

            // Dynamic scroll-invariant proportional split across StackedMonitor charts
            let avail_h = remaining_viewport_height(ui).max(240.0);
            let vis_pts_total: usize = app
                .cal72_slots
                .iter()
                .filter(|s| s.visible_on_plot)
                .map(|s| s.samples.len())
                .sum();
            let shown_recent_rows =
                vis_pts_total.min(app.cal72_recent_readings_count.clamp(1, 500));
            let chevron_chrome = if app.cal72_recent_table_open {
                74.0 + (shown_recent_rows.clamp(1, 6) as f32) * 22.0
            } else {
                38.0
            };
            let extra_chrome = 88.0
                + chevron_chrome
                + if any_noise_data { 36.0 } else { 0.0 }
                + if app.cal72_show_tempco_scatter { 36.0 } else { 0.0 };
            let rem_plot_h = if ui.ctx().screen_rect().height() < 1000.0 {
                470.0
            } else {
                (avail_h - extra_chrome).max(260.0)
            };
            let (h_drift_def, h_temp_def, h_noise_def, h_scatter_def) =
                match (any_noise_data, app.cal72_show_tempco_scatter) {
                    (false, false) => (
                        (rem_plot_h * 0.58).max(180.0),
                        (rem_plot_h * 0.42).max(180.0),
                        0.0,
                        0.0,
                    ),
                    (true, false) => (
                        (rem_plot_h * 0.46).max(180.0),
                        (rem_plot_h * 0.30).max(150.0),
                        (rem_plot_h * 0.24).max(140.0),
                        0.0,
                    ),
                    (false, true) => (
                        (rem_plot_h * 0.44).max(180.0),
                        (rem_plot_h * 0.28).max(150.0),
                        0.0,
                        (rem_plot_h * 0.28).max(160.0),
                    ),
                    (true, true) => (
                        (rem_plot_h * 0.36).max(180.0),
                        (rem_plot_h * 0.22).max(140.0),
                        (rem_plot_h * 0.20).max(130.0),
                        (rem_plot_h * 0.22).max(150.0),
                    ),
                };
            let h_drift = crate::theme::resizable_chart_height(
                ui,
                "cal72_stack_drift",
                h_drift_def,
                140.0,
                900.0,
            );
            let h_temp = crate::theme::resizable_chart_height(
                ui,
                "cal72_stack_temp",
                h_temp_def,
                120.0,
                900.0,
            );
            let h_noise = crate::theme::resizable_chart_height(
                ui,
                "cal72_stack_noise",
                h_noise_def.max(130.0),
                120.0,
                900.0,
            );
            let h_scatter = crate::theme::resizable_chart_height(
                ui,
                "cal72_stack_tempco_scatter",
                h_scatter_def.max(150.0),
                120.0,
                900.0,
            );

            let y_center_obs = (min_y_obs + max_y_obs) * 0.5;
            let preset_y = if app.cal72_custom_y_enabled {
                Some((app.cal72_custom_y_min, app.cal72_custom_y_max))
            } else if y_mode.fixed_span_enabled {
                let sp = if y_mode.absolute_mode {
                    y_mode.fixed_span_abs.max(1e-12)
                } else {
                    y_mode.fixed_span_ppm.max(1e-6)
                };
                Some((y_center_obs - sp, y_center_obs + sp))
            } else if !y_mode.absolute_mode {
                app.cal72_y_scale_preset.map(|sp| (-sp, sp))
            } else {
                None
            };
            let preset_x = if time_mode.is_elapsed() && app.cal72_custom_x_enabled {
                let mult = if app.cal72_plot_x_days {
                    86_400.0
                } else {
                    3_600.0
                };
                Some((app.cal72_custom_x_min * mult, app.cal72_custom_x_max * mult))
            } else {
                None
            };

            let mut stack1_traces: Vec<(String, Vec<[f64; 2]>, Color32, bool)> = Vec::new();
            let mut stack1_annotated_pts: Vec<([f64; 2], Color32)> = Vec::new();
            for (i, slot) in app.cal72_slots.iter().enumerate() {
                if !slot.visible_on_plot || slot.samples.is_empty() {
                    continue;
                }
                let eff_samples = slot.epoch_samples();
                let slot_origin_unix =
                    slot_origin_unix_for(eff_samples).unwrap_or(global_origin_unix);
                let Some(c0) = eff_samples
                    .iter()
                    .find_map(|s| s.constant_value(&app.cal72_monitor_constant_key))
                    .filter(|v| v.abs() > 1e-15)
                else {
                    continue;
                };
                let col = Self::slot_color(i, pal.is_dark);
                let raw_pts: Vec<[f64; 2]> = eff_samples
                    .iter()
                    .filter_map(|s| {
                        let cv = s.constant_value(&app.cal72_monitor_constant_key)?;
                        let y = if y_mode.absolute_mode {
                            cv
                        } else {
                            ((cv - c0) / c0) * 1e6
                        };
                        let x = if time_mode.is_timestamp() {
                            pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                        } else {
                            (s.elapsed_hours * 3_600.0).max(0.0)
                        };
                        let pt = [x, y];
                        if s.annotation
                            .as_deref()
                            .is_some_and(|a| !a.trim().is_empty())
                        {
                            stack1_annotated_pts.push((pt, col));
                        }
                        Some(pt)
                    })
                    .collect();
                stack1_traces.push((format!("{} Raw", slot.label), raw_pts, col, false));

                if is_cal72_key
                    && app.cal72_show_temp_decoupled
                    && slot.analysis.temp_compensated_trace.len() >= 2
                {
                    let comp_pts: Vec<[f64; 2]> = slot
                        .analysis
                        .temp_compensated_trace
                        .iter()
                        .map(|&(eh, c_ppm)| {
                            let y = if y_mode.absolute_mode {
                                c0 * (1.0 + c_ppm * 1e-6)
                            } else {
                                c_ppm
                            };
                            let x = if time_mode.is_timestamp() {
                                slot_origin_unix + eh * 3_600.0
                            } else {
                                (eh * 3_600.0).max(0.0)
                            };
                            [x, y]
                        })
                        .collect();
                    stack1_traces.push((format!("{} Temp-Norm", slot.label), comp_pts, col, true));
                }
            }

            let y1_label = if y_mode.absolute_mode {
                if unit_suffix.is_empty() {
                    "Value".to_string()
                } else {
                    format!("Value ({})", unit_suffix.trim())
                }
            } else {
                "Δ ppm".to_string()
            };
            set_plot_x_link_group(ui.ctx(), "cal72_stack_drift", time_link);
            let drift_resp = with_subtle_plot_grid(ui, pal, |ui| {
                let mut plt = configure_time_axis_plot(
                    interactive_plot("cal72_stack_drift", nonce)
                        .height(h_drift)
                        .y_axis_label(y1_label.clone())
                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(h_drift, None))
                        .y_axis_min_width(if y_mode.absolute_mode { 76.0 } else { 54.0 })
                        .link_axis(time_link, [true, false]),
                    time_mode,
                    x_span_secs,
                    None,
                );
                if y_mode.absolute_mode {
                    plt = plt.y_axis_formatter(format_abs_y_tick);
                } else {
                    plt = plt.y_axis_formatter(bounded_dynamic_y_axis_formatter(None));
                }
                plt.show(ui, |plot_ui| {
                        apply_time_axis_plot_zoom_and_bounds(
                            plot_ui,
                            "cal72_stack_drift",
                            nonce,
                            time_mode,
                            fallback_x,
                            (min_y_obs - y_pad_obs, max_y_obs + y_pad_obs),
                            preset_x,
                            preset_y,
                        );
                        let baseline_y = if y_mode.absolute_mode { ref_c0 } else { 0.0 };
                        plot_ui.hline(
                            HLine::new(baseline_y)
                                .color(pal.border_strong)
                                .style(LineStyle::Dashed { length: 4.0 }),
                        );
                        let cone_x0 = if time_mode.is_timestamp() {
                            resolve_sn18a_cone_origin_unix(
                                &app.cal72_slots,
                                app.cal72_selected_slot_idx,
                                global_origin_unix,
                            )
                        } else {
                            0.0
                        };
                        let cone_x1 = x_max.max(cone_x0);
                        if app.cal72_show_sn18a_cone && cone_x1 > cone_x0 {
                            let max_days = (cone_x1 - cone_x0) / 86_400.0;
                            let bound_ppm = app.cal72_drift_limit_ppm_day * max_days;
                            let bound_y = if y_mode.absolute_mode {
                                ref_c0.abs() * (bound_ppm * 1e-6)
                            } else {
                                bound_ppm
                            };
                            plot_ui.polygon(
                                Polygon::new(PlotPoints::from(vec![
                                    [cone_x0, baseline_y],
                                    [cone_x1, baseline_y + bound_y],
                                    [cone_x1, baseline_y - bound_y],
                                ]))
                                .fill_color(
                                    pal.bad.gamma_multiply(if pal.is_dark { 0.09 } else { 0.07 }),
                                )
                                .stroke(egui::Stroke::NONE),
                            );
                            plot_ui.line(
                                Line::new(vec![[cone_x0, baseline_y], [cone_x1, baseline_y + bound_y]])
                                    .color(pal.bad)
                                    .width(1.3_f32)
                                    .style(LineStyle::Dotted { spacing: 5.0 }),
                            );
                            plot_ui.line(
                                Line::new(vec![[cone_x0, baseline_y], [cone_x1, baseline_y - bound_y]])
                                    .color(pal.bad)
                                    .width(1.3_f32)
                                    .style(LineStyle::Dotted { spacing: 5.0 }),
                            );
                        }

                        for (lbl, pts, col, is_comp) in &stack1_traces {
                            if *is_comp {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(pts, 450))
                                        .name(lbl.clone())
                                        .color(*col)
                                        .width(2.2_f32)
                                        .style(LineStyle::Dashed { length: 6.0 }),
                                );
                            } else {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(pts, 450))
                                        .name(lbl.clone())
                                        .color(col.gamma_multiply(
                                            if is_cal72_key && app.cal72_show_temp_decoupled {
                                                0.62
                                            } else {
                                                1.0
                                            },
                                        ))
                                        .width(1.8_f32),
                                );
                                if pts.len() == 1 {
                                    plot_ui.hline(
                                        HLine::new(pts[0][1])
                                            .color(col.gamma_multiply(0.55))
                                            .style(LineStyle::Dotted { spacing: 5.0 }),
                                    );
                                    plot_ui.points(
                                        Points::new(pts.clone())
                                            .color(*col)
                                            .radius(5.8_f32)
                                            .shape(MarkerShape::Diamond),
                                    );
                                } else {
                                    plot_ui.points(
                                        Points::new(sample_marker_points(pts, 200))
                                            .color(*col)
                                            .radius(3.1_f32)
                                            .shape(MarkerShape::Circle),
                                    );
                                }
                            }
                        }
                        for (pt, col) in &stack1_annotated_pts {
                            plot_ui.points(
                                Points::new(vec![*pt])
                                    .color(*col)
                                    .radius(5.4_f32)
                                    .shape(MarkerShape::Diamond),
                            );
                        }

                        let snap_refs: Vec<SnapSeries<'_>> = stack1_traces
                            .iter()
                            .map(|(lbl, pts, col, _)| SnapSeries {
                                name: lbl.as_str(),
                                points: pts.as_slice(),
                                color: *col,
                            })
                            .collect();
                        snap_plot_cursor(plot_ui, pal, &snap_refs)
                    })
            });
            let drift_plot_rect = drift_resp.response.rect;
            let drift_plot_h = drift_plot_rect.height();
            if stack1_traces.is_empty() {
                let (head, sub) = if app.cal72_polling_now {
                    (
                        "Acquiring first 3458A measurement — trace will appear when Sample #1 completes",
                        app.cal72_status_text.as_str(),
                    )
                } else if app.cal72_active {
                    (
                        "Session armed — graphs will populate automatically when data has been captured",
                        app.cal72_status_text.as_str(),
                    )
                } else {
                    (
                        "Graphs will populate here once data has been captured",
                        "Click Start Session, Capture Now, or Session & Data Import to begin plotting",
                    )
                };
                Self::draw_empty_plot_waiting_overlay(
                    ui,
                    drift_plot_rect,
                    if y_mode.absolute_mode { 76.0 } else { 54.0 },
                    pal,
                    head,
                    sub,
                );
            }
            let drift_ctx_action = handle_graph_point_context_menu(
                &drift_resp.response,
                pal,
                drift_resp.inner.as_ref(),
                |snap| {
                    resolve_cal72_context_target(
                        &app.cal72_slots,
                        snap,
                        time_mode,
                        false,
                        None,
                    )
                },
            );
            apply_graph_point_action(app, drift_ctx_action);
            let hovered_ann: Option<String> = drift_resp.inner.as_ref().and_then(|snap| {
                let target = resolve_cal72_context_target(
                    &app.cal72_slots,
                    snap,
                    time_mode,
                    false,
                    None,
                )?;
                app.cal72_slots
                    .get(target.slot_idx)?
                    .samples
                    .get(target.sample_idx)?
                    .annotation
                    .as_deref()
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(str::to_string)
            });
            draw_plot_reset_zoom_button(ui, pal, &drift_resp.response, "cal72_stack_drift", nonce);
            let drift_hover_origin_unix = drift_resp
                .inner
                .as_ref()
                .map(|snap| {
                    resolve_hovered_slot_origin_unix(
                        &app.cal72_slots,
                        &snap.series_name,
                        global_origin_unix,
                    )
                })
                .unwrap_or(global_origin_unix);
            show_snapped_hover_tooltip(drift_resp.response, pal, drift_resp.inner, |x, y| {
                let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                    time_mode,
                    x,
                    drift_hover_origin_unix,
                );
                let ts_s = pandora_core::format_utc_timestamp_full(ts_u);
                let el_txt = pandora_core::format_elapsed_engineering(el_s);
                let mut tip = if y_mode.absolute_mode {
                    let delta_ppm = if ref_c0.abs() > 1e-15 {
                        ((y - ref_c0) / ref_c0) * 1e6
                    } else {
                        0.0
                    };
                    format!(
                        "{ts_s} (Elapsed {el_txt})\nValue = {}\nΔ = {delta_ppm:+.4} ppm",
                        format_abs_value_with_unit(y, unit_suffix)
                    )
                } else {
                    format!("{ts_s} (Elapsed {el_txt})\nΔ = {y:+.4} ppm")
                };
                if let Some(ref ann) = hovered_ann {
                    tip.push_str(&format!("\nNote: {ann}"));
                }
                tip
            });

            crate::theme::resizable_chart_handle(
                ui,
                "cal72_stack_drift",
                h_drift_def,
                140.0,
                900.0,
                pal,
            );

            ui.add_space(5.0);

            // --- STACK 2: Internal Temperature (`TEMP?` °C) ---
            ui.label(
                RichText::new(format!(
                    "2. {meters_summary} — Internal Multimeter Temperature (TEMP? °C)"
                ))
                .size(12.5)
                .strong()
                .color(pal.text_primary),
            );

            type TempTraceEntry = (String, Vec<[f64; 2]>, Color32, Option<f64>, bool);
            let mut stack2_traces: Vec<TempTraceEntry> = Vec::new();
            for (i, slot) in app.cal72_slots.iter().enumerate() {
                if !slot.visible_on_plot || slot.samples.is_empty() {
                    continue;
                }
                let col = Self::slot_color(i, pal.is_dark);
                let eff_samples = slot.epoch_samples();
                let t_pts: Vec<[f64; 2]> = eff_samples
                    .iter()
                    .filter_map(|s| {
                        if s.is_fault() || !s.temp_c.is_finite() {
                            return None;
                        }
                        let x = if time_mode.is_timestamp() {
                            pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                        } else {
                            (s.elapsed_hours * 3_600.0).max(0.0)
                        };
                        x.is_finite().then_some([x, s.temp_c])
                    })
                    .collect();
                stack2_traces.push((
                    format!("{} TEMP?", slot.label),
                    t_pts,
                    col,
                    slot.analysis.modal_temp_c,
                    i == app.cal72_selected_slot_idx,
                ));
            }

            set_plot_x_link_group(ui.ctx(), "cal72_stack_temp", time_link);
            let temp_resp = with_subtle_plot_grid(ui, pal, |ui| {
                let plt = configure_time_axis_plot(
                    interactive_plot("cal72_stack_temp", nonce)
                        .height(h_temp)
                        .y_axis_label("TEMP? (°C)")
                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(h_temp, None))
                        .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                        .y_axis_min_width(54.0)
                        .link_axis(time_link, [true, false]),
                    time_mode,
                    x_span_secs,
                    None,
                );
                plt.show(ui, |plot_ui| {
                    apply_time_axis_plot_zoom_and_bounds(
                        plot_ui,
                        "cal72_stack_temp",
                        nonce,
                        time_mode,
                        fallback_x,
                        (min_temp_obs - temp_pad_obs, max_temp_obs + temp_pad_obs),
                        preset_x,
                        None,
                    );
                    for (lbl, t_pts, col, modal_opt, is_focus) in &stack2_traces {
                        plot_ui.line(
                            Line::new(decimate_minmax_pts(t_pts, 450))
                                .name(lbl.clone())
                                .color(*col)
                                .width(1.9_f32),
                        );
                        if t_pts.len() == 1 {
                            plot_ui.hline(
                                HLine::new(t_pts[0][1])
                                    .color(col.gamma_multiply(0.55))
                                    .style(LineStyle::Dotted { spacing: 5.0 }),
                            );
                            plot_ui.points(
                                Points::new(t_pts.clone())
                                    .color(*col)
                                    .radius(5.8_f32)
                                    .shape(MarkerShape::Diamond),
                            );
                        } else {
                            plot_ui.points(
                                Points::new(sample_marker_points(t_pts, 200))
                                    .color(*col)
                                    .radius(2.8_f32)
                                    .shape(MarkerShape::Circle),
                            );
                        }
                        if *is_focus {
                            if let Some(modal_t) = modal_opt {
                                plot_ui.hline(
                                    HLine::new(*modal_t)
                                        .color(*col)
                                        .style(LineStyle::Dotted { spacing: 5.0 }),
                                );
                            }
                        }
                    }

                    let snap_refs: Vec<SnapSeries<'_>> = stack2_traces
                        .iter()
                        .map(|(lbl, pts, col, _, _)| SnapSeries {
                            name: lbl.as_str(),
                            points: pts.as_slice(),
                            color: *col,
                        })
                        .collect();
                    snap_plot_cursor(plot_ui, pal, &snap_refs)
                })
            });
            let temp_plot_rect = temp_resp.response.rect;
            let temp_plot_h = temp_plot_rect.height();
            if stack2_traces.is_empty() {
                let (head, sub) = if app.cal72_polling_now {
                    (
                        "Acquiring TEMP? (°C) — temperature trace will appear when Sample #1 completes",
                        "Reading internal HP 3458A temperature alongside calibration constants",
                    )
                } else {
                    (
                        "Temperature graph will populate once data has been captured",
                        "Internal HP 3458A temperature (TEMP? °C) plots automatically with each sample",
                    )
                };
                Self::draw_empty_plot_waiting_overlay(ui, temp_plot_rect, 54.0, pal, head, sub);
            }
            let temp_ctx_action = handle_graph_point_context_menu(
                &temp_resp.response,
                pal,
                temp_resp.inner.as_ref(),
                |snap| {
                    resolve_cal72_context_target(
                        &app.cal72_slots,
                        snap,
                        time_mode,
                        false,
                        None,
                    )
                },
            );
            apply_graph_point_action(app, temp_ctx_action);
            draw_plot_reset_zoom_button(ui, pal, &temp_resp.response, "cal72_stack_temp", nonce);
            let temp_hover_origin_unix = temp_resp
                .inner
                .as_ref()
                .map(|snap| {
                    resolve_hovered_slot_origin_unix(
                        &app.cal72_slots,
                        &snap.series_name,
                        global_origin_unix,
                    )
                })
                .unwrap_or(global_origin_unix);
            show_snapped_hover_tooltip(temp_resp.response, pal, temp_resp.inner, |x, y| {
                let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                    time_mode,
                    x,
                    temp_hover_origin_unix,
                );
                format!(
                    "{} (Elapsed {})\nTEMP? = {y:.2} °C",
                    pandora_core::format_utc_timestamp_full(ts_u),
                    pandora_core::format_elapsed_engineering(el_s)
                )
            });
            let empty_note_drawn = stack1_traces.is_empty() && stack2_traces.is_empty();
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("cal72_stacked_plots_rendered"),
                    (drift_plot_h, temp_plot_h),
                );
                d.insert_temp(
                    egui::Id::new("cal72_empty_plot_note_rendered"),
                    empty_note_drawn,
                );
            });

            crate::theme::resizable_chart_handle(
                ui,
                "cal72_stack_temp",
                h_temp_def,
                120.0,
                900.0,
                pal,
            );

            if any_thp_data {
                ui.add_space(5.0);
                let mut thp_submode = y_mode.thp_submode;
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Lab Ambient THP Sensor")
                            .size(12.5)
                            .strong()
                            .color(pal.table_chart_title),
                    );
                    ui.selectable_value(&mut thp_submode, 0, "Temp (°C)");
                    ui.selectable_value(&mut thp_submode, 1, "Humidity (%RH)");
                    ui.selectable_value(&mut thp_submode, 2, "Pressure (hPa)");
                });
                if thp_submode != y_mode.thp_submode {
                    y_mode.thp_submode = thp_submode;
                    save_y_mode_state(ui.ctx(), y_mode.clone());
                }

                let thp_y_lbl = match thp_submode {
                    0 => "°C",
                    1 => "%RH",
                    _ => "hPa",
                };
                let mut thp_traces: Vec<(String, Vec<[f64; 2]>, Color32)> = Vec::new();
                let mut min_thp = f64::INFINITY;
                let mut max_thp = f64::NEG_INFINITY;
                for (i, slot) in app.cal72_slots.iter().enumerate() {
                    if !slot.visible_on_plot || slot.samples.is_empty() {
                        continue;
                    }
                    let col = Self::slot_color(i, pal.is_dark);
                    let eff_samples = slot.epoch_samples();
                    let pts: Vec<[f64; 2]> = eff_samples
                        .iter()
                        .filter_map(|s| {
                            let y = match thp_submode {
                                0 => s.env_temp_c?,
                                1 => s.env_rh_pct?,
                                _ => s.env_pressure_hpa?,
                            };
                            if !y.is_finite() {
                                return None;
                            }
                            min_thp = min_thp.min(y);
                            max_thp = max_thp.max(y);
                            let x = if time_mode.is_timestamp() {
                                pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                            } else {
                                (s.elapsed_hours * 3_600.0).max(0.0)
                            };
                            Some([x, y])
                        })
                        .collect();
                    if !pts.is_empty() {
                        thp_traces.push((format!("{} Lab THP", slot.label), pts, col));
                    }
                }
                if !min_thp.is_finite() || !max_thp.is_finite() {
                    min_thp = 20.0;
                    max_thp = 25.0;
                }
                let thp_pad = ((max_thp - min_thp) * 0.18).max(0.2);
                let h_thp_def = (h_temp_def * 0.85).max(125.0);
                let h_thp = crate::theme::resizable_chart_height(
                    ui,
                    "cal72_stack_thp",
                    h_thp_def,
                    120.0,
                    900.0,
                );

                set_plot_x_link_group(ui.ctx(), "cal72_stack_thp", time_link);
                let thp_resp = with_subtle_plot_grid(ui, pal, |ui| {
                    let plt = configure_time_axis_plot(
                        interactive_plot("cal72_stack_thp", nonce)
                            .height(h_thp)
                            .y_axis_label(thp_y_lbl)
                            .y_grid_spacer(bounded_dynamic_y_grid_spacer(h_thp, None))
                            .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                            .y_axis_min_width(if y_mode.absolute_mode { 76.0 } else { 54.0 })
                            .link_axis(time_link, [true, false]),
                        time_mode,
                        x_span_secs,
                        None,
                    );
                    plt.show(ui, |plot_ui| {
                        apply_time_axis_plot_zoom_and_bounds(
                            plot_ui,
                            "cal72_stack_thp",
                            nonce,
                            time_mode,
                            fallback_x,
                            (min_thp - thp_pad, max_thp + thp_pad),
                            preset_x,
                            None,
                        );
                        for (lbl, pts, col) in &thp_traces {
                            plot_ui.line(
                                Line::new(decimate_minmax_pts(pts, 450))
                                    .name(lbl.clone())
                                    .color(*col)
                                    .width(1.8_f32),
                            );
                            plot_ui.points(
                                Points::new(sample_marker_points(pts, 200))
                                    .color(*col)
                                    .radius(2.6_f32)
                                    .shape(MarkerShape::Circle),
                            );
                        }
                        let snap_refs: Vec<SnapSeries<'_>> = thp_traces
                            .iter()
                            .map(|(lbl, pts, col)| SnapSeries {
                                name: lbl.as_str(),
                                points: pts.as_slice(),
                                color: *col,
                            })
                            .collect();
                        snap_plot_cursor(plot_ui, pal, &snap_refs)
                    })
                });
                let thp_ctx_action = handle_graph_point_context_menu(
                    &thp_resp.response,
                    pal,
                    thp_resp.inner.as_ref(),
                    |snap| {
                        resolve_cal72_context_target(
                            &app.cal72_slots,
                            snap,
                            time_mode,
                            false,
                            None,
                        )
                    },
                );
                apply_graph_point_action(app, thp_ctx_action);
                draw_plot_reset_zoom_button(ui, pal, &thp_resp.response, "cal72_stack_thp", nonce);
                show_snapped_hover_tooltip(thp_resp.response, pal, thp_resp.inner, |x, y| {
                    let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                        time_mode,
                        x,
                        global_origin_unix,
                    );
                    format!(
                        "{} (Elapsed {})\nLab {thp_y_lbl} = {y:.2} {thp_y_lbl}",
                        pandora_core::format_utc_timestamp_full(ts_u),
                        pandora_core::format_elapsed_engineering(el_s)
                    )
                });
                crate::theme::resizable_chart_handle(
                    ui,
                    "cal72_stack_thp",
                    h_thp_def,
                    120.0,
                    900.0,
                    pal,
                );
            }

            // Only show Stack 3 when at least one slot actually recorded front-short noise/linearity data!
            if any_noise_data {
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "3. {meters_summary} — Zero-Short ADC Noise & Linearity"
                        ))
                        .size(12.5)
                        .strong()
                        .color(pal.text_primary),
                    );
                    ui.selectable_value(&mut app.cal72_noise_submode, 0, "10 V RMS Noise (ppm)");
                    ui.selectable_value(
                        &mut app.cal72_noise_submode,
                        1,
                        "NPLC 1 vs 100 Offset (ppm)",
                    );
                    ui.selectable_value(&mut app.cal72_noise_submode, 2, "1-Step Allan σy (ppm)");
                });

                let y3_lbl = match app.cal72_noise_submode {
                    0 => "ppm",
                    1 => "Δ ppm",
                    _ => "σy ppm",
                };
                let mut stack3_traces: Vec<(String, Vec<[f64; 2]>, Color32)> = Vec::new();
                let mut min_n_y = if app.cal72_noise_submode == 1 {
                    -APERTURE_OFFSET_WATCH_PPM
                } else {
                    0.0
                };
                let mut max_n_y = if app.cal72_noise_submode == 1 {
                    APERTURE_OFFSET_WATCH_PPM
                } else {
                    NOISE_WATCH_NPLC100_PPM * 1.3
                };
                for (i, slot) in app.cal72_slots.iter().enumerate() {
                    if !slot.visible_on_plot || slot.samples.is_empty() {
                        continue;
                    }
                    let col = Self::slot_color(i, pal.is_dark);
                    let eff_samples = slot.epoch_samples();
                    let pts: Vec<[f64; 2]> = eff_samples
                        .iter()
                        .filter_map(|s| {
                            let y = match app.cal72_noise_submode {
                                0 => s.rms_noise_ppm?,
                                1 => s.nplc1_vs_100_ppm?,
                                _ => s.allan_dev_ppm?,
                            };
                            min_n_y = min_n_y.min(y);
                            max_n_y = max_n_y.max(y);
                            let x = if time_mode.is_timestamp() {
                                pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                            } else {
                                (s.elapsed_hours * 3_600.0).max(0.0)
                            };
                            Some([x, y])
                        })
                        .collect();
                    if !pts.is_empty() {
                        stack3_traces.push((slot.label.clone(), pts, col));
                    }
                }
                let n_pad = ((max_n_y - min_n_y) * 0.16).max(0.005);

                set_plot_x_link_group(ui.ctx(), "cal72_stack_noise", time_link);
                let noise_resp = with_subtle_plot_grid(ui, pal, |ui| {
                    configure_time_axis_plot(
                        interactive_plot("cal72_stack_noise", nonce)
                            .height(h_noise)
                            .y_axis_label(y3_lbl)
                            .y_grid_spacer(bounded_dynamic_y_grid_spacer(h_noise, None))
                            .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                            .y_axis_min_width(54.0)
                            .link_axis(time_link, [true, false]),
                        time_mode,
                        x_span_secs,
                        None,
                    )
                        .show(ui, |plot_ui| {
                            apply_time_axis_plot_zoom_and_bounds(
                                plot_ui,
                                "cal72_stack_noise",
                                nonce,
                                time_mode,
                                fallback_x,
                                (min_n_y - n_pad, max_n_y + n_pad),
                                preset_x,
                                None,
                            );
                            if app.cal72_noise_submode == 0 {
                                plot_ui.hline(
                                    HLine::new(NOISE_WATCH_NPLC100_PPM)
                                        .name("0.025 ppm Watch (250 nV)")
                                        .color(pal.weak)
                                        .style(LineStyle::Dashed { length: 5.0 }),
                                );
                            } else if app.cal72_noise_submode == 1 {
                                plot_ui.hline(
                                    HLine::new(APERTURE_OFFSET_WATCH_PPM)
                                        .name("+0.25 ppm Linearity Watch")
                                        .color(pal.weak)
                                        .style(LineStyle::Dashed { length: 5.0 }),
                                );
                                plot_ui.hline(
                                    HLine::new(-APERTURE_OFFSET_WATCH_PPM)
                                        .name("-0.25 ppm Linearity Watch")
                                        .color(pal.weak)
                                        .style(LineStyle::Dashed { length: 5.0 }),
                                );
                            }

                            for (lbl, pts, col) in &stack3_traces {
                                plot_ui.line(
                                    Line::new(pts.clone())
                                        .name(lbl.clone())
                                        .color(*col)
                                        .width(1.9_f32),
                                );
                                plot_ui.points(
                                    Points::new(pts.clone())
                                        .color(*col)
                                        .radius(3.4_f32)
                                        .shape(MarkerShape::Diamond),
                                );
                            }

                            let snap_refs: Vec<SnapSeries<'_>> = stack3_traces
                                .iter()
                                .map(|(lbl, pts, col)| SnapSeries {
                                    name: lbl.as_str(),
                                    points: pts.as_slice(),
                                    color: *col,
                                })
                                .collect();
                            snap_plot_cursor(plot_ui, pal, &snap_refs)
                        })
                });
                let noise_ctx_action = handle_graph_point_context_menu(
                    &noise_resp.response,
                    pal,
                    noise_resp.inner.as_ref(),
                    |snap| {
                        resolve_cal72_context_target(
                            &app.cal72_slots,
                            snap,
                            time_mode,
                            false,
                            None,
                        )
                    },
                );
                apply_graph_point_action(app, noise_ctx_action);
                draw_plot_reset_zoom_button(ui, pal, &noise_resp.response, "cal72_stack_noise", nonce);
                show_snapped_hover_tooltip(noise_resp.response, pal, noise_resp.inner, |x, y| {
                    let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                        time_mode,
                        x,
                        global_origin_unix,
                    );
                    format!(
                        "{} (Elapsed {})\n{y3_lbl} = {y:.4}",
                        pandora_core::format_utc_timestamp_full(ts_u),
                        pandora_core::format_elapsed_engineering(el_s)
                    )
                });
                crate::theme::resizable_chart_handle(
                    ui,
                    "cal72_stack_noise",
                    h_noise_def.max(130.0),
                    120.0,
                    900.0,
                    pal,
                );
            }

            // --- STACK 4: Detrended Constant vs TEMP? Scatter & Tempco Fit ---
            if app.cal72_show_tempco_scatter {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "4. {meters_summary} — Time-Detrended {active_const_title} ppms vs TEMP? (°C)"
                    ))
                    .size(12.5)
                    .strong()
                    .color(pal.text_primary),
                );

                type ScatterTraceEntry =
                    (String, Vec<[f64; 2]>, Color32, Option<([f64; 2], [f64; 2])>);
                let mut stack4_traces: Vec<ScatterTraceEntry> = Vec::new();
                let mut sc_min_y = -0.15_f64;
                let mut sc_max_y = 0.15_f64;
                for (i, slot) in app.cal72_slots.iter().enumerate() {
                    if !slot.visible_on_plot || slot.samples.is_empty() {
                        continue;
                    }
                    let col = Self::slot_color(i, pal.is_dark);
                    let alpha = slot.analysis.temp_decoupled_ppm_per_day.unwrap_or(0.0);
                    let eff_samples = slot.epoch_samples();
                    let scatter: Vec<[f64; 2]> = eff_samples
                        .iter()
                        .map(|s| {
                            let detrended = s.cal72_ppm - alpha * (s.elapsed_hours / 24.0);
                            sc_min_y = sc_min_y.min(detrended);
                            sc_max_y = sc_max_y.max(detrended);
                            [s.temp_c, detrended]
                        })
                        .collect();
                    let fit_seg = if let (Some(beta), Some(min_t), Some(max_t), Some(modal_t)) = (
                        slot.analysis.tempco_ppm_per_c,
                        slot.analysis.min_temp_c,
                        slot.analysis.max_temp_c,
                        slot.analysis.modal_temp_c,
                    ) {
                        if (max_t - min_t) >= 0.15 && !scatter.is_empty() {
                            let mean_y = scatter.iter().map(|p| p[1]).sum::<f64>()
                                / (scatter.len() as f64);
                            let y_lo = mean_y + beta * (min_t - modal_t);
                            let y_hi = mean_y + beta * (max_t - modal_t);
                            Some(([min_t, y_lo], [max_t, y_hi]))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    stack4_traces.push((format!("{} Detrended", slot.label), scatter, col, fit_seg));
                }
                let sc_pad_y = ((sc_max_y - sc_min_y) * 0.15).max(0.06);

                let sc_resp = with_subtle_plot_grid(ui, pal, |ui| {
                    interactive_plot("cal72_stack_tempco_scatter", nonce)
                        .height(h_scatter)
                        .y_axis_label("Time-Detrended Δ ppm")
                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(h_scatter, None))
                        .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                        .x_axis_label("Internal Temperature TEMP? (°C)")
                        .show(ui, |plot_ui| {
                            apply_plot_zoom_and_preset_bounds(
                                plot_ui,
                                "cal72_stack_tempco_scatter",
                                nonce,
                                (min_temp_obs - temp_pad_obs, max_temp_obs + temp_pad_obs),
                                (sc_min_y - sc_pad_y, sc_max_y + sc_pad_y),
                                None,
                                preset_y,
                            );
                            for (lbl, scatter, col, fit_seg) in &stack4_traces {
                                plot_ui.points(
                                    Points::new(scatter.clone())
                                        .name(lbl.clone())
                                        .color(*col)
                                        .radius(4.2_f32),
                                );
                                if let Some((p0, p1)) = fit_seg {
                                    plot_ui.line(
                                        Line::new(vec![*p0, *p1])
                                            .color(*col)
                                            .width(1.8_f32)
                                            .style(LineStyle::Dashed { length: 5.0 }),
                                    );
                                }
                            }

                            let snap_refs: Vec<SnapSeries<'_>> = stack4_traces
                                .iter()
                                .map(|(lbl, pts, col, _)| SnapSeries {
                                    name: lbl.as_str(),
                                    points: pts.as_slice(),
                                    color: *col,
                                })
                                .collect();
                            snap_plot_cursor(plot_ui, pal, &snap_refs)
                        })
                });
                draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &sc_resp.response,
                    "cal72_stack_tempco_scatter",
                    nonce,
                );
                let sc_ctx_action = handle_graph_point_context_menu(
                    &sc_resp.response,
                    pal,
                    sc_resp.inner.as_ref(),
                    |snap| {
                        resolve_cal72_context_target(
                            &app.cal72_slots,
                            snap,
                            time_mode,
                            true,
                            None,
                        )
                    },
                );
                apply_graph_point_action(app, sc_ctx_action);
                show_snapped_hover_tooltip(sc_resp.response, pal, sc_resp.inner, |x, y| {
                    format!("TEMP? = {x:.2} °C\nDetrended Δ = {y:+.4} ppm")
                });
                crate::theme::resizable_chart_handle(
                    ui,
                    "cal72_stack_tempco_scatter",
                    h_scatter_def.max(150.0),
                    120.0,
                    900.0,
                    pal,
                );
            }

            ui.add_space(6.0);
            Self::show_recent_readings_chevron(app, ui, pal);
        });
    }

    fn show_recent_readings_chevron(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let n_limit = app.cal72_recent_readings_count.clamp(1, 500);
        let const_key = app.cal72_monitor_constant_key.clone();
        let const_lbl = constant_short_title(&const_key);
        let unit_suffix = constant_unit_suffix(&const_key);

        // Compute total matching sample count in O(#slots); only collect and sort rows when the
        // Recent Readings drawer is actually expanded, inspecting at most the trailing `n_limit`
        // samples per chronologically ordered slot.
        let mut total_available = 0usize;
        let mut collected: Vec<RecentReadingRow> = Vec::new();
        let mut active_slot_indices = Vec::new();
        for (slot_idx, slot) in app.cal72_slots.iter().enumerate() {
            if slot.enabled || !slot.samples.is_empty() {
                active_slot_indices.push((slot_idx, slot.label.clone()));
            }
            if let Some(only_i) = app.cal72_recent_unit_filter {
                if only_i != slot_idx {
                    continue;
                }
            } else if !slot.visible_on_plot && slot.samples.is_empty() {
                continue;
            }
            total_available += slot.samples.len();
            if !app.cal72_recent_table_open || slot.samples.is_empty() {
                continue;
            }
            let origin_idx = slot.effective_epoch_idx();
            let origin_t0 = slot.epoch_origin_utc.or_else(|| {
                slot.samples[origin_idx..]
                    .iter()
                    .find(|p| p.has_valid_cal72())
                    .or_else(|| slot.samples.get(origin_idx))
                    .map(|p| p.timestamp_utc)
            });
            let c0 = slot.samples[origin_idx..]
                .iter()
                .find_map(|p| p.constant_value(&const_key))
                .filter(|v| v.abs() > 1e-15);
            let start_idx = slot.samples.len().saturating_sub(n_limit);
            for (offset, samp) in slot.samples[start_idx..].iter().enumerate() {
                let samp_idx = start_idx + offset;
                let rel_h = if slot.has_custom_epoch() {
                    origin_t0.map_or(samp.elapsed_hours, |t0| {
                        (samp.timestamp_utc - t0).num_milliseconds() as f64 / 3_600_000.0
                    })
                } else {
                    samp.elapsed_hours
                };
                collected.push(RecentReadingRow {
                    slot_idx,
                    seq_no: samp_idx + 1,
                    meter_name: slot.label.clone(),
                    timestamp_utc: samp.timestamp_utc,
                    elapsed_hours: rel_h,
                    event_kind: samp.event_kind.clone(),
                    const_val: samp.constant_value(&const_key),
                    baseline_c0: c0,
                    temp_c: samp.temp_c,
                    err_codes: samp.err_codes.clone(),
                    env_temp_c: samp.env_temp_c,
                    env_rh_pct: samp.env_rh_pct,
                    env_pressure_hpa: samp.env_pressure_hpa,
                });
            }
        }
        if app.cal72_recent_table_open {
            collected.sort_by(|a, b| {
                b.timestamp_utc
                    .cmp(&a.timestamp_utc)
                    .then_with(|| a.slot_idx.cmp(&b.slot_idx))
            });
            collected.truncate(n_limit);
        }
        let shown_count = if app.cal72_recent_table_open {
            collected.len()
        } else {
            total_available.min(n_limit)
        };

        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    let chevron_glyph = if app.cal72_recent_table_open {
                        "▼"
                    } else {
                        "▶"
                    };
                    let hdr_text = if total_available == 0 {
                        format!("{chevron_glyph} Recent Readings (Last {n_limit} — 0 captured)")
                    } else {
                        format!(
                            "{chevron_glyph} Recent Readings (Showing {shown_count} of {total_available})"
                        )
                    };
                    let toggle_btn = egui::Button::new(
                        RichText::new(hdr_text)
                            .size(12.6)
                            .strong()
                            .color(pal.text_primary),
                    )
                    .frame(false);
                    if ui
                        .add(toggle_btn)
                        .on_hover_text(if app.cal72_recent_table_open {
                            "Click chevron to collapse Recent Readings table"
                        } else {
                            "Click chevron to expand Recent Readings table"
                        })
                        .clicked()
                    {
                        app.cal72_recent_table_open = !app.cal72_recent_table_open;
                        app.persist_local_state();
                    }

                    ui.separator();
                    ui.label(
                        RichText::new("Readings to show:")
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                    let mut count_val = app.cal72_recent_readings_count.clamp(1, 500);
                    if ui
                        .add(
                            egui::DragValue::new(&mut count_val)
                                .range(1..=500)
                                .speed(0.5),
                        )
                        .on_hover_text("Number of most recent readings to display (default: 5)")
                        .changed()
                    {
                        app.cal72_recent_readings_count = count_val.clamp(1, 500);
                        app.persist_local_state();
                    }
                    for &preset in &[5usize, 10, 25, 50] {
                        let is_sel = app.cal72_recent_readings_count == preset;
                        if ui
                            .selectable_label(is_sel, format!("{preset}"))
                            .on_hover_text(format!("Show last {preset} readings"))
                            .clicked()
                        {
                            app.cal72_recent_readings_count = preset;
                            app.cal72_recent_table_open = true;
                            app.persist_local_state();
                        }
                    }

                    if active_slot_indices.len() > 1 {
                        ui.separator();
                        if ui
                            .selectable_label(app.cal72_recent_unit_filter.is_none(), "All Meters")
                            .clicked()
                        {
                            app.cal72_recent_unit_filter = None;
                        }
                        for &(si, ref slbl) in &active_slot_indices {
                            let sc = Self::slot_color(si, pal.is_dark);
                            if ui
                                .selectable_label(
                                    app.cal72_recent_unit_filter == Some(si),
                                    RichText::new(slbl).color(sc),
                                )
                                .clicked()
                            {
                                app.cal72_recent_unit_filter = Some(si);
                            }
                        }
                    }
                });

                if app.cal72_recent_table_open {
                    ui.add_space(4.0);
                    if collected.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "No readings captured yet — the last {n_limit} measurements will appear in this table once data is captured."
                            ))
                            .size(12.0)
                            .color(pal.text_muted),
                        );
                    } else {
                        let use_days = app.cal72_plot_x_days;
                        let sci_fmt = app.raw_scientific_readout;
                        let elapsed_hdr = if use_days { "Elapsed (d)" } else { "Elapsed (h)" };
                        let headers = [
                            "UTC Timestamp",
                            elapsed_hdr,
                            "Meter (#)",
                            "Mode",
                            const_lbl.as_str(),
                            "Δ Baseline",
                            "TEMP?",
                            "Status / Lab THP",
                        ];
                        let ids: Vec<u64> = collected
                            .iter()
                            .map(|r| {
                                egui::Id::new((
                                    recent_reading_id(r.slot_idx, r.seq_no),
                                    r.timestamp_utc.timestamp_micros(),
                                    &const_key,
                                ))
                                .value()
                            })
                            .collect();

                        let mut grid = Grid::new(
                            ui,
                            "cal72_stacked_recent_readings_grid",
                            &headers,
                            ids,
                            |r, c| {
                                build_recent_reading_cell(
                                    &collected[r],
                                    c,
                                    use_days,
                                    sci_fmt,
                                    unit_suffix,
                                )
                            },
                        );
                        grid.toolbar(ui);

                        let scroll_out = crate::theme::show_bidirectional_table(
                            ui,
                            "cal72_stacked_recent_readings_hscroll",
                            36.0,
                            80.0,
                            Some(165.0),
                            |ui, tbl_h| {
                                let mut table = TableBuilder::new(ui)
                                    .id_salt("cal72_stacked_recent_readings_tbl")
                                    .striped(true)
                                    .resizable(true)
                                    .min_scrolled_height(80.0)
                                    .max_scroll_height(tbl_h);
                                if let Some(target) = grid.scroll_target() {
                                    table = table.scroll_to_row(target, None);
                                }
                                table
                                    .column(Column::initial(152.0))
                                    .column(Column::initial(78.0))
                                    .column(Column::initial(118.0))
                                    .column(Column::initial(92.0))
                                    .column(Column::initial(142.0))
                                    .column(Column::initial(104.0))
                                    .column(Column::initial(84.0))
                                    .column(Column::remainder().at_least(150.0))
                            .header(22.0, |mut h| {
                                for (c, title) in headers.iter().enumerate() {
                                    let resp = grid.column(&mut h, true, |ui| {
                                        ui.label(
                                            RichText::new(*title)
                                                .size(11.8)
                                                .strong()
                                                .color(pal.text_secondary),
                                        );
                                    });
                                    grid.header(&resp, c);
                                }
                            })
                            .body(|body| {
                                body.rows(20.0, collected.len(), |mut row| {
                                    let r = row.index();
                                    row.set_selected(grid.selected_row(r));
                                    let r_data = &collected[r];
                                    let sc = Self::slot_color(r_data.slot_idx, pal.is_dark);

                                    // Col 0: UTC Timestamp
                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(
                                            r_data.timestamp_utc.format("%Y-%m-%d %H:%M:%S").to_string(),
                                        );
                                    });
                                    grid.cell(&resp, r, 0);

                                    // Col 1: Elapsed
                                    let resp = grid.column(&mut row, false, |ui| {
                                        if use_days {
                                            ui.monospace(format!("{:.3} d", r_data.elapsed_hours / 24.0));
                                        } else {
                                            ui.monospace(format!("{:.2} h", r_data.elapsed_hours));
                                        }
                                    });
                                    grid.cell(&resp, r, 1);

                                    // Col 2: Meter (#)
                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.label(
                                            RichText::new(format!("{} #{}", r_data.meter_name, r_data.seq_no))
                                                .monospace()
                                                .strong()
                                                .color(sc),
                                        );
                                    });
                                    grid.cell(&resp, r, 2);

                                    // Col 3: Mode
                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(&r_data.event_kind);
                                    });
                                    grid.cell(&resp, r, 3);

                                    // Col 4: const_val
                                    let resp = grid.column(&mut row, false, |ui| {
                                        if let Some(cv) = r_data.const_val {
                                            let val_s = if sci_fmt {
                                                format!("{cv:+.8E}{unit_suffix}")
                                            } else {
                                                format_abs_value_with_unit(cv, unit_suffix)
                                            };
                                            ui.monospace(val_s);
                                        } else {
                                            ui.monospace("—");
                                        }
                                    });
                                    grid.cell(&resp, r, 4);

                                    // Col 5: Δ Baseline
                                    let resp = grid.column(&mut row, false, |ui| {
                                        if let (Some(cv), Some(base)) =
                                            (r_data.const_val, r_data.baseline_c0)
                                        {
                                            let d_ppm = ((cv - base) / base) * 1e6;
                                            ui.monospace(format!("{d_ppm:+.3} ppm"));
                                        } else {
                                            ui.monospace("—");
                                        }
                                    });
                                    grid.cell(&resp, r, 5);

                                    // Col 6: TEMP?
                                    let resp = grid.column(&mut row, false, |ui| {
                                        ui.monospace(format!("{:.2} °C", r_data.temp_c));
                                    });
                                    grid.cell(&resp, r, 6);

                                    // Col 7: Status / Lab THP
                                    let resp = grid.column(&mut row, false, |ui| {
                                        let thp = match (
                                            r_data.env_temp_c,
                                            r_data.env_rh_pct,
                                            r_data.env_pressure_hpa,
                                        ) {
                                            (Some(t), Some(rh), Some(p)) => {
                                                format!(" • {t:.2}°C {rh:.1}% {p:.1}hPa")
                                            }
                                            (Some(t), Some(rh), None) => {
                                                format!(" • {t:.2}°C {rh:.1}%")
                                            }
                                            (Some(t), None, _) => format!(" • {t:.2}°C"),
                                            _ => String::new(),
                                        };
                                        if r_data.err_codes.is_empty() {
                                            ui.monospace(format!("OK{thp}"));
                                        } else {
                                            let annotated = pandora_instruments::hp3458a::annotate_hp3458a_error_with_cal_constant(&r_data.err_codes);
                                            ui.label(
                                                RichText::new(format!("ERR {annotated}{thp}"))
                                                    .monospace()
                                                    .color(pal.bad),
                                            );
                                        }
                                    });
                                    grid.cell(&resp, r, 7);
                                });
                            })
                            },
                        );
                        let _ = crate::theme::finish_bidirectional_table_grid(
                            ui,
                            &mut grid,
                            &scroll_out,
                        );
                    }
                }
            });

        ui.ctx().data_mut(|d| {
            d.insert_temp(
                egui::Id::new("cal72_recent_chevron_rendered"),
                (
                    app.cal72_recent_table_open,
                    app.cal72_recent_readings_count,
                    shown_count,
                ),
            );
        });
    }

    fn show_per_unit_stacked_cards(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let time_mode = app.graph_time_axis_mode;
        let nonce = app.cal72_plot_bounds_nonce ^ ((time_mode.is_elapsed() as u64) << 40);
        let time_link = egui::Id::new(("cal72_per_unit_linked_x", nonce));
        let y_mode = load_y_mode_state(ui.ctx());
        let unit_suffix = constant_unit_suffix(&app.cal72_monitor_constant_key);
        let preset_x = if time_mode.is_elapsed() && app.cal72_custom_x_enabled {
            let mult = if app.cal72_plot_x_days {
                86_400.0
            } else {
                3_600.0
            };
            Some((app.cal72_custom_x_min * mult, app.cal72_custom_x_max * mult))
        } else {
            None
        };
        let empty_ts_anchor = ui.ctx().data_mut(|d| {
            *d.get_temp_mut_or_insert_with(
                egui::Id::new(("cal72_small_multiples_empty_ts_anchor", nonce)),
                || pandora_core::datetime_to_unix_secs(chrono::Utc::now()),
            )
        });
        let (shared_fallback_x, shared_span_secs) = compute_small_multiples_shared_x_bounds(
            &app.cal72_slots,
            &app.cal72_monitor_constant_key,
            time_mode,
            empty_ts_anchor,
        );
        let mut open_idx: Option<usize> = None;
        let mut pending_card_ctx_action: Option<GraphPointContextAction> = None;

        let n_vis = app
            .cal72_slots
            .iter()
            .filter(|s| s.visible_on_plot && (s.enabled || !s.samples.is_empty()))
            .count()
            .max(1);
        let avail_h = remaining_viewport_height(ui).max(240.0);
        let per_card_plot_h = ((avail_h - (n_vis as f32) * 54.0) / (n_vis as f32)).max(170.0);

        for i in 0..app.cal72_slots.len() {
            if !app.cal72_slots[i].visible_on_plot {
                continue;
            }
            if !app.cal72_slots[i].enabled && app.cal72_slots[i].samples.is_empty() {
                continue;
            }
            let col = Self::slot_color(i, pal.is_dark);
            let slot = &app.cal72_slots[i];
            let a = &slot.analysis;

            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.2_f32, col.gamma_multiply(0.65)))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 5.0, col);
                        ui.label(
                            RichText::new(format!(
                                "{} — {} Stability",
                                slot.label,
                                constant_short_title(&app.cal72_monitor_constant_key)
                            ))
                            .strong()
                            .color(col),
                        );
                        let (v_fg, v_bg) = Self::verdict_colors(a.verdict, pal);
                        draw_pill(ui, a.verdict.badge_text(), v_fg, v_bg);
                        if let Some((fault_ts, ref fault_msg)) = slot.last_fault {
                            let pill_resp = ui.label(
                                RichText::new("COMM FAULT")
                                    .size(11.0)
                                    .strong()
                                    .color(pal.weak),
                            );
                            pill_resp.on_hover_text(format!(
                                "Last transport/connection fault at {} (measurement CSV untouched):\n{fault_msg}",
                                fault_ts.format("%Y-%m-%d %H:%M:%S UTC")
                            ));
                        }

                        let summary_txt = format!(
                            "Temp-Norm: {}  •  Tempco: {}  •  Modal T: {}  •  Noise: {}",
                            a.temp_decoupled_ppm_per_day
                                .map(|v| format!("{v:+.3} ppm/d"))
                                .unwrap_or_else(|| "—".into()),
                            a.tempco_ppm_per_c
                                .map(|b| format!("{b:+.2} ppm/°C"))
                                .unwrap_or_else(|| "—".into()),
                            a.modal_temp_c
                                .map(|t| format!("{t:.1} °C"))
                                .unwrap_or_else(|| "—".into()),
                            a.mean_rms_noise_ppm
                                .map(|n| format!("{n:.3} ppm"))
                                .unwrap_or_else(|| "—".into()),
                        );
                        ui.label(
                            RichText::new(summary_txt)
                                .size(12.0)
                                .color(pal.text_secondary),
                        );

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .button(RichText::new("Open 2x2 Analyzer ->").strong())
                                .clicked()
                            {
                                open_idx = Some(i);
                            }
                        });
                    });

                    let eff_samples = slot.epoch_samples();
                    let slot_origin_unix =
                        slot_origin_unix_for(eff_samples).unwrap_or(empty_ts_anchor);
                    let c0 = eff_samples
                        .iter()
                        .find_map(|s| s.constant_value(&app.cal72_monitor_constant_key))
                        .filter(|v| v.abs() > 1e-15)
                        .unwrap_or(1.0);
                    let raw_pts: Vec<[f64; 2]> = eff_samples
                        .iter()
                        .filter_map(|s| {
                            let cv = s.constant_value(&app.cal72_monitor_constant_key)?;
                            let y = if y_mode.absolute_mode {
                                cv
                            } else {
                                ((cv - c0) / c0) * 1e6
                            };
                            let x = if time_mode.is_timestamp() {
                                pandora_core::datetime_to_unix_secs(s.timestamp_utc)
                            } else {
                                (s.elapsed_hours * 3_600.0).max(0.0)
                            };
                            Some([x, y])
                        })
                        .collect();
                    let comp_pts: Vec<[f64; 2]> =
                        if app.cal72_monitor_constant_key.eq_ignore_ascii_case("CAL72")
                            && app.cal72_show_temp_decoupled
                            && a.temp_compensated_trace.len() >= 2
                        {
                            a.temp_compensated_trace
                                .iter()
                                .map(|&(eh, cp)| {
                                    let y = if y_mode.absolute_mode {
                                        c0 * (1.0 + cp * 1e-6)
                                    } else {
                                        cp
                                    };
                                    let x = if time_mode.is_timestamp() {
                                        slot_origin_unix + eh * 3_600.0
                                    } else {
                                        (eh * 3_600.0).max(0.0)
                                    };
                                    [x, y]
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };
                    let card_x_max = raw_pts
                        .iter()
                        .map(|p| p[0])
                        .fold(f64::NEG_INFINITY, f64::max);
                    let mut min_card_y = f64::INFINITY;
                    let mut max_card_y = f64::NEG_INFINITY;
                    for p in raw_pts.iter().chain(comp_pts.iter()) {
                        min_card_y = min_card_y.min(p[1]);
                        max_card_y = max_card_y.max(p[1]);
                    }
                    if !min_card_y.is_finite() || !max_card_y.is_finite() {
                        min_card_y = if y_mode.absolute_mode { c0 - 1e-6 } else { -0.1 };
                        max_card_y = if y_mode.absolute_mode { c0 + 1e-6 } else { 0.1 };
                    }
                    let card_pad_y = if y_mode.absolute_mode {
                        ((max_card_y - min_card_y) * 0.15).max(c0.abs() * 0.1e-6)
                    } else {
                        ((max_card_y - min_card_y) * 0.15).max(0.06)
                    };
                    let card_center_y = (min_card_y + max_card_y) * 0.5;
                    let card_preset_y = if app.cal72_custom_y_enabled {
                        Some((app.cal72_custom_y_min, app.cal72_custom_y_max))
                    } else if y_mode.fixed_span_enabled {
                        let sp = if y_mode.absolute_mode {
                            y_mode.fixed_span_abs.max(1e-12)
                        } else {
                            y_mode.fixed_span_ppm.max(1e-6)
                        };
                        Some((card_center_y - sp, card_center_y + sp))
                    } else if !y_mode.absolute_mode {
                        app.cal72_y_scale_preset.map(|sp| (-sp, sp))
                    } else {
                        None
                    };
                    let max_abs_y = raw_pts
                        .iter()
                        .chain(comp_pts.iter())
                        .map(|p| {
                            if y_mode.absolute_mode {
                                ((p[1] - c0) / c0) * 1e6
                            } else {
                                p[1]
                            }
                            .abs()
                        })
                        .fold(0.1_f64, f64::max);

                    let unit_plot_ids = [
                        "cal72_unit_card_plot_0",
                        "cal72_unit_card_plot_1",
                        "cal72_unit_card_plot_2",
                        "cal72_unit_card_plot_3",
                        "cal72_unit_card_plot_4",
                        "cal72_unit_card_plot_5",
                        "cal72_unit_card_plot_6",
                        "cal72_unit_card_plot_7",
                    ];
                    let pid = unit_plot_ids[i % unit_plot_ids.len()];
                    let raw_lbl = format!("{} Raw", slot.label);
                    let comp_lbl = format!("{} Temp-Norm", slot.label);
                    let card_y_lbl = if y_mode.absolute_mode {
                        if unit_suffix.is_empty() {
                            "Value".to_string()
                        } else {
                            format!("Value ({})", unit_suffix.trim())
                        }
                    } else {
                        "Δ ppm".to_string()
                    };

                    let card_plot_h = crate::theme::resizable_chart_height(
                        ui,
                        pid,
                        per_card_plot_h,
                        140.0,
                        900.0,
                    );
                    set_plot_x_link_group(ui.ctx(), pid, time_link);
                    let card_resp = with_subtle_plot_grid(ui, pal, |ui| {
                        let mut plt = configure_time_axis_plot(
                            interactive_plot(pid, nonce)
                                .height(card_plot_h)
                                .y_axis_label(card_y_lbl.clone())
                                .y_grid_spacer(bounded_dynamic_y_grid_spacer(card_plot_h, None))
                                .y_axis_min_width(if y_mode.absolute_mode { 74.0 } else { 52.0 })
                                .link_axis(time_link, [true, false]),
                            time_mode,
                            shared_span_secs,
                            None,
                        );
                        if y_mode.absolute_mode {
                            plt = plt.y_axis_formatter(format_abs_y_tick);
                        } else {
                            plt = plt.y_axis_formatter(bounded_dynamic_y_axis_formatter(None));
                        }
                        plt.show(ui, |plot_ui| {
                                apply_time_axis_plot_zoom_and_bounds(
                                    plot_ui,
                                    pid,
                                    nonce,
                                    time_mode,
                                    shared_fallback_x,
                                    (min_card_y - card_pad_y, max_card_y + card_pad_y),
                                    preset_x,
                                    card_preset_y,
                                );
                                let baseline_y = if y_mode.absolute_mode { c0 } else { 0.0 };
                                plot_ui.hline(
                                    HLine::new(baseline_y)
                                        .color(pal.border_strong)
                                        .style(LineStyle::Dashed { length: 4.0 }),
                                );
                                let cone_x0 = if time_mode.is_timestamp() {
                                    slot_origin_unix
                                } else {
                                    0.0
                                };
                                let cone_x1 = if card_x_max.is_finite() {
                                    card_x_max.max(cone_x0)
                                } else {
                                    cone_x0
                                };
                                let max_d = (cone_x1 - cone_x0) / 86_400.0;
                                let bound_ppm = app.cal72_drift_limit_ppm_day * max_d;
                                let bound_y = if y_mode.absolute_mode {
                                    c0.abs() * (bound_ppm * 1e-6)
                                } else {
                                    bound_ppm
                                };
                                if app.cal72_show_sn18a_cone
                                    && cone_x1 > cone_x0
                                    && max_abs_y >= 0.25 * bound_ppm
                                {
                                    plot_ui.polygon(
                                        Polygon::new(PlotPoints::from(vec![
                                            [cone_x0, baseline_y],
                                            [cone_x1, baseline_y + bound_y],
                                            [cone_x1, baseline_y - bound_y],
                                        ]))
                                        .fill_color(pal.bad.gamma_multiply(0.07))
                                        .stroke(egui::Stroke::NONE),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![[cone_x0, baseline_y], [cone_x1, baseline_y + bound_y]])
                                            .color(pal.bad.gamma_multiply(0.75))
                                            .width(1.1_f32)
                                            .style(LineStyle::Dotted { spacing: 5.0 }),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![[cone_x0, baseline_y], [cone_x1, baseline_y - bound_y]])
                                            .color(pal.bad.gamma_multiply(0.75))
                                            .width(1.1_f32)
                                            .style(LineStyle::Dotted { spacing: 5.0 }),
                                    );
                                }
                                if !raw_pts.is_empty() {
                                    plot_ui.line(
                                        Line::new(decimate_minmax_pts(&raw_pts, 300))
                                            .color(col.gamma_multiply(0.65))
                                            .width(1.6_f32),
                                    );
                                    plot_ui.points(
                                        Points::new(sample_marker_points(&raw_pts, 200))
                                            .color(col)
                                            .radius(2.8_f32)
                                            .shape(MarkerShape::Circle),
                                    );
                                }
                                if !comp_pts.is_empty() {
                                    plot_ui.line(
                                        Line::new(decimate_minmax_pts(&comp_pts, 300))
                                            .color(col)
                                            .width(2.0_f32)
                                            .style(LineStyle::Dashed { length: 6.0 }),
                                    );
                                }

                                let mut snap_list = vec![SnapSeries {
                                    name: &raw_lbl,
                                    points: &raw_pts,
                                    color: col,
                                }];
                                if !comp_pts.is_empty() {
                                    snap_list.push(SnapSeries {
                                        name: &comp_lbl,
                                        points: &comp_pts,
                                        color: col,
                                    });
                                }
                                snap_plot_cursor(plot_ui, pal, &snap_list)
                            })
                    });
                    let card_plot_rect = card_resp.response.rect;
                    if raw_pts.is_empty() {
                        Self::draw_empty_plot_waiting_overlay(
                            ui,
                            card_plot_rect,
                            if y_mode.absolute_mode { 74.0 } else { 52.0 },
                            pal,
                            "Graphs will populate here once data has been captured",
                            "Start Session, Capture Now, or Session & Data Import to record readings",
                        );
                    }
                    let card_ctx_action = handle_graph_point_context_menu(
                        &card_resp.response,
                        pal,
                        card_resp.inner.as_ref(),
                        |snap| {
                            resolve_cal72_context_target(
                                &app.cal72_slots,
                                snap,
                                time_mode,
                                false,
                                Some(i),
                            )
                        },
                    );
                    if card_ctx_action.is_some() {
                        pending_card_ctx_action = card_ctx_action;
                    }
                    draw_plot_reset_zoom_button(ui, pal, &card_resp.response, pid, nonce);
                    show_snapped_hover_tooltip(card_resp.response, pal, card_resp.inner, |x, y| {
                        let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                            time_mode,
                            x,
                            slot_origin_unix,
                        );
                        let ts_s = pandora_core::format_utc_timestamp_full(ts_u);
                        let el_txt = pandora_core::format_elapsed_engineering(el_s);
                        if y_mode.absolute_mode {
                            let delta_ppm = if c0.abs() > 1e-15 {
                                ((y - c0) / c0) * 1e6
                            } else {
                                0.0
                            };
                            format!(
                                "{ts_s} (Elapsed {el_txt})\nValue = {}\nΔ = {delta_ppm:+.4} ppm",
                                format_abs_value_with_unit(y, unit_suffix)
                            )
                        } else {
                            format!("{ts_s} (Elapsed {el_txt})\nΔ = {y:+.4} ppm")
                        }
                    });
                    crate::theme::resizable_chart_handle(
                        ui,
                        pid,
                        per_card_plot_h,
                        140.0,
                        900.0,
                        pal,
                    );
                });
            ui.add_space(5.0);
        }

        if let Some(di) = open_idx {
            app.open_deep_analyzer(di);
        }
        apply_graph_point_action(app, pending_card_ctx_action);
    }

    fn show_tables_and_projections_card(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal(|ui| {
                ui.selectable_value(
                    &mut app.cal72_table_subtab,
                    0,
                    "Unit Health & SN18A Summary",
                );
                ui.selectable_value(
                    &mut app.cal72_table_subtab,
                    1,
                    "Tempco Projections & Windows",
                );
                ui.selectable_value(&mut app.cal72_table_subtab, 2, "Findings & CSV Log");
                ui.selectable_value(
                    &mut app.cal72_table_subtab,
                    3,
                    "All 253 Constants (CAL? 1..253)",
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(RichText::new("Open Deep Analyzer ->").strong())
                        .on_hover_text(
                            "Open the per-unit Deep Stability & U180 Analyzer for the selected Focus Unit",
                        )
                        .clicked()
                    {
                        let idx = app.cal72_selected_slot_idx;
                        app.open_deep_analyzer(idx);
                    }
                    let cur_name = app
                        .cal72_slots
                        .get(app.cal72_selected_slot_idx)
                        .map(|s| s.label.clone())
                        .unwrap_or_default();
                    let focus_cb = egui::ComboBox::from_id_salt("cal72_focus_unit")
                        .selected_text(format!("Focus: {cur_name}"))
                        .width(195.0)
                        .show_ui(ui, |ui| {
                            for (i, s) in app.cal72_slots.iter().enumerate() {
                                ui.selectable_value(&mut app.cal72_selected_slot_idx, i, &s.label);
                            }
                        });
                    if let Some(next_slot) = crate::panels::wheel_step_index(
                        ui,
                        focus_cb.response.rect,
                        app.cal72_selected_slot_idx,
                        app.cal72_slots.len(),
                    ) {
                        app.cal72_selected_slot_idx = next_slot;
                    }
                });
            });

            ui.add_space(8.0);
            match app.cal72_table_subtab {
                0 => Self::show_summary_matrix(app, ui, pal),
                1 => Self::show_tempco_projections(app, ui, pal),
                2 => Self::show_findings_and_raw_log(app, ui, pal),
                _ => Self::show_all_253_constants_viewer(app, ui, pal),
            }
        });
    }

    fn show_summary_matrix(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        ui.label(
            RichText::new(format!(
                "Click any unit row to inspect its modal temperature projections, rolling window fits, and CSV log. Active drift watch limit: ±{:.3} ppm/day (HP SN18A = ±0.43 ppm/day).",
                app.cal72_drift_limit_ppm_day
            ))
            .size(12.5)
            .color(pal.text_muted),
        );
        ui.add_space(4.0);

        let mut open_deep_slot: Option<usize> = None;
        let row_cnt = app.cal72_slots.len();

        let headers = [
            "3458A Unit",
            "U180 Verdict",
            "Span",
            "Latest CAL? 72",
            "Net Δ",
            "SN18A Raw",
            "Temp-Comp U180",
            "Tempco (R²)",
            "Modal T",
            "10V Noise",
            "NPLC / Errs",
            "Deep Dive",
        ];
        let ids: Vec<u64> = app
            .cal72_slots
            .iter()
            .enumerate()
            .map(|(i, sl)| egui::Id::new((i, &sl.slot_id, &sl.label)).value())
            .collect();

        let mut grid = Grid::new(ui, "cal72_summary_matrix_grid", &headers, ids, |r, c| {
            build_summary_matrix_cell(&app.cal72_slots[r].label, &app.cal72_slots[r].analysis, c)
        });
        grid.toolbar(ui);

        let scroll_out = crate::theme::show_bidirectional_table(
            ui,
            "cal72_summary_matrix_hscroll",
            42.0,
            80.0,
            Some(340.0),
            |ui, summary_tbl_h| {
                let mut table = TableBuilder::new(ui)
                    .id_salt("cal72_summary_matrix_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(summary_tbl_h)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center));
                if let Some(target) = grid.scroll_target() {
                    table = table.scroll_to_row(target, None);
                }
                table
                    .column(Column::initial(142.0))
                    .column(Column::initial(114.0))
                    .column(Column::initial(64.0))
                    .column(Column::initial(96.0))
                    .column(Column::initial(74.0))
                    .column(Column::initial(80.0))
                    .column(Column::initial(104.0))
                    .column(Column::initial(100.0))
                    .column(Column::initial(68.0))
                    .column(Column::initial(76.0))
                    .column(Column::initial(88.0))
                    .column(Column::remainder().at_least(86.0))
                    .header(26.0, |mut h| {
                        for (c, title) in headers.iter().enumerate() {
                            let resp = grid.column(&mut h, true, |ui| {
                                ui.label(RichText::new(*title).strong().color(pal.text_secondary));
                            });
                            grid.header(&resp, c);
                        }
                    })
                    .body(|body| {
                        body.rows(28.0, row_cnt, |mut row| {
                            let i = row.index();
                            row.set_selected(
                                grid.selected_row(i) || app.cal72_selected_slot_idx == i,
                            );
                            let slot = &app.cal72_slots[i];
                            let a: &Cal72SlotAnalysis = &slot.analysis;
                            let swatch = Self::slot_color(i, pal.is_dark);

                            // Col 0: 3458A Unit
                            let resp = grid.column(&mut row, false, |ui| {
                                let (r, _) = ui.allocate_exact_size(
                                    egui::vec2(8.0, 8.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(r.center(), 4.0, swatch);
                                ui.label(RichText::new(&slot.label).strong());
                            });
                            grid.cell(&resp, i, 0);

                            // Col 1: U180 Verdict
                            let resp = grid.column(&mut row, false, |ui| {
                                let (fg, bg) = Self::verdict_colors(a.verdict, pal);
                                draw_pill(ui, a.verdict.badge_text(), fg, bg);
                            });
                            grid.cell(&resp, i, 1);

                            // Col 2: Span
                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(format!(
                                    "{:.1}d ({})",
                                    a.elapsed_days, a.sample_count
                                ));
                            });
                            grid.cell(&resp, i, 2);

                            // Col 3: Latest CAL? 72
                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(
                                    a.latest_cal72
                                        .map(|v| format!("{v:.8}"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            grid.cell(&resp, i, 3);

                            // Col 4: Net Δ
                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(
                                    a.net_delta_ppm
                                        .map(|v| format!("{v:+.3} ppm"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            grid.cell(&resp, i, 4);

                            // Col 5: SN18A Raw
                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(
                                    a.sn18a_endpoint_ppm_per_day
                                        .map(|v| format!("{v:+.3}/d"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            grid.cell(&resp, i, 5);

                            // Col 6: Temp-Comp U180
                            let resp = grid.column(&mut row, false, |ui| {
                                if let Some(alpha) = a.temp_decoupled_ppm_per_day {
                                    let col = if alpha.abs() > app.cal72_drift_limit_ppm_day {
                                        pal.bad
                                    } else if alpha.abs() > app.cal72_drift_limit_ppm_day * 0.60 {
                                        pal.weak
                                    } else {
                                        pal.good
                                    };
                                    let txt = match a.alpha_ci95_ppm_per_day {
                                        Some(ci) => format!("{alpha:+.3}±{ci:.2}"),
                                        None => format!("{alpha:+.3}/d"),
                                    };
                                    ui.label(RichText::new(txt).monospace().strong().color(col));
                                } else {
                                    ui.monospace("—");
                                }
                            });
                            grid.cell(&resp, i, 6);

                            // Col 7: Tempco (R²)
                            let resp = grid.column(&mut row, false, |ui| {
                                if let Some(tc) = a.tempco_ppm_per_c {
                                    let r2 = a.bivariate_r2.unwrap_or(0.0);
                                    ui.monospace(format!("{tc:+.2}/°C ({r2:.2})"));
                                } else {
                                    ui.monospace("—");
                                }
                            });
                            grid.cell(&resp, i, 7);

                            // Col 8: Modal T
                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(
                                    a.modal_temp_c
                                        .map(|t| format!("{t:.1} °C"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            grid.cell(&resp, i, 8);

                            // Col 9: 10V Noise
                            let resp = grid.column(&mut row, false, |ui| {
                                ui.monospace(
                                    a.mean_rms_noise_ppm
                                        .map(|n| format!("{n:.3} ppm"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            grid.cell(&resp, i, 9);

                            // Col 10: NPLC / Errs
                            let resp = grid.column(&mut row, false, |ui| {
                                let lin = a
                                    .latest_aperture_offset_ppm
                                    .map(|v| format!("{v:+.2} ppm"))
                                    .unwrap_or_else(|| "—".into());
                                if a.hardware_fault_count > 0 {
                                    ui.label(
                                        RichText::new(format!(
                                            "{lin} • {} A3 ERR!",
                                            a.hardware_fault_count
                                        ))
                                        .monospace()
                                        .color(pal.bad),
                                    );
                                } else if a.nvram_warning_count > 0 {
                                    ui.label(
                                        RichText::new(format!(
                                            "{lin} • {} NVRAM!",
                                            a.nvram_warning_count
                                        ))
                                        .monospace()
                                        .color(pal.weak),
                                    );
                                } else if a.non_a3_warning_count > 0 {
                                    ui.label(
                                        RichText::new(format!(
                                            "{lin} • {} WARN",
                                            a.non_a3_warning_count
                                        ))
                                        .monospace()
                                        .color(pal.weak),
                                    );
                                } else {
                                    ui.monospace(format!("{lin} • 0 err"));
                                }
                            });
                            grid.cell(&resp, i, 10);

                            // Col 11: Deep Dive
                            let resp = grid.column(&mut row, false, |ui| {
                                if ui.small_button("Analyze ->").clicked() {
                                    open_deep_slot = Some(i);
                                }
                            });
                            grid.cell(&resp, i, 11);
                        });
                    })
            },
        );

        let activated = crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
        if let Some(di) = open_deep_slot {
            app.open_deep_analyzer(di);
            return;
        }
        if let Some(sel) = activated {
            app.cal72_selected_slot_idx = sel;
        }

        if let Some(slot) = app.cal72_slots.get(app.cal72_selected_slot_idx) {
            if !slot.analysis.findings.is_empty() {
                ui.add_space(8.0);
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(format!("{} — Diagnostic Summary:", slot.label)).strong(),
                        );
                        for f in &slot.analysis.findings {
                            ui.label(RichText::new(format!("• {f}")).size(13.0));
                        }
                    });
            }
        }
    }

    fn show_tempco_projections(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(slot) = app.cal72_slots.get(app.cal72_selected_slot_idx) else {
            return;
        };
        let a = &slot.analysis;

        ui.label(
            RichText::new(format!(
                "{} — Projected CAL? 72 across Most Common Operating Temperatures & Rolling Time Windows",
                slot.label
            ))
            .strong(),
        );
        ui.label(
            RichText::new(
                "Separates reversible thermal shift β·(T - T_modal) from secular U180 drift α·t_days so you know what CAL? 72 and tempco to expect at your lab's actual operating temperatures.",
            )
            .size(12.5)
            .color(pal.text_muted),
        );
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            // Left Table: Projections at Most Common Temperatures in the Data + ACAL Guard Steps
            cols[0].label(
                RichText::new("Most Common TEMP? Values & +30-Day Projections")
                    .strong()
                    .color(pal.table_chart_title),
            );
            cols[0].add_space(4.0);
            crate::theme::show_bidirectional_table(
                &mut cols[0],
                "cal72_proj_left_hscroll",
                36.0,
                80.0,
                Some(260.0),
                |ui, tbl_h| {
                    TableBuilder::new(ui)
                        .id_salt("cal72_proj_left")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(80.0)
                        .max_scroll_height(tbl_h)
                        .column(Column::initial(142.0))
                        .column(Column::initial(72.0))
                        .column(Column::initial(84.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(108.0))
                        .column(Column::remainder().at_least(96.0))
                        .header(24.0, |mut h| {
                            for col in [
                                "Operating Bin",
                                "Share",
                                "Obs. Mean",
                                "Δ vs Modal",
                                "Proj. CAL? 72",
                                "In +30 Days",
                            ] {
                                h.col(|ui| {
                                    ui.label(
                                        RichText::new(col)
                                            .size(12.0)
                                            .strong()
                                            .color(pal.text_secondary),
                                    );
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(24.0, a.temp_projections.len(), |mut row| {
                                let p = &a.temp_projections[row.index()];
                                row.col(|ui| {
                                    ui.label(RichText::new(&p.bucket_label).size(12.5));
                                });
                                row.col(|ui| {
                                    ui.monospace(
                                        p.observed_share_pct
                                            .map(|s| format!("{s:.0}% ({})", p.observed_hits))
                                            .unwrap_or_else(|| "proj.".into()),
                                    );
                                });
                                row.col(|ui| {
                                    ui.monospace(
                                        p.empirical_mean_ppm
                                            .map(|m| format!("{m:+.2} ppm"))
                                            .unwrap_or_else(|| "—".into()),
                                    );
                                });
                                row.col(|ui| {
                                    ui.monospace(format!(
                                        "{:+.2} ppm",
                                        p.thermal_offset_vs_modal_ppm
                                    ));
                                });
                                row.col(|ui| {
                                    ui.monospace(format!("{:.8}", p.projected_cal72_now));
                                });
                                row.col(|ui| {
                                    ui.monospace(format!("{:+.2} ppm", p.projected_ppm_in_30d));
                                });
                            });
                        });
                },
            );

            // Right Table: Tempco & Drift Evolution Over Time Windows
            cols[1].label(
                RichText::new("Tempco & Drift Rate Evolution Over Time Windows")
                    .strong()
                    .color(pal.table_chart_title),
            );
            cols[1].add_space(4.0);
            crate::theme::show_bidirectional_table(
                &mut cols[1],
                "cal72_proj_right_hscroll",
                36.0,
                80.0,
                Some(260.0),
                |ui, tbl_h| {
                    TableBuilder::new(ui)
                        .id_salt("cal72_proj_right")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(80.0)
                        .max_scroll_height(tbl_h)
                        .column(Column::initial(126.0))
                        .column(Column::initial(64.0))
                        .column(Column::initial(72.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(100.0))
                        .column(Column::remainder().at_least(110.0))
                        .header(24.0, |mut h| {
                            for col in [
                                "Time Window",
                                "Pts / ΔT",
                                "Modal T",
                                "Raw Drift",
                                "Temp-Comp α",
                                "Tempco β (R²)",
                            ] {
                                h.col(|ui| {
                                    ui.label(
                                        RichText::new(col)
                                            .size(12.0)
                                            .strong()
                                            .color(pal.text_secondary),
                                    );
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(24.0, a.window_summaries.len(), |mut row| {
                                let w = &a.window_summaries[row.index()];
                                row.col(|ui| {
                                    ui.label(RichText::new(&w.window_label).size(12.5).strong());
                                });
                                row.col(|ui| {
                                    ui.monospace(format!(
                                        "{}/{:.1}°",
                                        w.sample_count, w.temp_span_pp_c
                                    ));
                                });
                                row.col(|ui| {
                                    ui.monospace(format!("{:.1} °C", w.modal_temp_c));
                                });
                                row.col(|ui| {
                                    ui.monospace(
                                        w.raw_drift_ppm_per_day
                                            .map(|v| format!("{v:+.3}/d"))
                                            .unwrap_or_else(|| "—".into()),
                                    );
                                });
                                row.col(|ui| {
                                    ui.monospace(
                                        w.temp_decoupled_ppm_per_day
                                            .map(|v| format!("{v:+.3}/d"))
                                            .unwrap_or_else(|| "—".into()),
                                    );
                                });
                                row.col(|ui| {
                                    if let Some(tc) = w.tempco_ppm_per_c {
                                        ui.monospace(format!(
                                            "{tc:+.2}/°C ({:.2})",
                                            w.fit_r2.unwrap_or(0.0)
                                        ));
                                    } else {
                                        ui.monospace("—");
                                    }
                                });
                            });
                        });
                },
            );
        });
    }

    fn show_findings_and_raw_log(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(slot) = app.cal72_slots.get(app.cal72_selected_slot_idx) else {
            return;
        };
        let csv_label = slot
            .csv_path
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| {
                format!(
                    "{}/{}_cal72.csv",
                    app.cal72_log_dir_text.trim(),
                    slot.slot_id
                )
            });

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("{} — Tracked CSV File:", slot.label))
                    .strong()
                    .color(pal.table_chart_title),
            );
            ui.monospace(&csv_label);
            ui.label(
                RichText::new(format!("({} rows, newest first)", slot.samples.len()))
                    .color(pal.text_muted),
            );
        });
        let env_temps: Vec<f64> = slot
            .samples
            .iter()
            .filter_map(|s| s.env_temp_c.filter(|v| v.is_finite()))
            .collect();
        let env_rhs: Vec<f64> = slot
            .samples
            .iter()
            .filter_map(|s| s.env_rh_pct.filter(|v| v.is_finite()))
            .collect();
        let env_ps: Vec<f64> = slot
            .samples
            .iter()
            .filter_map(|s| s.env_pressure_hpa.filter(|v| v.is_finite()))
            .collect();
        if !env_temps.is_empty() || !env_rhs.is_empty() || !env_ps.is_empty() {
            let mut thp_parts = Vec::new();
            if !env_temps.is_empty() {
                let mean_t = env_temps.iter().sum::<f64>() / env_temps.len() as f64;
                let min_t = env_temps.iter().copied().fold(f64::INFINITY, f64::min);
                let max_t = env_temps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                thp_parts.push(format!("{mean_t:.2} °C ({min_t:.2}..{max_t:.2})"));
            }
            if !env_rhs.is_empty() {
                let mean_rh = env_rhs.iter().sum::<f64>() / env_rhs.len() as f64;
                thp_parts.push(format!("{mean_rh:.1} %RH"));
            }
            if !env_ps.is_empty() {
                let mean_p = env_ps.iter().sum::<f64>() / env_ps.len() as f64;
                thp_parts.push(format!("{mean_p:.1} hPa"));
            }
            ui.label(
                RichText::new(format!("Lab Ambient THP: {}", thp_parts.join(" • ")))
                    .size(12.2)
                    .color(pal.text_secondary),
            );
        }
        ui.add_space(6.0);

        let n = slot.samples.len();
        let selected_slot_idx = app.cal72_selected_slot_idx;
        let origin_idx = slot.effective_epoch_idx();
        let has_custom_epoch = slot.has_custom_epoch();
        let epoch_baseline = has_custom_epoch
            .then(|| {
                slot.samples[origin_idx..]
                    .iter()
                    .find(|s| s.has_valid_cal72())
                    .or_else(|| slot.samples.get(origin_idx))
            })
            .flatten();
        let epoch_t0 = slot
            .epoch_origin_utc
            .or_else(|| epoch_baseline.map(|s| s.timestamp_utc));
        let epoch_c0 = epoch_baseline
            .map(|s| s.cal72)
            .filter(|v| v.is_finite() && v.abs() > 1e-12);
        let mut reset_table_epoch = false;
        if let Some(ep_lbl) = slot.epoch_indicator_label() {
            ui.horizontal_wrapped(|ui| {
                draw_pill(
                    ui,
                    &format!("Global Epoch / Origin: {ep_lbl}"),
                    pal.weak,
                    pal.card_alt_bg,
                );
                if ui
                    .button(
                        RichText::new("Reset Epoch / Origin to Start")
                            .size(11.8)
                            .strong()
                            .color(pal.weak),
                    )
                    .on_hover_text(
                        "Restore Hours and Δ (ppm) to the original first recorded sample across all meters (raw CSV untouched)",
                    )
                    .clicked()
                {
                    reset_table_epoch = true;
                }
            });
            ui.add_space(4.0);
        }
        let highlight_sample_idx = app
            .cal72_highlight_row
            .and_then(|(sl, si)| (sl == selected_slot_idx && si < n).then_some(si));
        let scroll_to_tbl_row = if app.cal72_scroll_to_highlight {
            highlight_sample_idx.map(|si| n.saturating_sub(1).saturating_sub(si))
        } else {
            None
        };

        let focus_annotation_sample_idx = app
            .cal72_focus_annotation_row
            .and_then(|(sl, si)| (sl == selected_slot_idx && si < n).then_some(si));
        let mut cleared_focus_ann = false;
        let mut pending_ann_edit: Option<(usize, String)> = None;

        crate::theme::show_bidirectional_table(
            ui,
            "cal72_raw_csv_hscroll",
            36.0,
            80.0,
            Some(320.0),
            |ui, tbl_h| {
                let mut tb = TableBuilder::new(ui)
                    .id_salt("cal72_raw_csv_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(tbl_h)
                    .column(Column::initial(155.0))
                    .column(Column::initial(68.0))
                    .column(Column::initial(84.0))
                    .column(Column::initial(68.0))
                    .column(Column::initial(155.0))
                    .column(Column::initial(114.0))
                    .column(Column::initial(84.0))
                    .column(Column::initial(104.0))
                    .column(Column::initial(98.0))
                    .column(Column::initial(82.0))
                    .column(Column::initial(88.0))
                    .column(Column::initial(135.0))
                    .column(Column::initial(100.0))
                    .column(Column::remainder().at_least(180.0));
                if let Some(target_row) = scroll_to_tbl_row {
                    tb = tb.scroll_to_row(target_row, Some(egui::Align::Center));
                }
                tb.header(24.0, |mut h| {
                    for col in [
                        "UTC Timestamp",
                        "Hours",
                        "Event",
                        "TEMP?",
                        "Lab THP",
                        "CAL? 72",
                        "Δ (ppm)",
                        "CAL? 1,1 (40kΩ)",
                        "CAL? 2,1 (7V)",
                        "Noise RMS",
                        "NPLC 1-100",
                        "CALSTR?",
                        "Errors",
                        "Annotation",
                    ] {
                        h.col(|ui| {
                            ui.label(
                                RichText::new(col)
                                    .size(12.0)
                                    .strong()
                                    .color(pal.text_secondary),
                            );
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, n, |mut row| {
                        let sample_idx = n - 1 - row.index();
                        if highlight_sample_idx == Some(sample_idx) {
                            row.set_selected(true);
                        }
                        let s = &slot.samples[sample_idx];
                        let is_epoch_row = has_custom_epoch && origin_idx < n && sample_idx == origin_idx;
                        let is_pre_epoch = has_custom_epoch && sample_idx < origin_idx;
                        let disp_hours = if let Some(t0) = epoch_t0 {
                            (s.timestamp_utc - t0).num_milliseconds() as f64 / 3_600_000.0
                        } else {
                            s.elapsed_hours
                        };
                        let disp_ppm = if let Some(c0) = epoch_c0 {
                            ((s.cal72 - c0) / c0) * 1e6
                        } else {
                            s.cal72_ppm
                        };
                        let row_col = if is_epoch_row {
                            pal.weak
                        } else if is_pre_epoch {
                            pal.text_muted
                        } else {
                            pal.text_primary
                        };
                        row.col(|ui| {
                            let ts_txt = if is_epoch_row {
                                format!("{} [EPOCH]", s.timestamp_utc.format("%Y-%m-%d %H:%M:%S"))
                            } else {
                                s.timestamp_utc.format("%Y-%m-%d %H:%M:%S").to_string()
                            };
                            ui.label(RichText::new(ts_txt).monospace().color(row_col));
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{disp_hours:.2}"))
                                    .monospace()
                                    .color(row_col),
                            );
                        });
                        row.col(|ui| {
                            ui.label(RichText::new(&s.event_kind).monospace().color(row_col));
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{:.2} °C", s.temp_c))
                                    .monospace()
                                    .color(row_col),
                            );
                        });
                        row.col(|ui| {
                            let thp_txt = match (s.env_temp_c, s.env_rh_pct, s.env_pressure_hpa) {
                                (Some(t), Some(rh), Some(p)) => {
                                    format!("{t:.2}°C {rh:.1}% {p:.1}hPa")
                                }
                                (Some(t), Some(rh), None) => format!("{t:.2}°C {rh:.1}%"),
                                (Some(t), None, _) => format!("{t:.2}°C"),
                                _ => "—".to_string(),
                            };
                            ui.label(RichText::new(thp_txt).monospace().color(row_col));
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{:.8}", s.cal72))
                                    .monospace()
                                    .color(row_col),
                            );
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{disp_ppm:+.3}"))
                                    .monospace()
                                    .color(row_col),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(
                                s.cal_40k_ohm
                                    .map(|v| format!("{v:.4}"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(
                                s.cal_7v_ref
                                    .map(|v| format!("{v:.6}"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(
                                s.rms_noise_ppm
                                    .map(|v| format!("{v:.3}"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(
                                s.nplc1_vs_100_ppm
                                    .map(|v| format!("{v:+.3}"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(if s.calstr.trim().is_empty() {
                                "—"
                            } else {
                                s.calstr.trim()
                            });
                        });
                        row.col(|ui| {
                            if s.err_codes.is_empty() {
                                ui.monospace("OK");
                            } else {
                                let annotated = pandora_instruments::hp3458a::annotate_hp3458a_error_with_cal_constant(&s.err_codes);
                                ui.label(RichText::new(annotated).monospace().color(pal.bad));
                            }
                        });
                        row.col(|ui| {
                            let edit_id =
                                egui::Id::new(("cal72_ann_edit", selected_slot_idx, sample_idx));
                            let is_focused = ui.memory(|m| m.has_focus(edit_id));
                            let mut buf: String = if is_focused {
                                ui.ctx()
                                    .data(|d| d.get_temp::<String>(edit_id))
                                    .unwrap_or_else(|| s.annotation.clone().unwrap_or_default())
                            } else {
                                s.annotation.clone().unwrap_or_default()
                            };
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut buf)
                                    .id(edit_id)
                                    .desired_width(f32::INFINITY)
                                    .hint_text("Add note…"),
                            );
                            if focus_annotation_sample_idx == Some(sample_idx) {
                                resp.request_focus();
                                cleared_focus_ann = true;
                            }
                            if resp.has_focus() || resp.changed() {
                                ui.ctx().data_mut(|d| d.insert_temp(edit_id, buf.clone()));
                            }
                            let committed = resp.lost_focus()
                                || (resp.has_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                            if committed {
                                pending_ann_edit = Some((sample_idx, buf));
                                ui.ctx().data_mut(|d| d.remove::<String>(edit_id));
                            }
                        });
                    });
                });
            },
        );
        if let Some((si, txt)) = pending_ann_edit {
            app.set_cal72_sample_annotation(selected_slot_idx, si, txt);
        }
        if cleared_focus_ann {
            app.cal72_focus_annotation_row = None;
        }
        if scroll_to_tbl_row.is_some() {
            app.cal72_scroll_to_highlight = false;
        }
        if reset_table_epoch {
            app.reset_cal72_epoch_origin(None);
        }
    }

    fn show_all_253_constants_viewer(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let slot_idx = app
            .cal72_selected_slot_idx
            .min(app.cal72_slots.len().saturating_sub(1));
        let Some(slot) = app.cal72_slots.get(slot_idx) else {
            return;
        };
        let slot_label = slot.label.clone();

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "Complete HP 3458A U132 Calibration Constant Directory (CAL? 1,1 .. CAL? 253,1) — Focus Unit: {slot_label}"
                ))
                .size(12.5)
                .strong()
                .color(pal.text_primary),
            );
            ui.separator();
            ui.label(RichText::new("Filter:").size(12.0).color(pal.text_secondary));
            ui.add(
                egui::TextEdit::singleline(&mut app.cal72_const_search_filter)
                    .hint_text("Index (1..253), name, ACAL DCV/OHMS/AC, SCAL...")
                    .desired_width(240.0),
            );
            if !app.cal72_const_search_filter.is_empty() && ui.small_button("Clear").clicked() {
                app.cal72_const_search_filter.clear();
            }
            ui.checkbox(&mut app.cal72_const_populated_only, "Recorded only");
        });
        ui.add_space(4.0);

        let q = app.cal72_const_search_filter.trim().to_ascii_lowercase();
        struct RowData {
            idx: u16,
            canon_key: String,
            name: &'static str,
            group: &'static str,
            cnt: usize,
            base: Option<f64>,
            latest: Option<f64>,
            delta_ppm: Option<f64>,
        }
        let mut rows = Vec::with_capacity(253);
        for idx in 1..=253u16 {
            let canon_key = canonical_constant_key_for_index(idx);
            let name = hp3458a_constant_official_name(idx).unwrap_or("Reserved");
            let group = hp3458a_constant_source_group(idx);
            let mut cnt = 0usize;
            let mut base = None;
            let mut latest = None;
            let epoch_start = slot.effective_epoch_idx();
            for s in &slot.samples[epoch_start..] {
                if let Some(v) = s.constant_value(&canon_key) {
                    cnt += 1;
                    if base.is_none() {
                        base = Some(v);
                    }
                    latest = Some(v);
                }
            }
            if app.cal72_const_populated_only && cnt == 0 {
                continue;
            }
            if !q.is_empty() {
                let idx_s = idx.to_string();
                let hpl_s = format!("cal? {idx}");
                if !idx_s.contains(&q)
                    && !hpl_s.contains(&q)
                    && !canon_key.to_ascii_lowercase().contains(&q)
                    && !name.to_ascii_lowercase().contains(&q)
                    && !group.to_ascii_lowercase().contains(&q)
                {
                    continue;
                }
            }
            let delta_ppm = match (base, latest) {
                (Some(b), Some(l))
                    if b.abs() > 1e-6
                        && !(58..=60).contains(&idx)
                        && !(175..=177).contains(&idx) =>
                {
                    Some(((l - b) / b) * 1e6)
                }
                _ => None,
            };
            rows.push(RowData {
                idx,
                canon_key,
                name,
                group,
                cnt,
                base,
                latest,
                delta_ppm,
            });
        }

        let mut select_monitor_key: Option<String> = None;
        let mut analyze_key: Option<String> = None;

        crate::theme::show_bidirectional_table(
            ui,
            "cal72_all_253_constants_hscroll",
            36.0,
            80.0,
            Some(280.0),
            |ui, tbl_h| {
                TableBuilder::new(ui)
                    .id_salt("cal72_all_253_constants_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(tbl_h)
                    .column(Column::initial(48.0))
                    .column(Column::initial(96.0))
                    .column(Column::initial(195.0))
                    .column(Column::initial(105.0))
                    .column(Column::initial(118.0))
                    .column(Column::initial(118.0))
                    .column(Column::initial(94.0))
                    .column(Column::initial(64.0))
                    .column(Column::remainder().at_least(130.0))
                    .header(24.0, |mut h| {
                        for col in [
                            "#",
                            "HPL Query",
                            "Official Constant Name",
                            "Updated By",
                            "Baseline",
                            "Latest",
                            "Net Δ (ppm)",
                            "Samples",
                            "Action",
                        ] {
                            h.col(|ui| {
                                ui.label(
                                    RichText::new(col)
                                        .size(12.0)
                                        .strong()
                                        .color(pal.text_secondary),
                                );
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(22.0, rows.len(), |mut row| {
                            let r = &rows[row.index()];
                            let is_active = app.cal72_monitor_constant_key == r.canon_key;
                            row.col(|ui| {
                                ui.monospace(format!("{:>3}", r.idx));
                            });
                            row.col(|ui| {
                                let txt = format!("CAL? {},1", r.idx);
                                if is_active {
                                    ui.label(
                                        RichText::new(txt).monospace().strong().color(pal.accent),
                                    );
                                } else {
                                    ui.monospace(txt);
                                }
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(r.name).size(12.0).color(pal.text_primary));
                            });
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(r.group).size(12.0).color(pal.text_secondary),
                                );
                            });
                            row.col(|ui| {
                                ui.monospace(
                                    r.base
                                        .map(|v| format!("{v:.8e}"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            row.col(|ui| {
                                ui.monospace(
                                    r.latest
                                        .map(|v| format!("{v:.8e}"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            row.col(|ui| {
                                ui.monospace(
                                    r.delta_ppm
                                        .map(|d| format!("{d:+.3}"))
                                        .unwrap_or_else(|| "—".into()),
                                );
                            });
                            row.col(|ui| {
                                ui.monospace(r.cnt.to_string());
                            });
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    if ui.small_button("Plot").clicked() {
                                        select_monitor_key = Some(r.canon_key.clone());
                                    }
                                    if ui.small_button("Analyze ->").clicked() {
                                        analyze_key = Some(r.canon_key.clone());
                                    }
                                });
                            });
                        });
                    });
            },
        );

        if let Some(k) = select_monitor_key {
            app.cal72_monitor_constant_key = k;
            app.reset_plot_zoom();
        }
        if let Some(k) = analyze_key {
            app.cal72_monitor_constant_key = k.clone();
            app.cal72_analyzer_spec.constant_key = k;
            app.cal72_analyzer_subtab = 0;
            app.reset_plot_zoom();
            app.open_deep_analyzer(slot_idx);
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct RecentReadingRow {
    pub slot_idx: usize,
    pub seq_no: usize,
    pub meter_name: String,
    pub timestamp_utc: chrono::DateTime<chrono::Utc>,
    pub elapsed_hours: f64,
    pub event_kind: String,
    pub const_val: Option<f64>,
    pub baseline_c0: Option<f64>,
    pub temp_c: f64,
    pub err_codes: String,
    pub env_temp_c: Option<f64>,
    pub env_rh_pct: Option<f64>,
    pub env_pressure_hpa: Option<f64>,
}

#[inline]
pub(crate) fn recent_reading_id(slot_idx: usize, seq_no: usize) -> u64 {
    ((slot_idx as u64) << 32) | (seq_no as u64)
}

pub(crate) fn build_recent_reading_cell(
    row: &RecentReadingRow,
    c: usize,
    use_days: bool,
    sci_fmt: bool,
    unit_suffix: &str,
) -> Cell {
    match c {
        0 => Cell::text(row.timestamp_utc.format("%Y-%m-%d %H:%M:%S").to_string()),
        1 => {
            if use_days {
                Cell::number(
                    format!("{:.3} d", row.elapsed_hours / 24.0),
                    row.elapsed_hours / 24.0,
                    "d",
                )
            } else {
                Cell::number(
                    format!("{:.2} h", row.elapsed_hours),
                    row.elapsed_hours,
                    "h",
                )
            }
        }
        2 => Cell::text(format!("{} #{}", row.meter_name, row.seq_no)),
        3 => Cell::text(&row.event_kind),
        4 => {
            if let Some(cv) = row.const_val {
                let val_s = if sci_fmt {
                    format!("{cv:+.8E}{unit_suffix}")
                } else {
                    format_abs_value_with_unit(cv, unit_suffix)
                };
                Cell::number(val_s, cv, unit_suffix.trim())
            } else {
                Cell::empty("—")
            }
        }
        5 => {
            if let (Some(cv), Some(base)) = (row.const_val, row.baseline_c0) {
                let d_ppm = ((cv - base) / base) * 1e6;
                Cell::number(format!("{d_ppm:+.3} ppm"), d_ppm, "ppm")
            } else {
                Cell::empty("—")
            }
        }
        6 => Cell::number(format!("{:.2} °C", row.temp_c), row.temp_c, "°C"),
        7 => {
            let thp = match (row.env_temp_c, row.env_rh_pct, row.env_pressure_hpa) {
                (Some(t), Some(rh), Some(p)) => {
                    format!(" • {t:.2}°C {rh:.1}% {p:.1}hPa")
                }
                (Some(t), Some(rh), None) => {
                    format!(" • {t:.2}°C {rh:.1}%")
                }
                (Some(t), None, _) => format!(" • {t:.2}°C"),
                _ => String::new(),
            };
            let disp = if row.err_codes.is_empty() {
                format!("OK{thp}")
            } else {
                format!("ERR {}{thp}", row.err_codes)
            };
            Cell::compound(
                disp,
                vec![
                    ("Temp (°C)", row.env_temp_c),
                    ("RH (%)", row.env_rh_pct),
                    ("Pressure (hPa)", row.env_pressure_hpa),
                ],
            )
        }
        _ => Cell::empty(""),
    }
}

pub(crate) fn build_summary_matrix_cell(label: &str, a: &Cal72SlotAnalysis, c: usize) -> Cell {
    match c {
        0 => Cell::text(label),
        1 => Cell::text(a.verdict.badge_text()),
        2 => Cell::compound(
            format!("{:.1}d ({})", a.elapsed_days, a.sample_count),
            vec![
                ("Elapsed (d)", Some(a.elapsed_days)),
                ("Samples", Some(a.sample_count as f64)),
            ],
        ),
        3 => match a.latest_cal72 {
            Some(v) => Cell::number(format!("{v:.8}"), v, "V"),
            None => Cell::empty("—"),
        },
        4 => match a.net_delta_ppm {
            Some(v) => Cell::number(format!("{v:+.3} ppm"), v, "ppm"),
            None => Cell::empty("—"),
        },
        5 => match a.sn18a_endpoint_ppm_per_day {
            Some(v) => Cell::number(format!("{v:+.3}/d"), v, "ppm/day"),
            None => Cell::empty("—"),
        },
        6 => match a.temp_decoupled_ppm_per_day {
            Some(alpha) => {
                let txt = match a.alpha_ci95_ppm_per_day {
                    Some(ci) => format!("{alpha:+.3}±{ci:.2}"),
                    None => format!("{alpha:+.3}/d"),
                };
                Cell::compound(
                    txt,
                    vec![
                        ("Alpha (ppm/day)", Some(alpha)),
                        ("CI95 (ppm/day)", a.alpha_ci95_ppm_per_day),
                    ],
                )
            }
            None => Cell::empty("—"),
        },
        7 => match a.tempco_ppm_per_c {
            Some(tc) => {
                let r2 = a.bivariate_r2.unwrap_or(0.0);
                Cell::compound(
                    format!("{tc:+.2}/°C ({r2:.2})"),
                    vec![("Tempco (ppm/°C)", Some(tc)), ("R²", a.bivariate_r2)],
                )
            }
            None => Cell::empty("—"),
        },
        8 => match a.modal_temp_c {
            Some(t) => Cell::number(format!("{t:.1} °C"), t, "°C"),
            None => Cell::empty("—"),
        },
        9 => match a.mean_rms_noise_ppm {
            Some(n) => Cell::number(format!("{n:.3} ppm"), n, "ppm"),
            None => Cell::empty("—"),
        },
        10 => {
            let lin = a
                .latest_aperture_offset_ppm
                .map(|v| format!("{v:+.2} ppm"))
                .unwrap_or_else(|| "—".into());
            let disp = if a.hardware_fault_count > 0 {
                format!("{lin} • {} A3 ERR!", a.hardware_fault_count)
            } else if a.nvram_warning_count > 0 {
                format!("{lin} • {} NVRAM!", a.nvram_warning_count)
            } else if a.non_a3_warning_count > 0 {
                format!("{lin} • {} WARN", a.non_a3_warning_count)
            } else {
                format!("{lin} • 0 err")
            };
            Cell::compound(
                disp,
                vec![
                    ("Aperture Offset (ppm)", a.latest_aperture_offset_ppm),
                    ("A3 Hardware Faults", Some(a.hardware_fault_count as f64)),
                    ("A5 NVRAM Warnings", Some(a.nvram_warning_count as f64)),
                    ("Non-A3 Warnings", Some(a.non_a3_warning_count as f64)),
                ],
            )
        }
        11 => Cell::text("Analyze ->"),
        _ => Cell::empty(""),
    }
}

/// Returns marker coordinates for stability/analyzer plots so circle markers remain visible
/// regardless of series length. When `pts.len() <= max_markers`, every sample gets a marker;
/// for longer series, markers are stride-sampled while always preserving the first and last point.
pub(crate) fn sample_marker_points(pts: &[[f64; 2]], max_markers: usize) -> Vec<[f64; 2]> {
    let cap = max_markers.max(2);
    if pts.len() <= cap {
        return pts.to_vec();
    }
    let stride = (pts.len() / cap).max(1);
    let mut out: Vec<[f64; 2]> = pts.iter().step_by(stride).copied().collect();
    if let Some(&last) = pts.last() {
        if out.last().copied() != Some(last) {
            out.push(last);
        }
    }
    out
}

/// Computes one shared X-axis `(fallback_x, span_secs)` across all visible Small Multiples slots
/// so every unit card sharing `time_link` passes identical X bounds to `egui_plot::link_axis`
/// and `apply_time_axis_plot_zoom_and_bounds`, preventing per-frame X-axis jumping on repaint.
///
/// `empty_timestamp_anchor_unix` must be a stable cached UTC Unix timestamp used only when
/// `time_mode` is `Timestamp` and no visible slot has any valid samples yet.
pub(crate) fn compute_small_multiples_shared_x_bounds(
    slots: &[Cal72SlotUiState],
    constant_key: &str,
    time_mode: pandora_core::GraphTimeAxisMode,
    empty_timestamp_anchor_unix: f64,
) -> ((f64, f64), f64) {
    let mut x_min = f64::INFINITY;
    let mut x_max = f64::NEG_INFINITY;
    for slot in slots {
        if !slot.visible_on_plot {
            continue;
        }
        if !slot.enabled && slot.samples.is_empty() {
            continue;
        }
        for s in slot.epoch_samples() {
            if s.is_fault() || s.constant_value(constant_key).is_none() {
                continue;
            }
            let x = if time_mode.is_timestamp() {
                pandora_core::datetime_to_unix_secs(s.timestamp_utc)
            } else {
                (s.elapsed_hours * 3_600.0).max(0.0)
            };
            if x.is_finite() {
                x_min = x_min.min(x);
                x_max = x_max.max(x);
            }
        }
    }

    if !x_min.is_finite() || !x_max.is_finite() {
        return if time_mode.is_timestamp() {
            let anchor = if empty_timestamp_anchor_unix.is_finite() {
                empty_timestamp_anchor_unix
            } else {
                0.0
            };
            ((anchor, anchor + 3_600.0), 3_600.0)
        } else {
            ((0.0, 3_600.0), 3_600.0)
        };
    }

    let span_secs = (x_max - x_min).max(60.0);
    let x_pad = (span_secs * 0.02).max(1.0);
    let fallback_x = if time_mode.is_elapsed() {
        (0.0, (x_max + x_pad).max(60.0))
    } else {
        (x_min - x_pad * 0.5, x_max + x_pad)
    };
    (fallback_x, span_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_recent_reading_stable_id_preservation_on_arrival() {
        let id_slot0_samp1 = recent_reading_id(0, 1);
        let id_slot0_samp2 = recent_reading_id(0, 2);
        let id_slot1_samp1 = recent_reading_id(1, 1);

        assert_ne!(id_slot0_samp1, id_slot0_samp2);
        assert_ne!(id_slot0_samp1, id_slot1_samp1);

        // Arriving new samples do not alter existing sample IDs
        assert_eq!(id_slot0_samp1, recent_reading_id(0, 1));
        assert_eq!(id_slot0_samp2, recent_reading_id(0, 2));
    }

    #[test]
    fn test_recent_reading_cell_builder_thp_and_units() {
        let row = RecentReadingRow {
            slot_idx: 0,
            seq_no: 42,
            meter_name: "HP3458A-REF1".to_string(),
            timestamp_utc: chrono::Utc::now(),
            elapsed_hours: 48.0,
            event_kind: "CAL72_POLL".to_string(),
            const_val: Some(10.000_024),
            baseline_c0: Some(10.000_000),
            temp_c: 34.5,
            err_codes: String::new(),
            env_temp_c: Some(23.12),
            env_rh_pct: Some(45.2),
            env_pressure_hpa: Some(1013.25),
        };

        for c in 0..8 {
            let _ = build_recent_reading_cell(&row, c, false, false, " V");
            let _ = build_recent_reading_cell(&row, c, true, true, " V");
        }
    }

    #[test]
    fn test_summary_matrix_cell_builder_compounds() {
        let mut a = analyze_slot_with_limit("S1", &[], 0.1);

        a.elapsed_days = 12.5;
        a.sample_count = 120;
        a.latest_cal72 = Some(7.150_123_45);
        a.net_delta_ppm = Some(0.125);
        a.sn18a_endpoint_ppm_per_day = Some(-0.012);
        a.temp_decoupled_ppm_per_day = Some(0.008);
        a.alpha_ci95_ppm_per_day = Some(0.002);
        a.tempco_ppm_per_c = Some(-0.04);
        a.bivariate_r2 = Some(0.92);
        a.modal_temp_c = Some(35.2);
        a.mean_rms_noise_ppm = Some(0.015);
        a.latest_aperture_offset_ppm = Some(0.01);
        a.hardware_fault_count = 0;

        for c in 0..12 {
            let _ = build_summary_matrix_cell("Slot 1", &a, c);
        }
    }

    fn make_test_sample(
        t: chrono::DateTime<chrono::Utc>,
        elapsed_h: f64,
        cal72: f64,
        temp_c: f64,
        event_kind: &str,
    ) -> pandora_core::Cal72Sample {
        pandora_core::Cal72Sample {
            timestamp_utc: t,
            elapsed_hours: elapsed_h,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: event_kind.into(),
            temp_c,
            temp_imputed: !temp_c.is_finite(),
            cal72,
            cal72_ppm: if cal72.is_finite() { 0.0 } else { f64::NAN },
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: None,
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: std::collections::BTreeMap::new(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        }
    }

    fn make_test_slot(
        slot_id: &str,
        label: &str,
        samples: Vec<pandora_core::Cal72Sample>,
        epoch_origin_idx: Option<usize>,
    ) -> Cal72SlotUiState {
        let analysis = analyze_slot_with_limit(slot_id, &samples, 0.055);
        let mut s = Cal72SlotUiState {
            slot_id: slot_id.into(),
            label: label.into(),
            enabled: true,
            visible_on_plot: true,
            ep_form: EndpointFormState::default_meter(true),
            csv_path: None,
            samples,
            analysis,
            confirm_reset_armed: false,
            blank_display: false,
            keep_display_name: false,
            display_state: None,
            display_pending: false,
            epoch_origin_idx,
            epoch_origin_utc: None,
            cached_available_constants: Vec::new(),
            cached_epoch_samples: Vec::new(),
            last_fault: None,
        };
        s.refresh_sample_caches();
        s
    }

    #[test]
    fn resolve_context_target_skips_fault_rows_and_aligns_slot_origin() {
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-20T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let s_valid0 = make_test_sample(t0, 0.0, 1.000_000, 35.0, "ACAL_DCV");
        let s_fault1 = make_test_sample(
            t0 + chrono::Duration::hours(6),
            6.0,
            f64::NAN,
            f64::NAN,
            "FAULT",
        );
        let s_valid2 = make_test_sample(
            t0 + chrono::Duration::hours(12),
            12.0,
            1.000_001,
            35.2,
            "ACAL_DCV",
        );
        let slot1 = make_test_slot(
            "slot_1",
            "3458A #1",
            vec![s_valid0.clone(), s_fault1.clone(), s_valid2.clone()],
            None,
        );
        let slot2 = make_test_slot(
            "slot_2",
            "3458A #2",
            vec![s_valid0, s_fault1.clone(), s_valid2.clone()],
            Some(1), // Points at legacy FAULT row; must advance to index 2!
        );

        // slot2's effective_epoch_idx advances past the FAULT row to index 2
        assert_eq!(slot2.effective_epoch_idx(), 2);
        let expected_valid2_unix = pandora_core::datetime_to_unix_secs(s_valid2.timestamp_utc);
        assert!(
            (slot_origin_unix_for(slot2.epoch_samples()).unwrap() - expected_valid2_unix).abs()
                < 1e-6
        );

        // Right-click snapping right on the FAULT row's timestamp must skip FAULT and select valid sample
        let snap = SnappedDatapoint {
            series_name: "3458A #1 Raw".into(),
            x: pandora_core::datetime_to_unix_secs(s_fault1.timestamp_utc),
            y: 0.0,
            color: Color32::WHITE,
            dist_px: 0.0,
        };
        let target = resolve_cal72_context_target(
            &[slot1.clone(), slot2.clone()],
            &snap,
            pandora_core::GraphTimeAxisMode::Timestamp,
            false,
            None,
        )
        .expect("must resolve a valid sample");
        assert!(
            !slot1.samples[target.sample_idx].is_fault(),
            "SetEpochOrigin target must never land on a FAULT row"
        );

        // Hover origin in Timestamp mode resolves each slot's own Epoch origin
        let slots = vec![slot1, slot2];
        let global_orig = pandora_core::datetime_to_unix_secs(t0);
        let orig1 = resolve_hovered_slot_origin_unix(&slots, "3458A #1 Raw", global_orig);
        let orig2 = resolve_hovered_slot_origin_unix(&slots, "3458A #2 Raw", global_orig);
        assert!((orig1 - global_orig).abs() < 1e-6);
        assert!((orig2 - expected_valid2_unix).abs() < 1e-6);

        // SN18A cone anchors to the single custom-epoch slot (slot2) in Timestamp mode
        let cone_orig = resolve_sn18a_cone_origin_unix(&slots, 0, global_orig);
        assert!((cone_orig - expected_valid2_unix).abs() < 1e-6);
    }

    #[test]
    fn cal72_sample_marker_points_preserves_markers_above_120_points() {
        // 125-point series (above the former 120-point cutoff) keeps all 125 circle markers
        let pts_125: Vec<[f64; 2]> = (0..125).map(|i| [i as f64, (i as f64) * 0.1]).collect();
        let m_125 = sample_marker_points(&pts_125, 200);
        assert_eq!(m_125.len(), 125);
        assert_eq!(m_125.first(), pts_125.first());
        assert_eq!(m_125.last(), pts_125.last());

        // Large 1000-point series still draws stride-sampled markers including both endpoints
        let pts_1000: Vec<[f64; 2]> = (0..1000).map(|i| [i as f64, (i as f64) * 0.01]).collect();
        let m_1000 = sample_marker_points(&pts_1000, 200);
        assert!(!m_1000.is_empty() && m_1000.len() <= 201);
        assert_eq!(m_1000.first(), pts_1000.first());
        assert_eq!(m_1000.last(), pts_1000.last());
    }

    #[test]
    fn small_multiples_shared_x_bounds_unifies_staggered_and_empty_slots() {
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-20T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let anchor_unix = pandora_core::datetime_to_unix_secs(t0) + 123_456.0;

        // All-empty (and FAULT-only) visible slots must return deterministic bounds without Utc::now() drift
        let empty_slot = make_test_slot("slot_empty", "3458A #Empty", vec![], None);
        let fault_only_slot = make_test_slot(
            "slot_fault",
            "3458A #Fault",
            vec![make_test_sample(t0, 0.0, f64::NAN, f64::NAN, "FAULT")],
            None,
        );
        let (el_empty_x, el_empty_span) = compute_small_multiples_shared_x_bounds(
            &[empty_slot.clone(), fault_only_slot.clone()],
            "CAL72",
            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch,
            anchor_unix,
        );
        assert_eq!(el_empty_x, (0.0, 3_600.0));
        assert_eq!(el_empty_span, 3_600.0);

        let (ts_empty_x, ts_empty_span) = compute_small_multiples_shared_x_bounds(
            &[empty_slot.clone(), fault_only_slot.clone()],
            "CAL72",
            pandora_core::GraphTimeAxisMode::Timestamp,
            anchor_unix,
        );
        assert_eq!(ts_empty_x, (anchor_unix, anchor_unix + 3_600.0));
        assert_eq!(ts_empty_span, 3_600.0);

        // Staggered visible slots + empty enabled slot + wider hidden slot
        let slot1 = make_test_slot(
            "slot_1",
            "3458A #1",
            vec![
                make_test_sample(t0, 0.0, 1.000_000, 35.0, "ACAL_DCV"),
                make_test_sample(
                    t0 + chrono::Duration::hours(10),
                    10.0,
                    1.000_001,
                    35.1,
                    "ACAL_DCV",
                ),
            ],
            None,
        );
        let slot2 = make_test_slot(
            "slot_2",
            "3458A #2",
            vec![
                make_test_sample(
                    t0 + chrono::Duration::hours(4),
                    0.0,
                    1.000_000,
                    35.0,
                    "ACAL_DCV",
                ),
                make_test_sample(
                    t0 + chrono::Duration::hours(24),
                    20.0,
                    1.000_002,
                    35.2,
                    "ACAL_DCV",
                ),
            ],
            None,
        );
        let mut hidden_slot = make_test_slot(
            "slot_hidden",
            "3458A #Hidden",
            vec![
                make_test_sample(
                    t0 - chrono::Duration::hours(48),
                    0.0,
                    1.000_000,
                    35.0,
                    "ACAL_DCV",
                ),
                make_test_sample(
                    t0 + chrono::Duration::hours(100),
                    148.0,
                    1.000_005,
                    35.0,
                    "ACAL_DCV",
                ),
            ],
            None,
        );
        hidden_slot.visible_on_plot = false;

        let slots = vec![slot1, slot2, empty_slot, hidden_slot];

        // Timestamp mode: spans slot1 start (t0) through slot2 end (t0 + 24h), ignoring empty & hidden slots
        let (ts_x, ts_span) = compute_small_multiples_shared_x_bounds(
            &slots,
            "CAL72",
            pandora_core::GraphTimeAxisMode::Timestamp,
            anchor_unix,
        );
        let expected_t_min = pandora_core::datetime_to_unix_secs(t0);
        let expected_t_max = pandora_core::datetime_to_unix_secs(t0 + chrono::Duration::hours(24));
        let expected_ts_span = 24.0 * 3_600.0;
        let expected_ts_pad = expected_ts_span * 0.02;
        assert!((ts_span - expected_ts_span).abs() < 1e-6);
        assert!((ts_x.0 - (expected_t_min - expected_ts_pad * 0.5)).abs() < 1e-6);
        assert!((ts_x.1 - (expected_t_max + expected_ts_pad)).abs() < 1e-6);

        // Elapsed mode: spans 0..20h (+2% pad), ignoring hidden slot's 148h
        let (el_x, el_span) = compute_small_multiples_shared_x_bounds(
            &slots,
            "CAL72",
            pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch,
            anchor_unix,
        );
        let expected_el_span = 20.0 * 3_600.0;
        let expected_el_pad = expected_el_span * 0.02;
        assert!((el_span - expected_el_span).abs() < 1e-6);
        assert_eq!(el_x.0, 0.0);
        assert!((el_x.1 - (expected_el_span + expected_el_pad)).abs() < 1e-6);
    }

    #[test]
    fn small_multiples_linked_plots_have_zero_bound_oscillation_on_cursor_move() {
        let ctx = egui::Context::default();
        let t0 = chrono::DateTime::parse_from_rfc3339("2026-12-20T00:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        let slot1 = make_test_slot(
            "slot_1",
            "3458A #1",
            vec![
                make_test_sample(t0, 0.0, 1.000_000, 35.0, "ACAL_DCV"),
                make_test_sample(
                    t0 + chrono::Duration::hours(6),
                    6.0,
                    1.000_001,
                    35.1,
                    "ACAL_DCV",
                ),
            ],
            None,
        );
        let slot2 = make_test_slot(
            "slot_2",
            "3458A #2",
            vec![
                make_test_sample(
                    t0 + chrono::Duration::hours(2),
                    0.0,
                    1.000_000,
                    35.0,
                    "ACAL_DCV",
                ),
                make_test_sample(
                    t0 + chrono::Duration::hours(18),
                    16.0,
                    1.000_003,
                    35.3,
                    "ACAL_DCV",
                ),
            ],
            None,
        );
        let empty_slot = make_test_slot("slot_3", "3458A #3", vec![], None);
        let slots = vec![slot1, slot2, empty_slot];
        let time_mode = pandora_core::GraphTimeAxisMode::Timestamp;
        let nonce: u64 = 7;
        let time_link = egui::Id::new(("cal72_per_unit_linked_x", nonce));
        let anchor_unix = pandora_core::datetime_to_unix_secs(t0);
        let (shared_fallback_x, shared_span_secs) =
            compute_small_multiples_shared_x_bounds(&slots, "CAL72", time_mode, anchor_unix);

        let run_frame = |pointer_pos: egui::Pos2| -> Vec<([f64; 2], [f64; 2])> {
            let mut recorded = Vec::new();
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 720.0),
                )),
                events: vec![egui::Event::PointerMoved(pointer_pos)],
                ..Default::default()
            };
            let _ = ctx.run(raw, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let pids = [
                        "cal72_unit_card_plot_0",
                        "cal72_unit_card_plot_1",
                        "cal72_unit_card_plot_2",
                    ];
                    let y_ranges = [(-0.5, 1.5), (-1.0, 3.5), (-0.1, 0.1)];
                    for (idx, &pid) in pids.iter().enumerate() {
                        set_plot_x_link_group(ui.ctx(), pid, time_link);
                        let resp = configure_time_axis_plot(
                            interactive_plot(pid, nonce)
                                .height(180.0)
                                .link_axis(time_link, [true, false]),
                            time_mode,
                            shared_span_secs,
                            None,
                        )
                        .show(ui, |plot_ui| {
                            apply_time_axis_plot_zoom_and_bounds(
                                plot_ui,
                                pid,
                                nonce,
                                time_mode,
                                shared_fallback_x,
                                y_ranges[idx],
                                None,
                                None,
                            );
                            let b = plot_ui.plot_bounds();
                            (b.min(), b.max())
                        });
                        recorded.push(resp.inner);
                    }
                });
            });
            recorded
        };

        // Warmup frame + 4 cursor-move frames across different cards (unzoomed)
        let _ = run_frame(egui::pos2(200.0, 80.0));
        let baseline = run_frame(egui::pos2(250.0, 100.0));
        for pos in [
            egui::pos2(450.0, 120.0),
            egui::pos2(300.0, 300.0),
            egui::pos2(600.0, 480.0),
            egui::pos2(180.0, 90.0),
        ] {
            let cur = run_frame(pos);
            assert_eq!(
                cur.len(),
                baseline.len(),
                "expected all 3 Small Multiples cards to render"
            );
            for (idx, ((b_min, b_max), (c_min, c_max))) in
                baseline.iter().zip(cur.iter()).enumerate()
            {
                assert!(
                    (c_min[0] - b_min[0]).abs() < 1e-6 && (c_max[0] - b_max[0]).abs() < 1e-6,
                    "Card {idx} X bounds oscillated on cursor move: baseline={b_min:?}..{b_max:?}, cur={c_min:?}..{c_max:?}"
                );
                assert!(
                    (c_min[1] - b_min[1]).abs() < 1e-6 && (c_max[1] - b_max[1]).abs() < 1e-6,
                    "Card {idx} Y bounds oscillated on cursor move: baseline={b_min:?}..{b_max:?}, cur={c_min:?}..{c_max:?}"
                );
            }
        }

        // Simulate user X-zoom + Y-zoom on Card 0 and verify zero oscillation on subsequent cursor moves
        let zoomed_x = (shared_fallback_x.0 + 3_600.0, shared_fallback_x.1 - 3_600.0);
        ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new(("plot_user_zoom_x", time_link, nonce)), true);
            d.insert_temp(
                egui::Id::new(("plot_linked_x_bounds", time_link, nonce)),
                zoomed_x,
            );
            d.insert_temp(
                egui::Id::new(("plot_user_zoom_y", "cal72_unit_card_plot_0", nonce)),
                true,
            );
        });
        let _ = run_frame(egui::pos2(240.0, 95.0));
        let zoomed_baseline = run_frame(egui::pos2(360.0, 110.0));
        for pos in [
            egui::pos2(520.0, 280.0),
            egui::pos2(280.0, 460.0),
            egui::pos2(410.0, 140.0),
        ] {
            let cur = run_frame(pos);
            for (idx, ((b_min, b_max), (c_min, c_max))) in
                zoomed_baseline.iter().zip(cur.iter()).enumerate()
            {
                assert!(
                    (c_min[0] - b_min[0]).abs() < 1e-6 && (c_max[0] - b_max[0]).abs() < 1e-6,
                    "Card {idx} zoomed X bounds oscillated on cursor move: baseline={b_min:?}..{b_max:?}, cur={c_min:?}..{c_max:?}"
                );
                assert!(
                    (c_min[1] - b_min[1]).abs() < 1e-6 && (c_max[1] - b_max[1]).abs() < 1e-6,
                    "Card {idx} zoomed Y bounds oscillated on cursor move: baseline={b_min:?}..{b_max:?}, cur={c_min:?}..{c_max:?}"
                );
            }
        }
    }
}
