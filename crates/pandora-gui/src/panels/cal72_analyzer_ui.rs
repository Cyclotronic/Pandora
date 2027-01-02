//! Per-Unit HP/Agilent/Keysight 3458A Deep Stability & `U180` Analyzer UI (`3458aStudy`).
//! Implements the `2x2` Performance Metrics layout (`1x4` vertical stack below `1000 px` height):
//! - Selectable calibration constant (`CAL? 72`, `CAL? 73`, `CAL? 71`, `CAL? 78` 10 kΩ, `CAL? 2,1`, `CAL? 1,1`, etc.),
//! - Automatic `LTZ1000` (`CAL? 2,1`) / `40 kΩ` (`CAL? 1,1`) external-calibration step rescaling,
//! - Independent X & Y interactive zoom (`Wheel` Y-only, `Shift+Wheel` X-only, `Ctrl+Wheel` 2D, right-drag box zoom, and explicit X/Y presets),
//! - External vector legends outside active plot canvases, with meter name & ID in every chart title,
//! - Tab 1: `Performance metrics` (`[0,0]` Stability w/ Raw ○, Temp+LTZ Corrected ▲, LTZ1000 ◆;
//!   `[0,1]` `<Const> ppms vs TEMP? (°C)` Tempco Scatter; `[1,0]` `TEMP? (°C)` Purple `×` Time Series;
//!   `[1,1]` `LTZ1000 & 40 kΩ Reference Drift` / `Allan σy(τ)` / `OLS Residuals`),
//! - Tab 2: Same-`TEMP?` Iso-Thermal Strata Tables, Thermal Hysteresis Loop & Occupancy Histogram,
//! - Tab 3: Forward Drift Forecast Cones & Metrology Spec Budgets,
//! - Tab 4: Full Log-Log Allan Deviation, Persistent Step-Jump Detector & Expert Metrology Notes.

use crate::app::{Cal5700App, DriftLabSubView};
use crate::panels::cal72_monitor::{
    apply_graph_point_action, constant_unit_suffix, format_abs_value_with_unit, format_abs_y_tick,
    load_y_mode_state, resolve_cal72_context_target, save_y_mode_state, Cal72MonitorPanel,
};
use crate::theme::{
    apply_plot_zoom_and_preset_bounds, apply_time_axis_plot_zoom_and_bounds,
    begin_plot_safe_scroll_area, bounded_dynamic_y_axis_formatter, bounded_dynamic_y_grid_spacer,
    card_frame, configure_time_axis_plot, decimate_minmax_pts, draw_external_legend, draw_pill,
    draw_plot_reset_zoom_button, handle_graph_point_context_menu, interactive_plot,
    mark_scroll_content_origin, remaining_viewport_height, set_plot_x_link_group,
    show_snapped_hover_tooltip, snap_plot_cursor, time_gradient_color, with_subtle_plot_grid,
    GraphPointContextAction, LegendGlyph, Palette, SnapSeries,
};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{
    Bar, BarChart, GridMark, HLine, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon,
    VLine,
};
use pandora_core::{
    analyze_slot_deep, canonical_constant_key_for_index, constant_short_title,
    hp3458a_constant_official_name, hp3458a_constant_source_group, AnalysisWindowMode,
    DeepSlotAnalysis, EngineCommand, ExternalLogFormat,
};
use std::ops::RangeInclusive;
use std::path::PathBuf;

pub struct Cal72AnalyzerPanel;

type PresetBoundsPair = (Option<(f64, f64)>, Option<(f64, f64)>);

fn format_log10_tau_hours(mark: GridMark, _range: &RangeInclusive<f64>) -> String {
    if !mark.value.is_finite() || !(-12.0..=12.0).contains(&mark.value) {
        return String::new();
    }
    let h = 10.0_f64.powf(mark.value);
    if !h.is_finite() {
        return String::new();
    }
    if h < 1.0 {
        format!("{:.0}m", h * 60.0)
    } else if h < 24.0 {
        if (h - h.round()).abs() < 0.08 {
            format!("{:.0}h", h)
        } else {
            format!("{:.1}h", h)
        }
    } else {
        let d = h / 24.0;
        if (d - d.round()).abs() < 0.08 {
            format!("{:.0}d", d)
        } else {
            format!("{:.1}d", d)
        }
    }
}

fn format_log10_ppm(mark: GridMark, _range: &RangeInclusive<f64>) -> String {
    if !mark.value.is_finite() || !(-12.0..=12.0).contains(&mark.value) {
        return String::new();
    }
    let v = 10.0_f64.powf(mark.value);
    if !v.is_finite() {
        return String::new();
    }
    if v >= 1.0 {
        format!("{v:.2}")
    } else if v >= 0.01 {
        format!("{v:.3}")
    } else {
        format!("{v:.4}")
    }
}

impl Cal72AnalyzerPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette, slot_idx: usize) {
        if slot_idx >= app.cal72_slots.len() {
            app.drift_subview = DriftLabSubView::StackedMonitor;
            return;
        }

        app.cal72_analyzer_spec.drift_limit_ppm_per_day = app.cal72_drift_limit_ppm_day;
        let deep = app.get_or_compute_deep_analysis(slot_idx);

        begin_plot_safe_scroll_area(ui).show(ui, |ui| {
            mark_scroll_content_origin(ui);
            Self::show_analyzer_header_card(app, ui, pal, slot_idx, &deep);
            ui.add_space(4.0);

            ui.horizontal_wrapped(|ui| {
                let names = if ui.available_width() < 1100.0 {
                    [
                        "Performance",
                        "Same-TEMP?",
                        "Forecast & Spec",
                        "Allan & Steps",
                        "All 253 CAL?",
                    ]
                } else {
                    [
                        "Performance metrics",
                        "Same-TEMP? Strata & Hysteresis",
                        "Forecast Cone & Spec Budgets",
                        "Log-Log Allan & Step Jumps",
                        "All 253 Constants (CAL? 1..253)",
                    ]
                };
                for (idx, name) in names.into_iter().enumerate() {
                    ui.selectable_value(&mut app.cal72_analyzer_subtab, idx, name);
                }
                ui.separator();
                for (key, name, hint) in [
                    (
                        "deep_show_options",
                        "Options",
                        "Constant, baseline, overlay and same-TEMP? options",
                    ),
                    ("deep_show_scale", "Y scale", "Y mode and axis scale"),
                ] {
                    let id = egui::Id::new(key);
                    let mut open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
                    if ui
                        .toggle_value(&mut open, name)
                        .on_hover_text(hint)
                        .changed()
                    {
                        ui.ctx().data_mut(|d| d.insert_temp(id, open));
                    }
                }
            });
            ui.add_space(3.0);

            Self::show_window_constant_and_zoom_bar(app, ui, pal, slot_idx, &deep);
            ui.add_space(4.0);

            if app.cal72_analyzer_subtab != 0 {
                Self::show_normalized_drift_kpi_strip(app, ui, pal, &deep);
                ui.add_space(4.0);
            }

            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                match app.cal72_analyzer_subtab {
                    0 => Self::show_tab_performance_metrics(app, ui, pal, slot_idx, &deep),
                    1 => Self::show_tab_strata_and_hysteresis(app, ui, pal, slot_idx, &deep),
                    2 => Self::show_tab_projections(app, ui, pal, slot_idx, &deep),
                    3 => Self::show_tab_noise_allan_steps(app, ui, pal, slot_idx, &deep),
                    _ => Self::show_tab_all_253_constants(app, ui, pal, slot_idx, &deep),
                }
            });
        });

        Self::show_file_browser_modal(app, ui.ctx(), pal);
    }

    /// Short windows drop repeated titles so drift and temperature fit together.
    fn compact(ctx: &egui::Context) -> bool {
        ctx.screen_rect().height() < 820.0
    }

    fn meter_chart_prefix(slot_label: &str, meter_id: &str) -> String {
        let trimmed_id = meter_id.trim();
        if trimmed_id.is_empty()
            || trimmed_id.eq_ignore_ascii_case("HP 3458A")
            || trimmed_id.eq_ignore_ascii_case("HP3458A")
            || slot_label.contains(trimmed_id)
        {
            slot_label.to_string()
        } else {
            let serial_tok = trimmed_id.split_whitespace().next().unwrap_or(trimmed_id);
            if slot_label.contains(serial_tok) {
                slot_label.to_string()
            } else {
                format!("{slot_label} [{serial_tok}]")
            }
        }
    }

    fn active_preset_bounds(app: &Cal5700App) -> PresetBoundsPair {
        let px = if app.graph_time_axis_mode.is_elapsed() && app.cal72_custom_x_enabled {
            Some((
                app.cal72_custom_x_min * 86_400.0,
                app.cal72_custom_x_max * 86_400.0,
            ))
        } else {
            None
        };
        let py = if app.cal72_custom_y_enabled {
            Some((app.cal72_custom_y_min, app.cal72_custom_y_max))
        } else {
            app.cal72_y_scale_preset.map(|sp| (-sp, sp))
        };
        (px, py)
    }

    fn show_analyzer_header_card(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let swatch = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let slot_label = app.cal72_slots[slot_idx].label.clone();
        let slot_count = app.cal72_slots.len();
        let mut reset_this_slot = false;

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(RichText::new("<- Stacked Monitor").strong())
                    .on_hover_text("Return to the multi-3458A stacked monitor overview")
                    .clicked()
                {
                    app.drift_subview = DriftLabSubView::StackedMonitor;
                }

                if slot_count > 1 {
                    if ui.small_button("< Prev Unit").clicked() {
                        let prv = (slot_idx + slot_count - 1) % slot_count;
                        app.open_deep_analyzer(prv);
                    }
                    if ui.small_button("Next Unit >").clicked() {
                        let nxt = (slot_idx + 1) % slot_count;
                        app.open_deep_analyzer(nxt);
                    }
                }
                ui.separator();
                let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 6.0, swatch);
                ui.label(
                    RichText::new(format!(
                        "{} — {}",
                        if Self::compact(ui.ctx()) {
                            slot_label.clone()
                        } else {
                            Self::meter_chart_prefix(&slot_label, &deep.meter_id)
                        },
                        deep.active_constant_label
                    ))
                    .size(15.5)
                    .strong(),
                );

                let (v_fg, v_bg) =
                    Cal72MonitorPanel::verdict_colors(deep.drift.window_verdict, pal);
                draw_pill(ui, deep.drift.window_verdict.badge_text(), v_fg, v_bg);
                if let Some(calstr) = app.cal72_slots[slot_idx]
                    .samples
                    .iter()
                    .rev()
                    .find(|s| !s.calstr.trim().is_empty())
                    .map(|s| s.calstr.trim())
                {
                    ui.separator();
                    ui.label(
                        RichText::new(format!("CALSTR?: {calstr}"))
                            .monospace()
                            .size(11.6)
                            .color(pal.text_secondary),
                    );
                }
            });

            ui.add_space(3.0);
            let since_str = deep
                .start_timestamp_utc
                .map(|ts| format!("since {}", ts.format("%Y-%m-%d")))
                .unwrap_or_else(|| "no samples yet".into());
            let value = |v: f64| {
                if deep.points.is_empty() {
                    "—".to_string()
                } else {
                    format!("{v:.8}")
                }
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Meter ID: {}  •  Span: {:.2}d .. {:.2}d ({} / {} ACALs, {since_str})  •  Baseline: {}  •  Latest: {}",
                        deep.meter_id,
                        deep.window_start_hours / 24.0,
                        deep.window_end_hours / 24.0,
                        deep.points.len(),
                        deep.total_session_samples,
                        value(deep.baseline_cal72),
                        value(deep.latest_cal72),
                    ))
                    .size(12.2)
                    .color(pal.text_secondary),
                );
                if !app.cal72_slots[slot_idx].samples.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if app.cal72_slots[slot_idx].confirm_reset_armed {
                            if ui
                                .small_button(
                                    RichText::new("Confirm Archive & Reset Unit")
                                        .strong()
                                        .color(pal.bad),
                                )
                                .clicked()
                            {
                                app.cal72_slots[slot_idx].confirm_reset_armed = false;
                                reset_this_slot = true;
                            }
                            if ui.small_button("Cancel").clicked() {
                                app.cal72_slots[slot_idx].confirm_reset_armed = false;
                            }
                        } else if ui
                            .small_button("Reset Unit Baseline...")
                            .on_hover_text(
                                "Renames this meter's CSV to a timestamped .bak.csv backup and resets it to Day 0",
                            )
                            .clicked()
                        {
                            app.cal72_slots[slot_idx].confirm_reset_armed = true;
                        }
                    });
                }
            });
        });

        if reset_this_slot {
            let cfg = app.build_cal72_config();
            let _ = app
                .channels
                .cmd_tx
                .send(EngineCommand::ArchiveAndResetCal72Slot {
                    config: cfg,
                    slot_index: slot_idx,
                });
        }
    }

    fn show_same_temp_choice(app: &mut Cal5700App, ui: &mut egui::Ui, deep: &DeepSlotAnalysis) {
        ui.label(RichText::new("Same TEMP?:").strong());
        let auto_iso = app.cal72_analyzer_spec.iso_target_temp_c.is_none();
        if ui
            .selectable_label(
                auto_iso,
                if deep.points.is_empty() {
                    "Auto".to_string()
                } else {
                    format!("Auto ({:.1} °C)", deep.iso_thermal.target_temp_c)
                },
            )
            .clicked()
        {
            app.cal72_analyzer_spec.iso_target_temp_c = None;
        }
        for band in deep.iso_thermal.recurring_bands.iter().take(3) {
            let selected_chip = app
                .cal72_analyzer_spec
                .iso_target_temp_c
                .is_some_and(|t| (t - band.center_temp_c).abs() < 0.04);
            if ui
                .selectable_label(
                    selected_chip,
                    format!("{:.1}°C ({})", band.center_temp_c, band.sample_count),
                )
                .clicked()
            {
                app.cal72_analyzer_spec.iso_target_temp_c = Some(band.center_temp_c);
            }
        }
    }

    fn show_window_constant_and_zoom_bar(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let max_days = (deep.total_session_span_hours / 24.0).max(0.1);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            let open = |ui: &egui::Ui, key: &str| {
                ui.ctx()
                    .data(|d| d.get_temp::<bool>(egui::Id::new(key)))
                    .unwrap_or(false)
            };
            if open(ui, "deep_show_options") {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Constant:").strong());
                let wheel_keys: Vec<String> = deep
                    .available_constants
                    .iter()
                    .filter(|(_, _, cnt)| !app.cal72_const_populated_only || *cnt > 0)
                    .map(|(k, _, _)| k.clone())
                    .collect();
                let const_cb = egui::ComboBox::from_id_salt("deep_const_selector")
                    .selected_text(&deep.active_constant_label)
                    .width(255.0)
                    .height(420.0)
                    .show_ui(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut app.cal72_const_search_filter)
                                    .hint_text("Filter 1..253 or name...")
                                    .desired_width(160.0),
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
                            .id_salt("deep_const_scroll_253")
                            .max_height(330.0)
                            .show(ui, |ui| {
                                for (k, lbl, cnt) in &deep.available_constants {
                                    if app.cal72_const_populated_only && *cnt == 0 {
                                        continue;
                                    }
                                    if !q.is_empty()
                                        && !lbl.to_ascii_lowercase().contains(&q)
                                        && !k.to_ascii_lowercase().contains(&q)
                                    {
                                        continue;
                                    }
                                    let txt = if *cnt > 0 {
                                        RichText::new(format!("{lbl} ({cnt})"))
                                    } else {
                                        RichText::new(format!("{lbl} (0)")).color(pal.text_muted)
                                    };
                                    if ui
                                        .selectable_value(
                                            &mut app.cal72_analyzer_spec.constant_key,
                                            k.clone(),
                                            txt,
                                        )
                                        .changed()
                                    {
                                        app.reset_plot_zoom();
                                    }
                                }
                            });
                    });
                if !wheel_keys.is_empty() {
                    let cur_idx = wheel_keys
                        .iter()
                        .position(|k| k == &app.cal72_analyzer_spec.constant_key)
                        .unwrap_or(0);
                    if let Some(next_idx) = crate::panels::wheel_step_index(
                        ui,
                        const_cb.response.rect,
                        cur_idx,
                        wheel_keys.len(),
                    ) {
                        app.cal72_analyzer_spec.constant_key = wheel_keys[next_idx].clone();
                        app.reset_plot_zoom();
                    }
                }

                ui.separator();
                if ui
                    .checkbox(
                        &mut app.cal72_analyzer_spec.compensate_ltz_steps,
                        "LTZ1000 / 40kΩ Ext-Cal Step Rescaling",
                    )
                    .on_hover_text(
                        "Removes discrete external 10V / 10kΩ adjustment steps from CAL? 72 / DCV / OHM constants by subtracting Δppm(CAL? 2,1) or Δppm(CAL? 1,1), isolating true A3/circuit drift while plotting LTZ1000 aging separately.",
                    )
                    .changed()
                {
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }

                if ui
                    .checkbox(
                        &mut app.cal72_analyzer_spec.baseline_first_3_acals,
                        "First-3-ACALs Baseline",
                    )
                    .on_hover_text(
                        "Uses the mean of the first 3 ACAL cycles as the 0.000 ppm reference (xDevs convention) so single-point Day-0 noise does not bias the whole chart.",
                    )
                    .changed()
                {
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }

                ui.checkbox(
                    &mut app.cal72_show_sn18a_cone,
                    format!("Show ±{:.3} ppm/d Cone", app.cal72_drift_limit_ppm_day),
                )
                .on_hover_text(
                    "Overlays the ±drift limit cone. Kept OFF by default so multi-year logs auto-scale tightly to sub-ppm stability data.",
                );
            });
            if ui.max_rect().width() < 1100.0 {
                ui.horizontal_wrapped(|ui| Self::show_same_temp_choice(app, ui, deep));
            }
            }

            ui.add_space(4.0);

            // Row 2: Time Window Slicing + Iso-Thermal Matching
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Window:").strong());

                let is_full = matches!(
                    app.cal72_analyzer_spec.mode,
                    AnalysisWindowMode::FullSession
                );
                if ui.selectable_label(is_full, "Full Session").clicked() {
                    app.cal72_analyzer_spec.mode = AnalysisWindowMode::FullSession;
                    app.reset_plot_zoom();
                }

                if let Some(ep_lbl) = app
                    .cal72_slots
                    .get(slot_idx)
                    .and_then(|s| s.epoch_indicator_label())
                {
                    ui.separator();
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
                            "Restore elapsed time (Day 0.000) and baseline (Δ = 0.000 ppm) to the original first recorded sample across all meters (raw CSV untouched)",
                        )
                        .clicked()
                    {
                        app.reset_cal72_epoch_origin(None);
                    }
                }

                for (lbl, skip_h) in [
                    ("Skip 6h", 6.0),
                    ("Skip 24h", 24.0),
                ] {
                    let active = matches!(
                        app.cal72_analyzer_spec.mode,
                        AnalysisWindowMode::SkipInitialHours(h) if (h - skip_h).abs() < 0.01
                    );
                    if ui.selectable_label(active, lbl).clicked() {
                        app.cal72_analyzer_spec.mode = AnalysisWindowMode::SkipInitialHours(skip_h);
                        app.reset_plot_zoom();
                    }
                }

                for (lbl, tr_h) in [
                    ("Last 24h", 24.0),
                    ("Last 7d", 168.0),
                    ("Last 30d", 720.0),
                ] {
                    let active = matches!(
                        app.cal72_analyzer_spec.mode,
                        AnalysisWindowMode::TrailingHours(h) if (h - tr_h).abs() < 0.01
                    );
                    if ui.selectable_label(active, lbl).clicked() {
                        app.cal72_analyzer_spec.mode = AnalysisWindowMode::TrailingHours(tr_h);
                        app.reset_plot_zoom();
                    }
                }

                let is_custom = matches!(
                    app.cal72_analyzer_spec.mode,
                    AnalysisWindowMode::ElapsedHoursRange { .. }
                );
                if ui.selectable_label(is_custom, "Custom Span").clicked() {
                    app.cal72_custom_end_days = max_days;
                    app.cal72_custom_start_days = 0.0;
                    app.cal72_analyzer_spec.mode = AnalysisWindowMode::ElapsedHoursRange {
                        start_h: 0.0,
                        end_h: max_days * 24.0,
                    };
                    app.reset_plot_zoom();
                }

                if is_custom {
                    ui.label("Start(d):");
                    let r1 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_start_days)
                            .speed(0.05)
                            .range(0.0..=max_days)
                            .fixed_decimals(2),
                    );
                    ui.label("End(d):");
                    let r2 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_end_days)
                            .speed(0.05)
                            .range(0.0..=max_days)
                            .fixed_decimals(2),
                    );
                    if r1.changed() || r2.changed() {
                        if app.cal72_custom_end_days < app.cal72_custom_start_days + 0.02 {
                            app.cal72_custom_end_days =
                                (app.cal72_custom_start_days + 0.02).min(max_days);
                        }
                        app.cal72_analyzer_spec.mode = AnalysisWindowMode::ElapsedHoursRange {
                            start_h: app.cal72_custom_start_days * 24.0,
                            end_h: app.cal72_custom_end_days * 24.0,
                        };
                        app.reset_plot_zoom();
                    }
                }

                if ui.available_width() >= 1100.0 || ui.max_rect().width() >= 1100.0 {
                    ui.separator();
                    Self::show_same_temp_choice(app, ui, deep);
                }
            });

            ui.add_space(4.0);

            if open(ui, "deep_show_scale") {
            // Row 3: Y Mode + Independent X & Y Scale Presets + Fixed Y Span + Custom X/Y Bounds
            let mut y_mode = load_y_mode_state(ui.ctx());
            let unit_suffix = constant_unit_suffix(&deep.active_constant_key);
            let ref_c0 = deep
                .points
                .first()
                .map(|p| {
                    let denom = 1.0 + p.raw_ppm * 1e-6;
                    if denom.abs() > 1e-12 {
                        p.cal72 / denom
                    } else {
                        p.cal72
                    }
                })
                .filter(|v| v.abs() > 1e-15)
                .unwrap_or(1.0);
            if y_mode.last_abs_key != deep.active_constant_key {
                y_mode.last_abs_key = deep.active_constant_key.clone();
                y_mode.fixed_span_abs = (ref_c0.abs() * 2e-6).max(1e-9);
            }

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Y Mode:").strong());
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
                ui.label(RichText::new("X / Y Scale:").strong());
                let is_auto = app.cal72_y_scale_preset.is_none()
                    && !app.cal72_custom_y_enabled
                    && !app.cal72_custom_x_enabled
                    && !y_mode.fixed_span_enabled;
                if ui.selectable_label(is_auto, "Auto-Fit").clicked() {
                    y_mode.fixed_span_enabled = false;
                    app.reset_plot_zoom();
                }

                if !y_mode.absolute_mode {
                    for &sp in &[0.2_f64, 0.5, 1.0, 2.0, 5.0, 10.0] {
                        let active = !app.cal72_custom_y_enabled
                            && !y_mode.fixed_span_enabled
                            && app.cal72_y_scale_preset.is_some_and(|v| (v - sp).abs() < 1e-4);
                        if ui.selectable_label(active, format!("±{sp} ppm")).clicked() {
                            y_mode.fixed_span_enabled = false;
                            app.cal72_custom_y_enabled = false;
                            app.cal72_y_scale_preset = Some(sp);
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
                    .checkbox(&mut app.cal72_custom_y_enabled, "Custom Y:")
                    .changed()
                {
                    if app.cal72_custom_y_enabled {
                        app.cal72_y_scale_preset = None;
                        y_mode.fixed_span_enabled = false;
                    }
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }
                if app.cal72_custom_y_enabled {
                    let y_speed = if y_mode.absolute_mode {
                        (ref_c0.abs() * 1e-7).max(1e-9)
                    } else {
                        0.05
                    };
                    let y_decs = if y_mode.absolute_mode { 8 } else { 2 };
                    let y1 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_y_min)
                            .speed(y_speed)
                            .fixed_decimals(y_decs)
                            .prefix("min "),
                    );
                    let y2 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_y_max)
                            .speed(y_speed)
                            .fixed_decimals(y_decs)
                            .prefix("max "),
                    );
                    if y1.changed() || y2.changed() {
                        app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                    }
                }

                if ui
                    .checkbox(&mut app.cal72_custom_x_enabled, "Custom X(d):")
                    .changed()
                {
                    if app.cal72_custom_x_enabled && app.cal72_custom_x_max <= app.cal72_custom_x_min
                    {
                        app.cal72_custom_x_min = deep.window_start_hours / 24.0;
                        app.cal72_custom_x_max = (deep.window_end_hours / 24.0).max(0.5);
                    }
                    app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                }
                if app.cal72_custom_x_enabled {
                    let x1 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_x_min)
                            .speed(0.1)
                            .fixed_decimals(2)
                            .prefix("min "),
                    );
                    let x2 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_x_max)
                            .speed(0.1)
                            .fixed_decimals(2)
                            .prefix("max "),
                    );
                    if x1.changed() || x2.changed() {
                        app.cal72_plot_bounds_nonce = app.cal72_plot_bounds_nonce.wrapping_add(1);
                    }
                }

                if ui.small_button("Reset Zoom").clicked() {
                    y_mode.fixed_span_enabled = false;
                    app.reset_plot_zoom();
                }
                ui.separator();
                crate::panels::options_drawer::OptionsDrawerPanel::show_time_axis_segmented(
                    app, ui, pal,
                );
                if (app.cal72_epoch_origin_utc.is_some()
                    || app
                        .cal72_slots
                        .get(slot_idx)
                        .is_some_and(|s| s.has_custom_epoch()))
                    && ui
                        .small_button(
                            RichText::new("Reset Epoch / Origin to Start").color(pal.weak),
                        )
                        .clicked()
                {
                    app.reset_cal72_epoch_origin(None);
                }
                ui.label(
                    RichText::new(
                        "Wheel: Y Zoom • Shift+Wheel: X Zoom • Drag: Pan (t >= 0) • Right-Drag: Box",
                    )
                    .size(12.0)
                    .color(pal.text_muted),
                );
            });
            save_y_mode_state(ui.ctx(), y_mode);
            }
        });
    }

    fn show_normalized_drift_kpi_strip(
        app: &Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        deep: &DeepSlotAnalysis,
    ) {
        let d = &deep.drift;
        let limit = app.cal72_drift_limit_ppm_day;
        let fmt_rate = |v: Option<f64>| -> String {
            v.map(|x| format!("{x:+.4} ppm/d ({:+.2}/yr)", x * 365.25))
                .unwrap_or_else(|| "Need span".into())
        };
        let rate_col = |v: Option<f64>| -> Color32 {
            match v {
                Some(x) if x.abs() > limit => pal.bad,
                Some(x) if x.abs() > limit * 0.60 => pal.weak,
                Some(_) => pal.good,
                None => pal.text_muted,
            }
        };

        ui.columns(4, |cols| {
            let primary_val = d.bivariate_ols_ppm_per_day.or(d.recommended_ppm_per_day);
            let primary_ci = d
                .bivariate_ols_ci95_ppm_per_day
                .or(d.recommended_ci95_ppm_per_day);
            let kpi1_title = deep.kpi_stability_title();
            Self::kpi_box(
                &mut cols[0],
                pal,
                &kpi1_title,
                &fmt_rate(primary_val),
                rate_col(primary_val),
                &format!(
                    "±{} ppm/d (95% CI) • TC gain β={}",
                    primary_ci
                        .map(|c| format!("{c:.3}"))
                        .unwrap_or_else(|| "—".into()),
                    d.tempco_ppm_per_c
                        .map(|b| format!("{b:+.2} ppm/K"))
                        .unwrap_or_else(|| "—".into()),
                ),
            );

            Self::kpi_box(
                &mut cols[1],
                pal,
                &format!(
                    "2. Same-TEMP? Match ({:.1}±{:.2}°C)",
                    deep.iso_thermal.target_temp_c, deep.iso_thermal.tolerance_c
                ),
                &fmt_rate(d.iso_single_band_ppm_per_day),
                rate_col(d.iso_single_band_ppm_per_day),
                &format!(
                    "{} strata FE: {}",
                    deep.iso_thermal.multi_band_count,
                    d.iso_multi_band_ppm_per_day
                        .map(|m| format!("{m:+.4}/d"))
                        .unwrap_or_else(|| "—".into())
                ),
            );

            let ltz_yr_txt = deep
                .ltz_drift_ppm_per_year
                .map(|y| format!("{y:+.2} ppm/yr"))
                .unwrap_or_else(|| "No CAL? 2,1 shifts".into());
            let ltz_col = match deep.ltz_drift_ppm_per_year {
                Some(v) if v.abs() > 3.0 => pal.weak,
                Some(_) => pal.pass,
                None => pal.text_muted,
            };
            Self::kpi_box(
                &mut cols[2],
                pal,
                "3. LTZ1000 A9 Ref (CAL? 2,1)",
                &ltz_yr_txt,
                ltz_col,
                &format!(
                    "{} ext-cal pts • 40kΩ: {}",
                    deep.ltz_ext_cal_points.len(),
                    deep.r40k_drift_ppm_per_year
                        .map(|r| format!("{r:+.2} ppm/yr"))
                        .unwrap_or_else(|| "stable".into()),
                ),
            );

            Self::kpi_box(
                &mut cols[3],
                pal,
                "4. De-Stepped Theil-Sen Slope",
                &fmt_rate(d.robust_theil_sen_ppm_per_day),
                rate_col(d.robust_theil_sen_ppm_per_day),
                &format!(
                    "{} circuit jump(s) • ACAL floor: {}",
                    deep.stability.step_jumps.len(),
                    deep.stability
                        .robust_acal_floor_ppm
                        .map(|f| format!("{f:.3} ppm"))
                        .unwrap_or_else(|| "—".into())
                ),
            );
        });
    }

    fn kpi_box(
        ui: &mut egui::Ui,
        pal: &Palette,
        title: &str,
        big_val: &str,
        val_color: Color32,
        sub: &str,
    ) {
        Frame::NONE
            .fill(pal.card_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(11, 7))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                    ui.label(
                        RichText::new(title)
                            .size(12.0)
                            .strong()
                            .color(pal.text_secondary),
                    );
                    ui.add_space(1.5);
                    ui.label(
                        RichText::new(big_val)
                            .monospace()
                            .size(15.2)
                            .strong()
                            .color(val_color),
                    );
                    ui.label(RichText::new(sub).size(12.0).color(pal.text_muted));
                });
            });
    }

    // ========================================================================
    // TAB 1: Performance Metrics (`2x2` >= 1000 px height, `1x4` stack < 1000 px)
    //   [0, 0] Uncorrected Raw (○) + Temp/LTZ Corrected (▲) + LTZ1000 Drift (◆)
    //   [0, 1] <Constant> ppms vs TEMP? (°C) Scatter & Tempco Trend
    //   [1, 0] Internal Temperature TEMP? (°C) Purple `×` Time Series
    //   [1, 1] LTZ1000 & 40 kΩ Reference Drift (or Allan σy / OLS Residuals)
    // ========================================================================
    fn show_tab_performance_metrics(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let slot_label = app.cal72_slots[slot_idx].label.clone();
        let meter_hdr = Self::meter_chart_prefix(&slot_label, &deep.meter_id);
        let const_short = constant_short_title(&deep.active_constant_key);
        let span_days = (deep.window_span_hours / 24.0).max(0.01);
        let since_txt = deep
            .start_timestamp_utc
            .map(|t| format!(", {:.1}d since {}", span_days, t.format("%Y-%m-%d")))
            .unwrap_or_else(|| format!(", {:.1}d", span_days));

        let time_mode = app.graph_time_axis_mode;
        let nonce = app.cal72_plot_bounds_nonce ^ ((time_mode.is_elapsed() as u64) << 40);
        let x_link = egui::Id::new(("xdevs_2x2_time_x", slot_idx, nonce));
        let (preset_x, preset_y) = Self::active_preset_bounds(app);
        let slots_ref = &app.cal72_slots;
        let pending_ctx: std::cell::RefCell<Option<GraphPointContextAction>> =
            std::cell::RefCell::new(None);

        let raw_col = if pal.is_dark {
            Color32::from_rgb(148, 163, 184)
        } else {
            Color32::from_rgb(71, 85, 105)
        };
        let green_tri = if pal.is_dark {
            Color32::from_rgb(34, 197, 94)
        } else {
            Color32::from_rgb(5, 150, 105)
        };
        let red_ltz = if pal.is_dark {
            Color32::from_rgb(248, 113, 113)
        } else {
            Color32::from_rgb(185, 28, 28)
        };
        let purple_temp = if pal.is_dark {
            Color32::from_rgb(192, 132, 252)
        } else {
            Color32::from_rgb(126, 34, 206)
        };
        let gold_iso = if pal.is_dark {
            Color32::from_rgb(250, 204, 21)
        } else {
            Color32::from_rgb(180, 83, 9)
        };
        let unit_col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let origin_unix = deep
            .points
            .first()
            .map(|p| {
                pandora_core::datetime_to_unix_secs(p.timestamp_utc) - (p.hours * 3_600.0).max(0.0)
            })
            .unwrap_or_else(|| pandora_core::datetime_to_unix_secs(chrono::Utc::now()));
        let pt_x = move |p: &pandora_core::WindowedPoint| -> f64 {
            if time_mode.is_timestamp() {
                pandora_core::datetime_to_unix_secs(p.timestamp_utc)
            } else {
                (p.hours * 3_600.0).max(0.0)
            }
        };

        let x0 = deep
            .points
            .first()
            .map(pt_x)
            .unwrap_or(if time_mode.is_timestamp() {
                origin_unix
            } else {
                0.0
            });
        let x1 = deep
            .points
            .last()
            .map(pt_x)
            .unwrap_or(x0 + 3_600.0)
            .max(x0 + 60.0);
        let x_span_secs = (x1 - x0).max(60.0);
        let x_pad = (x_span_secs * 0.02).max(1.0);
        let fallback_x = if time_mode.is_elapsed() {
            (0.0, (x1 + x_pad).max(60.0))
        } else {
            (x0 - x_pad * 0.5, x1 + x_pad)
        };

        let y_mode = load_y_mode_state(ui.ctx());
        let unit_suffix = constant_unit_suffix(&deep.active_constant_key);
        let c0_base = deep
            .points
            .first()
            .map(|p| {
                let denom = 1.0 + p.raw_ppm * 1e-6;
                if denom.abs() > 1e-12 {
                    p.cal72 / denom
                } else {
                    p.cal72
                }
            })
            .filter(|v| v.abs() > 1e-15)
            .unwrap_or(1.0);
        let show_ltz_on_tl = !y_mode.absolute_mode || deep.active_constant_key == "CAL2";

        let mut min_y = if y_mode.absolute_mode {
            f64::INFINITY
        } else {
            -0.25_f64
        };
        let mut max_y = if y_mode.absolute_mode {
            f64::NEG_INFINITY
        } else {
            0.25_f64
        };
        for p in &deep.points {
            let y_raw = if y_mode.absolute_mode {
                p.cal72
            } else {
                p.raw_ppm
            };
            let y_norm = if y_mode.absolute_mode {
                c0_base * (1.0 + p.temp_normalized_ppm * 1e-6)
            } else {
                p.temp_normalized_ppm
            };
            min_y = min_y.min(y_raw).min(y_norm);
            max_y = max_y.max(y_raw).max(y_norm);
            if show_ltz_on_tl && !y_mode.absolute_mode {
                let ltz_v = p.ltz_shift_ppm.unwrap_or(0.0);
                min_y = min_y.min(ltz_v);
                max_y = max_y.max(ltz_v);
            }
        }
        if !min_y.is_finite() || !max_y.is_finite() {
            min_y = c0_base * (1.0 - 0.25e-6);
            max_y = c0_base * (1.0 + 0.25e-6);
        }
        let pad_y = if y_mode.absolute_mode {
            ((max_y - min_y) * 0.14).max(c0_base.abs() * 0.08e-6)
        } else {
            ((max_y - min_y) * 0.14).max(0.08)
        };
        let fallback_y = (min_y - pad_y, max_y + pad_y);
        let center_y = (min_y + max_y) * 0.5;
        let tl_preset_y = if app.cal72_custom_y_enabled {
            Some((app.cal72_custom_y_min, app.cal72_custom_y_max))
        } else if y_mode.fixed_span_enabled {
            let sp = if y_mode.absolute_mode {
                y_mode.fixed_span_abs.max(1e-12)
            } else {
                y_mode.fixed_span_ppm.max(1e-6)
            };
            Some((center_y - sp, center_y + sp))
        } else if !y_mode.absolute_mode {
            preset_y
        } else {
            None
        };

        // Drift and temperature share the scroll-invariant viewport height; the other charts keep a fixed one.
        let visible = remaining_viewport_height(ui);
        let compact = Self::compact(ui.ctx());
        let (chrome, floor) = if compact {
            (130.0, 95.0)
        } else {
            (210.0, 170.0)
        };
        let row_plot_h_def = ((visible - chrome) * 0.5).clamp(floor, 340.0);
        let side_plot_h_def = 265.0;
        let row_plot_h_tl = crate::theme::resizable_chart_height(
            ui,
            "xdevs_2x2_tl_stability",
            row_plot_h_def,
            130.0,
            900.0,
        );
        let row_plot_h_bl = crate::theme::resizable_chart_height(
            ui,
            "xdevs_2x2_bl_temp",
            row_plot_h_def,
            130.0,
            900.0,
        );
        let side_plot_h_tr = crate::theme::resizable_chart_height(
            ui,
            "xdevs_2x2_tr_tempco",
            side_plot_h_def,
            130.0,
            900.0,
        );
        let side_plot_h_br = crate::theme::resizable_chart_height(
            ui,
            "xdevs_2x2_br_panel",
            side_plot_h_def,
            130.0,
            900.0,
        );

        let cursor_id = egui::Id::new(("study_time_cursor", slot_idx, time_mode.is_elapsed()));
        let cursor_pos_x = ui.ctx().data(|d| d.get_temp::<f64>(cursor_id));
        let day_of = |hours: f64| (hours / 24.0).max(0.0);
        let at_cursor = match cursor_pos_x {
            Some(x) => deep
                .points
                .iter()
                .min_by(|a, b| (pt_x(a) - x).abs().total_cmp(&(pt_x(b) - x).abs())),
            None => deep.points.last(),
        };
        let cursor_x = at_cursor.map(pt_x);
        match at_cursor {
            Some(p) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Cursor").strong());
                    ui.label(
                        RichText::new(format!(
                            "{}  •  day {:.3}  •  raw {:+.4} ppm  •  temp-corrected {:+.4} ppm  •  TEMP? {:.2} °C",
                            p.timestamp_utc.format("%Y-%m-%d %H:%M UTC"),
                            day_of(p.hours),
                            p.raw_ppm,
                            p.temp_normalized_ppm,
                            p.temp_c,
                        ))
                        .monospace()
                        .size(12.4),
                    );
                });
            }
            None => {
                ui.label(RichText::new("No samples in this window yet.").color(pal.text_secondary));
            }
        }
        let cursor_color = pal.cyan;
        // Draws the shared cursor and follows the pointer over either time plot.
        let time_cursor = move |plot_ui: &mut egui_plot::PlotUi<'_>| {
            if let Some(x) = cursor_x {
                plot_ui.vline(egui_plot::VLine::new(x).color(cursor_color).width(1.3_f32));
            }
            if plot_ui.response().hovered() {
                if let Some(pos) = plot_ui.pointer_coordinate() {
                    if cursor_pos_x != Some(pos.x) {
                        plot_ui.ctx().data_mut(|d| d.insert_temp(cursor_id, pos.x));
                        plot_ui.ctx().request_repaint();
                    }
                }
            }
        };

        let show_sn18a_cone = app.cal72_show_sn18a_cone;
        let drift_limit_ppm_day = app.cal72_drift_limit_ppm_day;

        let render_tl = |ui_tl: &mut egui::Ui| {
            // [0, 0] Top-Left: Constant Stability Chart
            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, if compact { 3 } else { 8 }))
                .show(ui_tl, |ui| {
                    ui.set_width(ui.available_width());
                    if !compact {
                        ui.label(
                            RichText::new(format!(
                                "{meter_hdr} — {const_short} Stability{since_txt}"
                            ))
                            .size(13.0)
                            .strong()
                            .color(pal.table_chart_title),
                        );
                    }

                    let corr_leg = match deep
                        .drift
                        .bivariate_ols_ppm_per_day
                        .or(deep.drift.recommended_ppm_per_day)
                    {
                        Some(d) => {
                            format!("Temp-Corrected ({d:+.3}/d, {:+.2}/yr)", d * 365.25)
                        }
                        None => "Temp-Corrected (no rate yet)".to_string(),
                    };
                    let mut tl_leg: Vec<(LegendGlyph, String)> = vec![
                        (LegendGlyph::OpenCircle(raw_col), "Uncorrected Raw".into()),
                        (LegendGlyph::FilledTriangle(green_tri), corr_leg),
                    ];
                    if deep.points.iter().any(|p| p.is_iso_matched) {
                        tl_leg.push((LegendGlyph::OpenCircle(gold_iso), "Same-TEMP? Match".into()));
                    }
                    let has_ltz_trace = show_ltz_on_tl
                        && (deep
                            .points
                            .iter()
                            .any(|p| p.ltz_shift_ppm.unwrap_or(0.0).abs() > 1e-6)
                            || !deep.ltz_ext_cal_points.is_empty());
                    if has_ltz_trace {
                        let ltz_s = deep
                            .ltz_drift_ppm_per_year
                            .map(|y| format!("LTZ1000 Ref ({y:+.2}/yr)"))
                            .unwrap_or_else(|| "LTZ1000 Ref (CAL? 2,1)".into());
                        tl_leg.push((LegendGlyph::FilledDiamond(red_ltz), ltz_s));
                    }
                    let tl_refs: Vec<(LegendGlyph, &str)> =
                        tl_leg.iter().map(|(g, s)| (*g, s.as_str())).collect();
                    draw_external_legend(ui, pal, &tl_refs);

                    let raw_pts: Vec<[f64; 2]> = deep
                        .points
                        .iter()
                        .map(|p| {
                            let y = if y_mode.absolute_mode {
                                p.cal72
                            } else {
                                p.raw_ppm
                            };
                            [pt_x(p), y]
                        })
                        .collect();
                    let corr_pts: Vec<[f64; 2]> = deep
                        .points
                        .iter()
                        .map(|p| {
                            let y = if y_mode.absolute_mode {
                                c0_base * (1.0 + p.temp_normalized_ppm * 1e-6)
                            } else {
                                p.temp_normalized_ppm
                            };
                            [pt_x(p), y]
                        })
                        .collect();
                    let ltz_pts: Vec<[f64; 2]> = if show_ltz_on_tl {
                        deep.points
                            .iter()
                            .filter_map(|p| Some([pt_x(p), p.ltz_shift_ppm?]))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    let iso_pts: Vec<[f64; 2]> = deep
                        .points
                        .iter()
                        .filter(|p| p.is_iso_matched)
                        .map(|p| {
                            let y = if y_mode.absolute_mode {
                                c0_base * (1.0 + p.temp_normalized_ppm * 1e-6)
                            } else {
                                p.temp_normalized_ppm
                            };
                            [pt_x(p), y]
                        })
                        .collect();

                    let tl_y_lbl = if y_mode.absolute_mode {
                        if unit_suffix.is_empty() {
                            format!("{const_short} Value")
                        } else {
                            format!("{const_short} ({})", unit_suffix.trim())
                        }
                    } else if row_plot_h_tl < 240.0 {
                        // The rotated title must not be taller than the plot it labels.
                        "Δ (ppm)".to_string()
                    } else {
                        format!("{const_short} Δ (ppm)")
                    };
                    set_plot_x_link_group(ui.ctx(), "xdevs_2x2_tl_stability", x_link);
                    let plot_resp = with_subtle_plot_grid(ui, pal, |ui| {
                        let mut plt = configure_time_axis_plot(
                            interactive_plot("xdevs_2x2_tl_stability", nonce)
                                .height(row_plot_h_tl)
                                .y_axis_label(tl_y_lbl.clone())
                                .y_grid_spacer(bounded_dynamic_y_grid_spacer(row_plot_h_tl, None))
                                .y_axis_min_width(if y_mode.absolute_mode { 76.0 } else { 52.0 })
                                .link_axis(x_link, [true, false]),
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
                                "xdevs_2x2_tl_stability",
                                nonce,
                                time_mode,
                                fallback_x,
                                fallback_y,
                                preset_x,
                                tl_preset_y,
                            );
                            let baseline_y = if y_mode.absolute_mode { c0_base } else { 0.0 };
                            plot_ui.hline(
                                HLine::new(baseline_y)
                                    .color(pal.border_strong)
                                    .style(LineStyle::Dashed { length: 4.0 }),
                            );

                            if show_sn18a_cone && x1 > x0 {
                                let y0 = corr_pts.first().map(|p| p[1]).unwrap_or(baseline_y);
                                let bound_ppm = drift_limit_ppm_day * ((x1 - x0) / 86_400.0);
                                let bound = if y_mode.absolute_mode {
                                    c0_base.abs() * (bound_ppm * 1e-6)
                                } else {
                                    bound_ppm
                                };
                                plot_ui.polygon(
                                    Polygon::new(PlotPoints::from(vec![
                                        [x0, y0],
                                        [x1, y0 + bound],
                                        [x1, y0 - bound],
                                    ]))
                                    .fill_color(pal.bad.gamma_multiply(if pal.is_dark {
                                        0.08
                                    } else {
                                        0.06
                                    }))
                                    .stroke(egui::Stroke::NONE),
                                );
                                plot_ui.line(
                                    Line::new(vec![[x0, y0], [x1, y0 + bound]])
                                        .color(pal.bad)
                                        .width(1.2_f32)
                                        .style(LineStyle::Dotted { spacing: 5.0 }),
                                );
                                plot_ui.line(
                                    Line::new(vec![[x0, y0], [x1, y0 - bound]])
                                        .color(pal.bad)
                                        .width(1.2_f32)
                                        .style(LineStyle::Dotted { spacing: 5.0 }),
                                );
                            }

                            // 1. Uncorrected Raw (open circles + subtle connecting line)
                            if !raw_pts.is_empty() {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&raw_pts, 400))
                                        .name("Uncorrected Raw")
                                        .color(raw_col.gamma_multiply(0.55))
                                        .width(1.2_f32),
                                );
                                let stride = (raw_pts.len() / 160).max(1);
                                let raw_markers: Vec<[f64; 2]> =
                                    raw_pts.iter().step_by(stride).copied().collect();
                                plot_ui.points(
                                    Points::new(raw_markers)
                                        .name("Uncorrected Raw")
                                        .color(raw_col)
                                        .filled(false)
                                        .radius(3.8_f32)
                                        .shape(MarkerShape::Circle),
                                );
                            }

                            // 2. Temp + LTZ-Corrected (green triangles + connecting trace; TC corr line omitted per #575)
                            if !corr_pts.is_empty() {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&corr_pts, 400))
                                        .name("Temp-Corrected")
                                        .color(green_tri.gamma_multiply(0.75))
                                        .width(1.5_f32),
                                );
                                let stride = (corr_pts.len() / 160).max(1);
                                let tri_markers: Vec<[f64; 2]> =
                                    corr_pts.iter().step_by(stride).copied().collect();
                                plot_ui.points(
                                    Points::new(tri_markers)
                                        .name("Temp-Corrected")
                                        .color(green_tri)
                                        .radius(4.6_f32)
                                        .shape(MarkerShape::Up),
                                );
                            }

                            // 3. LTZ1000 A9 Reference Stability (red diamonds + dotted linear trend)
                            if has_ltz_trace {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&ltz_pts, 300))
                                        .name("LTZ1000 CAL? 2,1")
                                        .color(red_ltz.gamma_multiply(0.55))
                                        .width(1.2_f32),
                                );
                                let ext_diamonds: Vec<[f64; 2]> =
                                    if !deep.ltz_ext_cal_points.is_empty() {
                                        deep.ltz_ext_cal_points
                                            .iter()
                                            .map(|&(h, v)| {
                                                [
                                                    pandora_core::elapsed_days_to_plot_x(
                                                        time_mode,
                                                        (h / 24.0).max(0.0),
                                                        origin_unix,
                                                    ),
                                                    v,
                                                ]
                                            })
                                            .collect()
                                    } else {
                                        let st = (ltz_pts.len() / 40).max(1);
                                        ltz_pts.iter().step_by(st).copied().collect()
                                    };
                                plot_ui.points(
                                    Points::new(ext_diamonds)
                                        .name("LTZ1000 Ext Cal")
                                        .color(red_ltz)
                                        .radius(5.0_f32)
                                        .shape(MarkerShape::Diamond),
                                );
                                if let (Some(ltz_d), Some(ltz_ic)) =
                                    (deep.ltz_drift_ppm_per_day, deep.ltz_intercept_ppm)
                                {
                                    let (_, el_x0) = pandora_core::plot_x_to_timestamp_and_elapsed(
                                        time_mode,
                                        x0,
                                        origin_unix,
                                    );
                                    let (_, el_x1) = pandora_core::plot_x_to_timestamp_and_elapsed(
                                        time_mode,
                                        x1,
                                        origin_unix,
                                    );
                                    let d0 = el_x0 / 86_400.0;
                                    let d1 = el_x1 / 86_400.0;
                                    plot_ui.line(
                                        Line::new(vec![
                                            [x0, ltz_ic + ltz_d * d0],
                                            [x1, ltz_ic + ltz_d * d1],
                                        ])
                                        .name("LTZ1000 Trend")
                                        .color(red_ltz)
                                        .width(1.8_f32)
                                        .style(LineStyle::Dotted { spacing: 4.5 }),
                                    );
                                }
                            }

                            if !iso_pts.is_empty() {
                                plot_ui.points(
                                    Points::new(super::cal72_monitor::sample_marker_points(
                                        &iso_pts, 200,
                                    ))
                                    .name("Same-TEMP? Match")
                                    .color(gold_iso)
                                    .filled(false)
                                    .radius(5.4_f32)
                                    .shape(MarkerShape::Circle),
                                );
                            }

                            let mut snap_list = vec![
                                SnapSeries {
                                    name: "Temp-Corrected",
                                    points: &corr_pts,
                                    color: green_tri,
                                },
                                SnapSeries {
                                    name: "Uncorrected Raw",
                                    points: &raw_pts,
                                    color: raw_col,
                                },
                            ];
                            if has_ltz_trace && !ltz_pts.is_empty() {
                                snap_list.push(SnapSeries {
                                    name: "LTZ1000 Ref (CAL? 2,1)",
                                    points: &ltz_pts,
                                    color: red_ltz,
                                });
                            }
                            time_cursor(plot_ui);
                            snap_plot_cursor(plot_ui, pal, &snap_list)
                        })
                    });
                    if let Some(act) = handle_graph_point_context_menu(
                        &plot_resp.response,
                        pal,
                        plot_resp.inner.as_ref(),
                        |snap| {
                            resolve_cal72_context_target(
                                slots_ref,
                                snap,
                                time_mode,
                                false,
                                Some(slot_idx),
                            )
                        },
                    ) {
                        *pending_ctx.borrow_mut() = Some(act);
                    }
                    draw_plot_reset_zoom_button(
                        ui,
                        pal,
                        &plot_resp.response,
                        "xdevs_2x2_tl_stability",
                        nonce,
                    );
                    show_snapped_hover_tooltip(plot_resp.response, pal, plot_resp.inner, |x, y| {
                        let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                            time_mode,
                            x,
                            origin_unix,
                        );
                        let ts_s = pandora_core::format_utc_timestamp_full(ts_u);
                        let el_txt = pandora_core::format_elapsed_engineering(el_s);
                        if y_mode.absolute_mode {
                            let delta_ppm = if c0_base.abs() > 1e-15 {
                                ((y - c0_base) / c0_base) * 1e6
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
                        "xdevs_2x2_tl_stability",
                        row_plot_h_def,
                        130.0,
                        900.0,
                        pal,
                    );
                });
        };

        let render_tr = |ui_tr: &mut egui::Ui| {
            // [0, 1] Top-Right: `<Constant> ppms vs TEMP? (°C)` Tempco Trend Chart
            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui_tr, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(format!("{meter_hdr} — {const_short} ppms vs TEMP? (°C)"))
                            .size(13.0)
                            .strong()
                            .color(pal.table_chart_title),
                    );

                    let tt = &deep.temp_trends;
                    let beta_lbl = deep
                        .drift
                        .tempco_ppm_per_c
                        .map(|b| {
                            format!(
                                "Linear TC: {b:+.3} ppm/K (R²={:.2})",
                                deep.drift.bivariate_r2.unwrap_or(0.0)
                            )
                        })
                        .unwrap_or_else(|| "Need >=0.2 °C TEMP? swing".into());
                    let mut tr_leg: Vec<(LegendGlyph, String)> = vec![
                        (
                            LegendGlyph::FilledCircle(unit_col),
                            "Detrended Points".into(),
                        ),
                        (LegendGlyph::DashedLine(green_tri), beta_lbl),
                    ];
                    if let Some(b2) = tt.quadratic_beta2_ppm_per_c2 {
                        tr_leg.push((
                            LegendGlyph::SolidLine(gold_iso),
                            format!("Parabolic β₂={b2:+.3}/K²"),
                        ));
                    }
                    let tr_refs: Vec<(LegendGlyph, &str)> =
                        tr_leg.iter().map(|(g, s)| (*g, s.as_str())).collect();
                    draw_external_legend(ui, pal, &tr_refs);

                    let t_lo = (tt.min_c - 0.3).min(tt.modal_c - 0.5);
                    let t_hi = (tt.max_c + 0.3).max(tt.modal_c + 0.5);
                    let mut dy_min = -0.2_f64;
                    let mut dy_max = 0.2_f64;
                    for p in &deep.points {
                        dy_min = dy_min.min(p.time_detrended_ppm);
                        dy_max = dy_max.max(p.time_detrended_ppm);
                    }
                    let dy_pad = ((dy_max - dy_min) * 0.15).max(0.06);
                    let sc_pts: Vec<[f64; 2]> = deep
                        .points
                        .iter()
                        .map(|p| [p.temp_c, p.time_detrended_ppm])
                        .collect();
                    let tr_series_lbl = format!("{const_short} Detrended");

                    let plot_resp = with_subtle_plot_grid(ui, pal, |ui| {
                        interactive_plot("xdevs_2x2_tr_tempco", nonce)
                            .height(side_plot_h_tr)
                            .y_axis_label(format!("{const_short} Detrended (ppm)"))
                            .y_grid_spacer(bounded_dynamic_y_grid_spacer(side_plot_h_tr, None))
                            .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                            .y_axis_min_width(48.0)
                            .x_axis_label("Internal Temperature TEMP? (°C)")
                            .show(ui, |plot_ui| {
                                apply_plot_zoom_and_preset_bounds(
                                    plot_ui,
                                    "xdevs_2x2_tr_tempco",
                                    nonce,
                                    (t_lo, t_hi),
                                    (dy_min - dy_pad, dy_max + dy_pad),
                                    None,
                                    preset_y,
                                );
                                plot_ui.hline(
                                    HLine::new(0.0)
                                        .color(pal.border_strong)
                                        .style(LineStyle::Dashed { length: 4.0 }),
                                );
                                if !sc_pts.is_empty() {
                                    plot_ui.points(
                                        Points::new(sc_pts.clone())
                                            .name(format!("{const_short} vs TEMP?"))
                                            .color(unit_col)
                                            .radius(4.0_f32)
                                            .shape(MarkerShape::Circle),
                                    );
                                }

                                let n_pts = deep.points.len();
                                if tt.pk_to_pk_c >= 0.15 && n_pts > 0 {
                                    let ref_t = deep.drift.reference_temp_c;
                                    let mean_y = deep
                                        .points
                                        .iter()
                                        .map(|p| p.time_detrended_ppm)
                                        .sum::<f64>()
                                        / (n_pts as f64);
                                    if let Some(beta) = deep.drift.tempco_ppm_per_c {
                                        let mean_u = deep
                                            .points
                                            .iter()
                                            .map(|p| p.temp_c - ref_t)
                                            .sum::<f64>()
                                            / (n_pts as f64);
                                        let c0 = mean_y - beta * mean_u;
                                        let y_a = c0 + beta * (tt.min_c - ref_t);
                                        let y_b = c0 + beta * (tt.max_c - ref_t);
                                        plot_ui.line(
                                            Line::new(vec![[tt.min_c, y_a], [tt.max_c, y_b]])
                                                .name(format!("Linear TC ({beta:+.3} ppm/K)"))
                                                .color(green_tri)
                                                .width(2.2_f32)
                                                .style(LineStyle::Dashed { length: 6.0 }),
                                        );
                                    }
                                    if let (Some(b1), Some(b2)) = (
                                        tt.quadratic_beta1_ppm_per_c,
                                        tt.quadratic_beta2_ppm_per_c2,
                                    ) {
                                        let mean_u = deep
                                            .points
                                            .iter()
                                            .map(|p| p.temp_c - ref_t)
                                            .sum::<f64>()
                                            / (n_pts as f64);
                                        let mean_q = deep
                                            .points
                                            .iter()
                                            .map(|p| (p.temp_c - ref_t).powi(2))
                                            .sum::<f64>()
                                            / (n_pts as f64);
                                        let ic = mean_y - b1 * mean_u - b2 * mean_q;
                                        let curve: Vec<[f64; 2]> = (0..=40)
                                            .map(|s| {
                                                let t = tt.min_c
                                                    + (tt.max_c - tt.min_c) * (s as f64 / 40.0);
                                                let u = t - ref_t;
                                                [t, ic + b1 * u + b2 * u * u]
                                            })
                                            .collect();
                                        plot_ui.line(
                                            Line::new(curve)
                                                .name("Parabolic Tempco")
                                                .color(gold_iso)
                                                .width(1.9_f32),
                                        );
                                    }
                                }

                                snap_plot_cursor(
                                    plot_ui,
                                    pal,
                                    &[SnapSeries {
                                        name: &tr_series_lbl,
                                        points: &sc_pts,
                                        color: unit_col,
                                    }],
                                )
                            })
                    });
                    if let Some(act) = handle_graph_point_context_menu(
                        &plot_resp.response,
                        pal,
                        plot_resp.inner.as_ref(),
                        |snap| {
                            resolve_cal72_context_target(
                                slots_ref,
                                snap,
                                time_mode,
                                true,
                                Some(slot_idx),
                            )
                        },
                    ) {
                        *pending_ctx.borrow_mut() = Some(act);
                    }
                    draw_plot_reset_zoom_button(
                        ui,
                        pal,
                        &plot_resp.response,
                        "xdevs_2x2_tr_tempco",
                        nonce,
                    );
                    show_snapped_hover_tooltip(plot_resp.response, pal, plot_resp.inner, |x, y| {
                        format!("TEMP? = {x:.2} °C\nDetrended Δ = {y:+.4} ppm")
                    });
                    crate::theme::resizable_chart_handle(
                        ui,
                        "xdevs_2x2_tr_tempco",
                        side_plot_h_def,
                        130.0,
                        900.0,
                        pal,
                    );
                });
        };

        let render_bl = |ui_bl: &mut egui::Ui| {
            // [1, 0] Bottom-Left: Internal Temperature `TEMP? (°C)` vs Time (Purple `×` points)
            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, if compact { 3 } else { 8 }))
                .show(ui_bl, |ui| {
                    ui.set_width(ui.available_width());
                    if !compact {
                        ui.label(
                            RichText::new(format!("{meter_hdr} — Internal Temperature TEMP? (°C)"))
                                .size(13.0)
                                .strong()
                                .color(pal.table_chart_title),
                        );
                    }

                    let tt = &deep.temp_trends;
                    let has_acal_temp = deep.points.iter().any(|p| p.acal_temp_176_c.is_some());
                    let uses_175 = deep.points.iter().any(|p| p.acal_temp_is_175);
                    let acal_temp_lbl = if uses_175 {
                        "CAL? 175 ACAL DCV Temp"
                    } else {
                        "CAL? 176 ACAL Ohms Temp"
                    };
                    let acal_temp_short = if uses_175 { "CAL? 175" } else { "CAL? 176" };
                    let modal_s = format!(
                        "Modal {:.1}°C ({:.1}..{:.1}°C, {:.2} K p-p)",
                        tt.modal_c, tt.min_c, tt.max_c, tt.pk_to_pk_c
                    );
                    let mut bl_leg: Vec<(LegendGlyph, String)> =
                        vec![(LegendGlyph::Cross(purple_temp), "TEMP? (°C)".into())];
                    if !deep.points.is_empty() {
                        bl_leg.push((LegendGlyph::DottedLine(purple_temp), modal_s));
                    }
                    if has_acal_temp {
                        bl_leg.push((LegendGlyph::SolidLine(pal.pass), acal_temp_lbl.into()));
                    }
                    let bl_refs: Vec<(LegendGlyph, &str)> =
                        bl_leg.iter().map(|(g, s)| (*g, s.as_str())).collect();
                    draw_external_legend(ui, pal, &bl_refs);

                    let temp_pts: Vec<[f64; 2]> =
                        deep.points.iter().map(|p| [pt_x(p), p.temp_c]).collect();
                    let t176_pts: Vec<[f64; 2]> = deep
                        .points
                        .iter()
                        .filter_map(|p| Some([pt_x(p), p.acal_temp_176_c?]))
                        .collect();

                    set_plot_x_link_group(ui.ctx(), "xdevs_2x2_bl_temp", x_link);
                    let plot_resp = with_subtle_plot_grid(ui, pal, |ui| {
                        configure_time_axis_plot(
                            interactive_plot("xdevs_2x2_bl_temp", nonce)
                                .height(row_plot_h_bl)
                                .y_axis_label("TEMP? (°C)")
                                .y_grid_spacer(bounded_dynamic_y_grid_spacer(row_plot_h_bl, None))
                                .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                .y_axis_min_width(if y_mode.absolute_mode { 76.0 } else { 52.0 })
                                .link_axis(x_link, [true, false]),
                            time_mode,
                            x_span_secs,
                            None,
                        )
                        .show(ui, |plot_ui| {
                            apply_time_axis_plot_zoom_and_bounds(
                                plot_ui,
                                "xdevs_2x2_bl_temp",
                                nonce,
                                time_mode,
                                fallback_x,
                                (
                                    (tt.min_c - 0.5).min(tt.modal_c - 0.8),
                                    (tt.max_c + 0.5).max(tt.modal_c + 0.8),
                                ),
                                preset_x,
                                None,
                            );
                            if !temp_pts.is_empty() {
                                plot_ui.hline(
                                    HLine::new(tt.modal_c)
                                        .color(purple_temp.gamma_multiply(0.75))
                                        .style(LineStyle::Dotted { spacing: 4.5 }),
                                );
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&temp_pts, 400))
                                        .name("TEMP?")
                                        .color(purple_temp.gamma_multiply(0.60))
                                        .width(1.3_f32),
                                );
                                let stride = (temp_pts.len() / 160).max(1);
                                let cross_pts: Vec<[f64; 2]> =
                                    temp_pts.iter().step_by(stride).copied().collect();
                                plot_ui.points(
                                    Points::new(cross_pts)
                                        .name("TEMP? (°C)")
                                        .color(purple_temp)
                                        .radius(4.2_f32)
                                        .shape(MarkerShape::Cross),
                                );
                            }
                            if !t176_pts.is_empty() {
                                plot_ui.line(
                                    Line::new(decimate_minmax_pts(&t176_pts, 400))
                                        .name(acal_temp_short)
                                        .color(pal.pass)
                                        .width(1.6_f32),
                                );
                            }

                            let mut snap_list = vec![SnapSeries {
                                name: "TEMP? (°C)",
                                points: &temp_pts,
                                color: purple_temp,
                            }];
                            if !t176_pts.is_empty() {
                                snap_list.push(SnapSeries {
                                    name: acal_temp_lbl,
                                    points: &t176_pts,
                                    color: pal.pass,
                                });
                            }
                            time_cursor(plot_ui);
                            snap_plot_cursor(plot_ui, pal, &snap_list)
                        })
                    });
                    if let Some(act) = handle_graph_point_context_menu(
                        &plot_resp.response,
                        pal,
                        plot_resp.inner.as_ref(),
                        |snap| {
                            resolve_cal72_context_target(
                                slots_ref,
                                snap,
                                time_mode,
                                false,
                                Some(slot_idx),
                            )
                        },
                    ) {
                        *pending_ctx.borrow_mut() = Some(act);
                    }
                    draw_plot_reset_zoom_button(
                        ui,
                        pal,
                        &plot_resp.response,
                        "xdevs_2x2_bl_temp",
                        nonce,
                    );
                    show_snapped_hover_tooltip(plot_resp.response, pal, plot_resp.inner, |x, y| {
                        let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                            time_mode,
                            x,
                            origin_unix,
                        );
                        format!(
                            "{} (Elapsed {})\nTEMP? = {y:.2} °C",
                            pandora_core::format_utc_timestamp_full(ts_u),
                            pandora_core::format_elapsed_engineering(el_s)
                        )
                    });
                    crate::theme::resizable_chart_handle(
                        ui,
                        "xdevs_2x2_bl_temp",
                        row_plot_h_def,
                        130.0,
                        900.0,
                        pal,
                    );
                });
        };

        render_tl(ui);
        ui.add_space(if compact { 2.0 } else { 7.0 });
        render_bl(ui);
        ui.add_space(7.0);
        Self::show_normalized_drift_kpi_strip(app, ui, pal, deep);
        ui.add_space(7.0);

        let mut render_br = |ui_br: &mut egui::Ui| {
            // [1, 1] Bottom-Right: LTZ1000 & 40 kΩ Reference Stability | Allan σy(τ) | OLS Residuals
            Frame::NONE
                .fill(pal.card_alt_bg)
                .stroke(Stroke::new(1.0_f32, pal.border))
                .corner_radius(CornerRadius::same(7))
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui_br, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        let sub_title = match app.cal72_bottom_right_chart {
                            0 => "LTZ1000 & 40 kΩ Reference Stability",
                            1 => "Log-Log Allan σy(τ)",
                            2 => "OLS Residuals",
                            _ => "Lab Ambient THP vs Stability",
                        };
                        ui.label(
                            RichText::new(format!("{meter_hdr} — {sub_title}"))
                                .size(12.6)
                                .strong()
                                .color(pal.table_chart_title),
                        );
                        ui.separator();
                        ui.selectable_value(&mut app.cal72_bottom_right_chart, 0, "Ref");
                        ui.selectable_value(&mut app.cal72_bottom_right_chart, 1, "Allan");
                        ui.selectable_value(&mut app.cal72_bottom_right_chart, 2, "Resid");
                        ui.selectable_value(&mut app.cal72_bottom_right_chart, 3, "THP");
                    });

                    match app.cal72_bottom_right_chart {
                        0 => {
                            let ltz_lbl = deep
                                .ltz_drift_ppm_per_year
                                .map(|y| format!("CAL? 2,1 LTZ 7V ({y:+.2} ppm/yr)"))
                                .unwrap_or_else(|| "CAL? 2,1 LTZ 7V".into());
                            let r40_lbl = deep
                                .r40k_drift_ppm_per_year
                                .map(|y| format!("CAL? 1,1 40 kΩ ({y:+.2} ppm/yr)"))
                                .unwrap_or_else(|| "CAL? 1,1 40 kΩ".into());
                            let br_leg = [
                                (LegendGlyph::FilledDiamond(red_ltz), ltz_lbl.as_str()),
                                (LegendGlyph::FilledCircle(pal.pass), r40_lbl.as_str()),
                            ];
                            draw_external_legend(ui, pal, &br_leg);

                            let ltz_pts: Vec<[f64; 2]> = deep
                                .points
                                .iter()
                                .filter_map(|p| Some([pt_x(p), p.ltz_shift_ppm?]))
                                .collect();
                            let r40_pts: Vec<[f64; 2]> = deep
                                .points
                                .iter()
                                .filter_map(|p| Some([pt_x(p), p.r40k_shift_ppm?]))
                                .collect();
                            let mut ry0 = -0.2_f64;
                            let mut ry1 = 0.2_f64;
                            for p in &deep.points {
                                let lv = p.ltz_shift_ppm.unwrap_or(0.0);
                                let rv = p.r40k_shift_ppm.unwrap_or(0.0);
                                ry0 = ry0.min(lv).min(rv);
                                ry1 = ry1.max(lv).max(rv);
                            }
                            let rpad = ((ry1 - ry0) * 0.16).max(0.08);

                            set_plot_x_link_group(ui.ctx(), "xdevs_2x2_br_refs", x_link);
                            let plot_resp = with_subtle_plot_grid(ui, pal, |ui| {
                                configure_time_axis_plot(
                                    interactive_plot("xdevs_2x2_br_refs", nonce)
                                        .height(side_plot_h_br)
                                        .y_axis_label("Ref Relative Change (ppm)")
                                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(
                                            side_plot_h_br,
                                            None,
                                        ))
                                        .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                        .y_axis_min_width(52.0)
                                        .link_axis(x_link, [true, false]),
                                    time_mode,
                                    x_span_secs,
                                    None,
                                )
                                    .show(ui, |plot_ui| {
                                        apply_time_axis_plot_zoom_and_bounds(
                                            plot_ui,
                                            "xdevs_2x2_br_refs",
                                            nonce,
                                            time_mode,
                                            fallback_x,
                                            (ry0 - rpad, ry1 + rpad),
                                            preset_x,
                                            preset_y,
                                        );
                                        plot_ui.hline(
                                            HLine::new(0.0)
                                                .color(pal.border_strong)
                                                .style(LineStyle::Dashed { length: 4.0 }),
                                        );
                                        if !ltz_pts.is_empty() {
                                            plot_ui.line(
                                                Line::new(decimate_minmax_pts(&ltz_pts, 300))
                                                    .name("CAL? 2,1 (7V LTZ)")
                                                    .color(red_ltz)
                                                    .width(1.7_f32),
                                            );
                                            let st = (ltz_pts.len() / 80).max(1);
                                            let dm: Vec<[f64; 2]> =
                                                ltz_pts.iter().step_by(st).copied().collect();
                                            plot_ui.points(
                                                Points::new(dm)
                                                    .color(red_ltz)
                                                    .radius(4.5_f32)
                                                    .shape(MarkerShape::Diamond),
                                            );
                                        }
                                        if !r40_pts.is_empty() {
                                            plot_ui.line(
                                                Line::new(decimate_minmax_pts(&r40_pts, 300))
                                                    .name("CAL? 1,1 (40 kΩ)")
                                                    .color(pal.pass)
                                                    .width(1.6_f32),
                                            );
                                            let st = (r40_pts.len() / 80).max(1);
                                            let cm: Vec<[f64; 2]> =
                                                r40_pts.iter().step_by(st).copied().collect();
                                            plot_ui.points(
                                                Points::new(cm)
                                                    .color(pal.pass)
                                                    .radius(3.4_f32)
                                                    .shape(MarkerShape::Circle),
                                            );
                                        }

                                        let mut snap_list = Vec::new();
                                        if !ltz_pts.is_empty() {
                                            snap_list.push(SnapSeries {
                                                name: "CAL? 2,1 LTZ1000 7V",
                                                points: &ltz_pts,
                                                color: red_ltz,
                                            });
                                        }
                                        if !r40_pts.is_empty() {
                                            snap_list.push(SnapSeries {
                                                name: "CAL? 1,1 40 kΩ",
                                                points: &r40_pts,
                                                color: pal.pass,
                                            });
                                        }
                                        snap_plot_cursor(plot_ui, pal, &snap_list)
                                    })
                            });
                            if let Some(act) = handle_graph_point_context_menu(
                                &plot_resp.response,
                                pal,
                                plot_resp.inner.as_ref(),
                                |snap| {
                                    resolve_cal72_context_target(
                                        slots_ref,
                                        snap,
                                        time_mode,
                                        false,
                                        Some(slot_idx),
                                    )
                                },
                            ) {
                                *pending_ctx.borrow_mut() = Some(act);
                            }
                            draw_plot_reset_zoom_button(
                                ui,
                                pal,
                                &plot_resp.response,
                                "xdevs_2x2_br_refs",
                                nonce,
                            );
                            show_snapped_hover_tooltip(
                                plot_resp.response,
                                pal,
                                plot_resp.inner,
                                |x, y| {
                                    let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                                        time_mode,
                                        x,
                                        origin_unix,
                                    );
                                    format!(
                                        "{} (Elapsed {})\nΔ = {y:+.4} ppm",
                                        pandora_core::format_utc_timestamp_full(ts_u),
                                        pandora_core::format_elapsed_engineering(el_s)
                                    )
                                },
                            );
                        }
                        1 => {
                            let br_leg = [
                                (LegendGlyph::SolidLine(unit_col), "Temp-Norm σy(τ)"),
                                (
                                    LegendGlyph::DottedLine(unit_col),
                                    "Raw σy(τ) + 95% χ² Whiskers",
                                ),
                            ];
                            draw_external_legend(ui, pal, &br_leg);
                            Self::render_allan_plot(
                                ui,
                                pal,
                                unit_col,
                                deep,
                                "xdevs_2x2_br_allan",
                                nonce,
                                side_plot_h_br,
                            );
                        }
                        2 => {
                            let res_rms = deep.drift.bivariate_residual_rms_ppm.unwrap_or(0.0);
                            let rms_lbl = format!(
                                "OLS Residual (RMS={res_rms:.4} ppm, DW={})",
                                deep.drift
                                    .durbin_watson
                                    .map(|v| format!("{v:.2}"))
                                    .unwrap_or_else(|| "—".into())
                            );
                            let br_leg = [
                                (LegendGlyph::SolidLine(unit_col), rms_lbl.as_str()),
                                (LegendGlyph::DottedLine(pal.weak), "±2σ Band"),
                            ];
                            draw_external_legend(ui, pal, &br_leg);

                            let res_pts: Vec<[f64; 2]> = deep
                                .points
                                .iter()
                                .map(|p| [pt_x(p), p.ols_residual_ppm])
                                .collect();
                            let max_abs_r =
                                res_pts.iter().map(|p| p[1].abs()).fold(0.0_f64, f64::max);
                            let bound_r = (res_rms * 3.0).max(max_abs_r * 1.15).max(0.15);

                            set_plot_x_link_group(ui.ctx(), "xdevs_2x2_br_resid", x_link);
                            let plot_resp = with_subtle_plot_grid(ui, pal, |ui| {
                                configure_time_axis_plot(
                                    interactive_plot("xdevs_2x2_br_resid", nonce)
                                        .height(side_plot_h_br)
                                        .y_axis_label("Residual (ppm)")
                                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(
                                            side_plot_h_br,
                                            None,
                                        ))
                                        .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                        .y_axis_min_width(52.0)
                                        .link_axis(x_link, [true, false]),
                                    time_mode,
                                    x_span_secs,
                                    None,
                                )
                                    .show(ui, |plot_ui| {
                                        apply_time_axis_plot_zoom_and_bounds(
                                            plot_ui,
                                            "xdevs_2x2_br_resid",
                                            nonce,
                                            time_mode,
                                            fallback_x,
                                            (-bound_r, bound_r),
                                            preset_x,
                                            preset_y,
                                        );
                                        plot_ui.hline(HLine::new(0.0).color(pal.border_strong));
                                        if res_rms > 1e-6 {
                                            plot_ui.hline(
                                                HLine::new(2.0 * res_rms)
                                                    .color(pal.weak)
                                                    .style(LineStyle::Dotted { spacing: 4.0 }),
                                            );
                                            plot_ui.hline(
                                                HLine::new(-2.0 * res_rms)
                                                    .color(pal.weak)
                                                    .style(LineStyle::Dotted { spacing: 4.0 }),
                                            );
                                        }
                                        if !res_pts.is_empty() {
                                            plot_ui.line(
                                                Line::new(decimate_minmax_pts(&res_pts, 400))
                                                    .color(unit_col.gamma_multiply(0.78))
                                                    .width(1.4_f32),
                                            );
                                            plot_ui.points(
                                                Points::new(
                                                    super::cal72_monitor::sample_marker_points(
                                                        &res_pts, 200,
                                                    ),
                                                )
                                                .color(unit_col)
                                                .radius(2.8_f32)
                                                .shape(MarkerShape::Circle),
                                            );
                                        }

                                        snap_plot_cursor(
                                            plot_ui,
                                            pal,
                                            &[SnapSeries {
                                                name: "OLS Residual",
                                                points: &res_pts,
                                                color: unit_col,
                                            }],
                                        )
                                    })
                            });
                            if let Some(act) = handle_graph_point_context_menu(
                                &plot_resp.response,
                                pal,
                                plot_resp.inner.as_ref(),
                                |snap| {
                                    resolve_cal72_context_target(
                                        slots_ref,
                                        snap,
                                        time_mode,
                                        false,
                                        Some(slot_idx),
                                    )
                                },
                            ) {
                                *pending_ctx.borrow_mut() = Some(act);
                            }
                            draw_plot_reset_zoom_button(
                                ui,
                                pal,
                                &plot_resp.response,
                                "xdevs_2x2_br_resid",
                                nonce,
                            );
                            show_snapped_hover_tooltip(
                                plot_resp.response,
                                pal,
                                plot_resp.inner,
                                |x, y| {
                                    let (ts_u, el_s) = pandora_core::plot_x_to_timestamp_and_elapsed(
                                        time_mode,
                                        x,
                                        origin_unix,
                                    );
                                    format!(
                                        "{} (Elapsed {})\nResidual = {y:+.4} ppm",
                                        pandora_core::format_utc_timestamp_full(ts_u),
                                        pandora_core::format_elapsed_engineering(el_s)
                                    )
                                },
                            );
                        }
                        _ => {
                            let thp = &deep.thp;
                            let mut thp_ch = app.service_3458a.thp_chart_channel.min(2);
                            ui.horizontal_wrapped(|ui| {
                                ui.selectable_value(&mut thp_ch, 0, "Ambient °C");
                                ui.selectable_value(&mut thp_ch, 1, "Humidity %RH");
                                ui.selectable_value(&mut thp_ch, 2, "Pressure hPa");
                                if thp.has_any_data() && !thp.summary_verdict.is_empty() {
                                    ui.separator();
                                    ui.label(
                                        RichText::new(&thp.summary_verdict)
                                            .size(11.3)
                                            .color(pal.text_secondary),
                                    );
                                }
                            });
                            app.service_3458a.thp_chart_channel = thp_ch;

                            let (x_lbl, pts, slope_opt, r2_opt): (
                                &str,
                                Vec<[f64; 2]>,
                                Option<f64>,
                                Option<f64>,
                            ) = match thp_ch {
                                0 => (
                                    "Lab Ambient Temp (°C)",
                                    deep.points
                                        .iter()
                                        .filter_map(|p| {
                                            p.env_temp_c.map(|v| [v, p.time_detrended_ppm])
                                        })
                                        .collect(),
                                    thp.temp_slope_ppm_per_c,
                                    thp.temp_r2,
                                ),
                                1 => (
                                    "Lab Humidity (%RH)",
                                    deep.points
                                        .iter()
                                        .filter_map(|p| {
                                            p.env_rh_pct.map(|v| [v, p.time_detrended_ppm])
                                        })
                                        .collect(),
                                    thp.rh_slope_ppm_per_pct,
                                    thp.rh_r2,
                                ),
                                _ => (
                                    "Barometric Pressure (hPa)",
                                    deep.points
                                        .iter()
                                        .filter_map(|p| {
                                            p.env_pressure_hpa.map(|v| [v, p.time_detrended_ppm])
                                        })
                                        .collect(),
                                    thp.pressure_slope_ppm_per_hpa,
                                    thp.pressure_r2,
                                ),
                            };

                            if pts.is_empty() {
                                ui.add_space(12.0);
                                ui.label(
                                    RichText::new(
                                        "No LAN THP environmental readings recorded in this window. Enable the LAN THP Sensor in 'Meters & Schedule' to correlate lab °C / %RH / hPa with DMM stability.",
                                    )
                                    .size(12.0)
                                    .color(pal.text_muted),
                                );
                            } else {
                                let leg_txt = match (slope_opt, r2_opt) {
                                    (Some(s), Some(r2)) => {
                                        format!("Time-detrended Δppm ({s:+.4}, R²={r2:.2})")
                                    }
                                    _ => "Time-detrended Δppm vs Lab THP".to_string(),
                                };
                                draw_external_legend(
                                    ui,
                                    pal,
                                    &[(LegendGlyph::FilledCircle(pal.accent), leg_txt.as_str())],
                                );
                                let plt = interactive_plot("xdevs_2x2_br_thp", nonce)
                                    .height(side_plot_h_br)
                                    .x_axis_label(x_lbl)
                                    .y_axis_label("Time-Detrended Δ (ppm)")
                                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(
                                        side_plot_h_br,
                                        None,
                                    ))
                                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                    .show_axes(true)
                                    .show_grid(true);
                                let plot_resp = with_subtle_plot_grid(ui, pal, |ui| {
                                    plt.show(ui, |plot_ui| {
                                        crate::theme::apply_standalone_axis_locks(
                                            plot_ui,
                                            "xdevs_2x2_br_thp",
                                        );
                                        plot_ui.points(
                                            Points::new(PlotPoints::from(pts.clone()))
                                                .name("THP Stability")
                                                .color(pal.accent)
                                                .radius(3.8_f32),
                                        );
                                        if let Some(slope) = slope_opt {
                                            let mean_x = pts.iter().map(|p| p[0]).sum::<f64>()
                                                / (pts.len() as f64);
                                            let mean_y = pts.iter().map(|p| p[1]).sum::<f64>()
                                                / (pts.len() as f64);
                                            let min_x = pts
                                                .iter()
                                                .map(|p| p[0])
                                                .fold(f64::INFINITY, f64::min);
                                            let max_x = pts
                                                .iter()
                                                .map(|p| p[0])
                                                .fold(f64::NEG_INFINITY, f64::max);
                                            if (max_x - min_x) > 1e-6 {
                                                let line_pts = vec![
                                                    [min_x, mean_y + slope * (min_x - mean_x)],
                                                    [max_x, mean_y + slope * (max_x - mean_x)],
                                                ];
                                                plot_ui.line(
                                                    Line::new(PlotPoints::from(line_pts))
                                                        .name("THP OLS Fit")
                                                        .color(pal.weak)
                                                        .width(1.8_f32),
                                                );
                                            }
                                        }
                                        snap_plot_cursor(
                                            plot_ui,
                                            pal,
                                            &[SnapSeries {
                                                name: x_lbl,
                                                points: &pts,
                                                color: pal.accent,
                                            }],
                                        )
                                    })
                                });
                                draw_plot_reset_zoom_button(
                                    ui,
                                    pal,
                                    &plot_resp.response,
                                    "xdevs_2x2_br_thp",
                                    nonce,
                                );
                                show_snapped_hover_tooltip(
                                    plot_resp.response,
                                    pal,
                                    plot_resp.inner,
                                    |x, y| format!("{x_lbl} = {x:.3}\nDetrended Δ = {y:+.4} ppm"),
                                );
                            }
                        }
                    }
                    crate::theme::resizable_chart_handle(
                        ui,
                        "xdevs_2x2_br_panel",
                        side_plot_h_def,
                        130.0,
                        900.0,
                        pal,
                    );
                });
        };

        if ui.available_width() >= 1100.0 {
            ui.columns(2, |cols| {
                render_tr(&mut cols[0]);
                render_br(&mut cols[1]);
            });
        } else {
            render_tr(ui);
            ui.add_space(7.0);
            render_br(ui);
        }
        apply_graph_point_action(app, pending_ctx.into_inner());
    }

    // ========================================================================
    // TAB 2: Same-TEMP? Iso-Thermal Strata Tables + Thermal Hysteresis Loop
    // ========================================================================
    fn show_tab_strata_and_hysteresis(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let slot_label = app.cal72_slots[slot_idx].label.clone();
        let meter_hdr = Self::meter_chart_prefix(&slot_label, &deep.meter_id);
        let const_short = constant_short_title(&deep.active_constant_key);
        let tt = &deep.temp_trends;
        let nonce = app.cal72_plot_bounds_nonce;
        let (_, preset_y) = Self::active_preset_bounds(app);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "TEMP?: {:.1}..{:.1} °C ({:.2} °C p-p, σ={:.2} °C)  •  Modal: {:.1} °C  •  Sensor Lag: -{} cyc  •  Hysteresis Gap: {}",
                    tt.min_c,
                    tt.max_c,
                    tt.pk_to_pk_c,
                    tt.std_dev_c,
                    tt.modal_c,
                    tt.best_lag_samples,
                    tt.hysteresis_gap_ppm
                        .map(|h| format!("{h:+.3} ppm"))
                        .unwrap_or_else(|| "< 3 warm/cool steps".into()),
                ))
                .size(12.2)
                .color(pal.text_secondary),
            );
        });
        ui.add_space(5.0);

        let avail_h = remaining_viewport_height(ui).max(ui.available_height());
        let plot_h_def = (avail_h - 245.0).max(300.0);
        let plot_h = crate::theme::resizable_chart_height(
            ui,
            "deep_tempco_hysteresis_row",
            plot_h_def,
            140.0,
            900.0,
        );

        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(format!(
                    "{meter_hdr} — {const_short} Thermal Hysteresis Loop"
                ))
                .size(12.6)
                .strong()
                .color(pal.table_chart_title),
            );
            let hys_leg = [
                (LegendGlyph::FilledTriangle(pal.fail), "Warming (dT/dt > 0)"),
                (LegendGlyph::FilledCircle(pal.pass), "Cooling (dT/dt < 0)"),
                (LegendGlyph::DashedLine(pal.good), "Linear β₁ Fit"),
            ];
            draw_external_legend(&mut cols[0], pal, &hys_leg);

            let n_pts = deep.points.len();
            let mut dy_min = -0.2_f64;
            let mut dy_max = 0.2_f64;
            for p in &deep.points {
                dy_min = dy_min.min(p.time_detrended_ppm);
                dy_max = dy_max.max(p.time_detrended_ppm);
            }
            let dy_pad = ((dy_max - dy_min) * 0.15).max(0.06);
            let mut warm_pts = Vec::new();
            let mut cool_pts = Vec::new();
            let mut steady_pts = Vec::new();
            for p in &deep.points {
                let xy = [p.temp_c, p.time_detrended_ppm];
                if p.temp_rate_c_per_h >= 0.04 {
                    warm_pts.push(xy);
                } else if p.temp_rate_c_per_h <= -0.04 {
                    cool_pts.push(xy);
                } else {
                    steady_pts.push(xy);
                }
            }

            let hys_resp = with_subtle_plot_grid(&mut cols[0], pal, |ui| {
                interactive_plot("deep_tempco_hysteresis_plot", nonce)
                    .y_axis_label("Time-Detrended Δ ppm")
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(plot_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .y_axis_min_width(48.0)
                    .height(plot_h)
                    .x_axis_label("Internal Temperature TEMP? (°C)")
                    .show(ui, |plot_ui| {
                        apply_plot_zoom_and_preset_bounds(
                            plot_ui,
                            "deep_tempco_hysteresis_plot",
                            nonce,
                            (
                                (tt.min_c - 0.3).min(tt.modal_c - 0.5),
                                (tt.max_c + 0.3).max(tt.modal_c + 0.5),
                            ),
                            (dy_min - dy_pad, dy_max + dy_pad),
                            None,
                            preset_y,
                        );
                        if n_pts >= 2 {
                            let bands = 8usize.min(n_pts - 1);
                            for b_idx in 0..bands {
                                let i0 = (b_idx * (n_pts - 1)) / bands;
                                let i1 = (((b_idx + 1) * (n_pts - 1)) / bands).min(n_pts - 1);
                                if i1 > i0 {
                                    let seg: Vec<[f64; 2]> = deep.points[i0..=i1]
                                        .iter()
                                        .map(|p| [p.temp_c, p.time_detrended_ppm])
                                        .collect();
                                    let frac = (b_idx as f32 + 0.5) / (bands as f32);
                                    let seg_col = time_gradient_color(frac, pal.is_dark);
                                    plot_ui.line(
                                        Line::new(seg)
                                            .color(seg_col.gamma_multiply(0.72))
                                            .width(1.6_f32),
                                    );
                                }
                            }
                        }

                        if !warm_pts.is_empty() {
                            plot_ui.points(
                                Points::new(warm_pts.clone())
                                    .color(pal.fail)
                                    .radius(4.8_f32)
                                    .shape(MarkerShape::Up),
                            );
                        }
                        if !cool_pts.is_empty() {
                            plot_ui.points(
                                Points::new(cool_pts.clone())
                                    .color(pal.pass)
                                    .radius(4.8_f32)
                                    .shape(MarkerShape::Down),
                            );
                        }
                        if !steady_pts.is_empty() {
                            plot_ui.points(
                                Points::new(steady_pts.clone())
                                    .color(col)
                                    .radius(3.8_f32)
                                    .shape(MarkerShape::Circle),
                            );
                        }

                        if tt.pk_to_pk_c >= 0.15 && n_pts > 0 {
                            let ref_t = deep.drift.reference_temp_c;
                            let mean_y = deep
                                .points
                                .iter()
                                .map(|p| p.time_detrended_ppm)
                                .sum::<f64>()
                                / (n_pts as f64);
                            if let Some(beta) = deep.drift.tempco_ppm_per_c {
                                let mean_u =
                                    deep.points.iter().map(|p| p.temp_c - ref_t).sum::<f64>()
                                        / (n_pts as f64);
                                let c0 = mean_y - beta * mean_u;
                                let y_lo = c0 + beta * (tt.min_c - ref_t);
                                let y_hi = c0 + beta * (tt.max_c - ref_t);
                                plot_ui.line(
                                    Line::new(vec![[tt.min_c, y_lo], [tt.max_c, y_hi]])
                                        .color(pal.good)
                                        .width(2.0_f32)
                                        .style(LineStyle::Dashed { length: 6.0 }),
                                );
                            }
                        }

                        snap_plot_cursor(
                            plot_ui,
                            pal,
                            &[
                                SnapSeries {
                                    name: "Warming (dT/dt > 0)",
                                    points: &warm_pts,
                                    color: pal.fail,
                                },
                                SnapSeries {
                                    name: "Cooling (dT/dt < 0)",
                                    points: &cool_pts,
                                    color: pal.pass,
                                },
                                SnapSeries {
                                    name: "Quasi-Steady TEMP?",
                                    points: &steady_pts,
                                    color: col,
                                },
                            ],
                        )
                    })
            });
            let hys_ctx_action = handle_graph_point_context_menu(
                &hys_resp.response,
                pal,
                hys_resp.inner.as_ref(),
                |snap| {
                    resolve_cal72_context_target(
                        &app.cal72_slots,
                        snap,
                        app.graph_time_axis_mode,
                        true,
                        Some(slot_idx),
                    )
                },
            );
            apply_graph_point_action(app, hys_ctx_action);
            draw_plot_reset_zoom_button(
                &mut cols[0],
                pal,
                &hys_resp.response,
                "deep_tempco_hysteresis_plot",
                nonce,
            );
            show_snapped_hover_tooltip(hys_resp.response, pal, hys_resp.inner, |x, y| {
                format!("TEMP? = {x:.2} °C\nDetrended Δ = {y:+.4} ppm")
            });

            cols[1].label(
                RichText::new(format!(
                    "{meter_hdr} — Internal TEMP? Occupancy Distribution (0.5 °C Bins)"
                ))
                .size(12.6)
                .strong()
                .color(pal.table_chart_title),
            );
            let hist_leg = [(LegendGlyph::ShadedBand(col), "Session Share (%) per 0.5 °C")];
            draw_external_legend(&mut cols[1], pal, &hist_leg);

            let bars: Vec<Bar> = tt
                .histogram_bins
                .iter()
                .map(|b| {
                    Bar::new(b.bin_center_c, b.share_pct)
                        .width(0.48)
                        .fill(col.gamma_multiply(0.85))
                        .stroke(Stroke::new(1.0_f32, pal.border_strong))
                })
                .collect();
            let bin_pts: Vec<[f64; 2]> = tt
                .histogram_bins
                .iter()
                .map(|b| [b.bin_center_c, b.share_pct])
                .collect();
            let max_share = tt
                .histogram_bins
                .iter()
                .map(|b| b.share_pct)
                .fold(10.0_f64, f64::max);

            let hist_resp = with_subtle_plot_grid(&mut cols[1], pal, |ui| {
                interactive_plot("deep_temp_hist_plot", nonce)
                    .y_axis_label("Session Share (%)")
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(plot_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .height(plot_h)
                    .x_axis_label("TEMP? Bin Center (°C)")
                    .show(ui, |plot_ui| {
                        apply_plot_zoom_and_preset_bounds(
                            plot_ui,
                            "deep_temp_hist_plot",
                            nonce,
                            (
                                (tt.min_c - 0.5).min(tt.modal_c - 0.8),
                                (tt.max_c + 0.5).max(tt.modal_c + 0.8),
                            ),
                            (0.0, (max_share * 1.15).clamp(15.0, 105.0)),
                            None,
                            None,
                        );
                        if !bars.is_empty() {
                            plot_ui.bar_chart(BarChart::new(bars));
                        }
                        snap_plot_cursor(
                            plot_ui,
                            pal,
                            &[SnapSeries {
                                name: "0.5 °C TEMP? Occupancy Bin",
                                points: &bin_pts,
                                color: col,
                            }],
                        )
                    })
            });
            draw_plot_reset_zoom_button(
                &mut cols[1],
                pal,
                &hist_resp.response,
                "deep_temp_hist_plot",
                nonce,
            );
            show_snapped_hover_tooltip(hist_resp.response, pal, hist_resp.inner, |x, y| {
                format!("Bin Center = {x:.1} °C\nOccupancy = {y:.1} %")
            });
        });
        crate::theme::resizable_chart_handle(
            ui,
            "deep_tempco_hysteresis_row",
            plot_h_def,
            140.0,
            900.0,
            pal,
        );

        ui.add_space(7.0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(format!(
                    "Matched Environmental Records (TEMP? = {:.1} ± {:.2} °C — {} matches)",
                    deep.iso_thermal.target_temp_c,
                    deep.iso_thermal.tolerance_c,
                    deep.iso_thermal.matched_rows.len()
                ))
                .strong()
                .color(pal.table_chart_title),
            );
            cols[0].add_space(3.0);
            egui::Frame::NONE.show(&mut cols[0], |ui| {
                crate::theme::show_bidirectional_table(
                    ui,
                    "iso_matched_records_hscroll",
                    36.0,
                    80.0,
                    Some(150.0),
                    |ui, tbl_h| {
                        TableBuilder::new(ui)
                            .id_salt("iso_matched_records_tbl")
                            .striped(true)
                            .resizable(true)
                            .min_scrolled_height(80.0)
                            .max_scroll_height(tbl_h)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::initial(42.0))
                            .column(Column::initial(120.0))
                            .column(Column::initial(62.0))
                            .column(Column::initial(58.0))
                            .column(Column::initial(98.0))
                            .column(Column::initial(84.0))
                            .column(Column::remainder().at_least(90.0))
                            .header(24.0, |mut h| {
                                for title in [
                                    "#",
                                    "UTC Timestamp",
                                    "Span",
                                    "TEMP?",
                                    &const_short,
                                    "Δ First",
                                    "Seg Slope",
                                ] {
                                    h.col(|ui| {
                                        ui.label(
                                            RichText::new(title).strong().color(pal.text_secondary),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                let rows = &deep.iso_thermal.matched_rows;
                                body.rows(22.0, rows.len(), |mut row| {
                                    let r = &rows[row.index()];
                                    row.col(|ui| {
                                        ui.monospace(format!("{}", r.original_index + 1));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(
                                            r.timestamp_utc.format("%m-%d %H:%M").to_string(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!(
                                            "{:.2}d",
                                            r.hours_from_first_match / 24.0
                                        ));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.1}°C", r.temp_c));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.8}", r.cal72));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!(
                                            "{:+.3} ppm",
                                            r.delta_ppm_from_first_match
                                        ));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(
                                            r.step_ppm_per_day_from_prev
                                                .map(|s| format!("{s:+.3}/d"))
                                                .unwrap_or_else(|| "base".into()),
                                        );
                                    });
                                });
                            });
                    },
                );
            });

            cols[1].label(
                RichText::new(
                    "All Recurring Constant-TEMP? Strata (Click any band to inspect its records)",
                )
                .strong()
                .color(pal.table_chart_title),
            );
            cols[1].add_space(3.0);
            let mut pick_band_temp: Option<f64> = None;
            egui::Frame::NONE.show(&mut cols[1], |ui| {
                crate::theme::show_bidirectional_table(
                    ui,
                    "iso_bands_summary_hscroll",
                    36.0,
                    80.0,
                    Some(150.0),
                    |ui, tbl_h| {
                        TableBuilder::new(ui)
                            .id_salt("iso_bands_summary_tbl")
                            .striped(true)
                            .resizable(true)
                            .sense(egui::Sense::click())
                            .min_scrolled_height(80.0)
                            .max_scroll_height(tbl_h)
                            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                            .column(Column::initial(74.0))
                            .column(Column::initial(54.0))
                            .column(Column::initial(72.0))
                            .column(Column::initial(92.0))
                            .column(Column::initial(106.0))
                            .column(Column::remainder().at_least(72.0))
                            .header(24.0, |mut h| {
                                for title in [
                                    "TEMP? Band",
                                    "Count",
                                    "Span",
                                    "Net Δ ppm",
                                    "Iso Slope",
                                    "Fit R²",
                                ] {
                                    h.col(|ui| {
                                        ui.label(
                                            RichText::new(title).strong().color(pal.text_secondary),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                let bands = &deep.iso_thermal.recurring_bands;
                                body.rows(22.0, bands.len(), |mut row| {
                                    let b = &bands[row.index()];
                                    let is_cur = (b.center_temp_c - deep.iso_thermal.target_temp_c)
                                        .abs()
                                        < 0.04;
                                    row.set_selected(is_cur);
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.1} °C", b.center_temp_c));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{}", b.sample_count));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.2} d", b.span_hours / 24.0));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:+.3} ppm", b.net_delta_ppm));
                                    });
                                    row.col(|ui| {
                                        let txt = b
                                            .ols_drift_ppm_per_day
                                            .map(|s| format!("{s:+.3} ppm/d"))
                                            .unwrap_or_else(|| "—".into());
                                        ui.monospace(txt);
                                    });
                                    row.col(|ui| {
                                        ui.monospace(
                                            b.r2.map(|r| format!("{r:.3}"))
                                                .unwrap_or_else(|| "—".into()),
                                        );
                                    });
                                    if row.response().clicked() {
                                        pick_band_temp = Some(b.center_temp_c);
                                    }
                                });
                            });
                    },
                );
            });
            if let Some(t_sel) = pick_band_temp {
                app.cal72_analyzer_spec.iso_target_temp_c = Some(t_sel);
            }
        });
    }

    // ========================================================================
    // TAB 3: Forward Drift Projections & Shaded Prediction Cones
    // ========================================================================
    fn show_tab_projections(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let slot_label = app.cal72_slots[slot_idx].label.clone();
        let meter_hdr = Self::meter_chart_prefix(&slot_label, &deep.meter_id);
        let const_short = constant_short_title(&deep.active_constant_key);
        let pr = &deep.projections;
        let thermal_guard = pr.lab_temp_guard_c * pr.used_tempco_ppm_per_c.abs();
        let time_mode = app.graph_time_axis_mode;
        let nonce = app.cal72_plot_bounds_nonce ^ ((time_mode.is_elapsed() as u64) << 40);
        let (preset_x, preset_y) = Self::active_preset_bounds(app);
        let origin_unix = deep
            .points
            .first()
            .map(|p| {
                pandora_core::datetime_to_unix_secs(p.timestamp_utc) - (p.hours * 3_600.0).max(0.0)
            })
            .unwrap_or_else(|| pandora_core::datetime_to_unix_secs(chrono::Utc::now()));
        let pt_x = |p: &pandora_core::WindowedPoint| -> f64 {
            if time_mode.is_timestamp() {
                pandora_core::datetime_to_unix_secs(p.timestamp_utc)
            } else {
                (p.hours * 3_600.0).max(0.0)
            }
        };

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{meter_hdr} — {const_short} 30-Day Forward Stability Forecast"
                ))
                .size(13.0)
                .strong()
                .color(pal.text_primary),
            );
            ui.separator();
            ui.label(
                RichText::new("Forecast Trend:")
                    .strong()
                    .color(pal.text_primary),
            );
            egui::ComboBox::from_id_salt("deep_forecast_trend_model_combo")
                .selected_text(app.cal72_analyzer_spec.forecast_model.label())
                .width(175.0)
                .show_ui(ui, |ui| {
                    for model in pandora_core::ForecastTrendModel::ALL {
                        ui.selectable_value(
                            &mut app.cal72_analyzer_spec.forecast_model,
                            model,
                            model.label(),
                        );
                    }
                });
        });
        let summary_line = if pr.model_summary.is_empty() {
            format!(
                "α = {:+.4} ± {:.4} ppm/d • Thermal Guard ±{:.3} ppm",
                pr.used_drift_ppm_per_day, pr.used_ci95_ppm_per_day, thermal_guard
            )
        } else {
            format!(
                "{} • Thermal Guard ±{:.3} ppm",
                pr.model_summary, thermal_guard
            )
        };
        ui.label(RichText::new(summary_line).size(11.8).color(pal.text_muted));

        let proj_leg = [
            (LegendGlyph::SolidLine(col), "Observed Temp-Corrected"),
            (LegendGlyph::DashedLine(col), "Forecast Trajectory"),
            (LegendGlyph::ShadedBand(col), "95% Stat Prediction Interval"),
            (LegendGlyph::ShadedBand(pal.weak), "95% Pred + ±ΔT Guard"),
            (
                LegendGlyph::DottedLine(pal.bad),
                "±2.60 ppm Opt 002 90d Spec",
            ),
        ];
        draw_external_legend(ui, pal, &proj_leg);

        let hist_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [pt_x(p), p.temp_normalized_ppm])
            .collect();
        let t_now_x = deep
            .points
            .last()
            .map(pt_x)
            .unwrap_or(if time_mode.is_timestamp() {
                origin_unix
            } else {
                0.0
            });
        let y_now = deep
            .points
            .last()
            .map(|p| p.temp_normalized_ppm)
            .unwrap_or(0.0);
        let proj_span_d = 30.0_f64;

        let mut mean_ray = Vec::with_capacity(pr.curve_30d.len().max(21));
        let mut inner_hi = Vec::with_capacity(pr.curve_30d.len().max(21));
        let mut inner_lo = Vec::with_capacity(pr.curve_30d.len().max(21));
        let mut outer_hi = Vec::with_capacity(pr.curve_30d.len().max(21));
        let mut outer_lo = Vec::with_capacity(pr.curve_30d.len().max(21));
        let mut proj_min_y = -2.8_f64;
        let mut proj_max_y = 2.8_f64;
        for p in &hist_pts {
            proj_min_y = proj_min_y.min(p[1]);
            proj_max_y = proj_max_y.max(p[1]);
        }
        if !pr.curve_30d.is_empty() {
            for pt in &pr.curve_30d {
                let x = t_now_x + pt.delta_days * 86_400.0;
                let ym = pt.predicted_ppm;
                let stat_b = pt.stat_ci95_ppm;
                let tot_b = pt.total_guard_ppm;
                proj_min_y = proj_min_y.min(ym - tot_b);
                proj_max_y = proj_max_y.max(ym + tot_b);
                mean_ray.push([x, ym]);
                inner_hi.push([x, ym + stat_b]);
                inner_lo.push([x, ym - stat_b]);
                outer_hi.push([x, ym + tot_b]);
                outer_lo.push([x, ym - tot_b]);
            }
        } else {
            for s in 0..=20 {
                let dt = proj_span_d * (s as f64 / 20.0);
                let x = t_now_x + dt * 86_400.0;
                let ym = y_now + pr.used_drift_ppm_per_day * dt;
                let stat_b = (pr.used_ci95_ppm_per_day * dt).abs();
                let tot_b = stat_b + thermal_guard;
                proj_min_y = proj_min_y.min(ym - tot_b);
                proj_max_y = proj_max_y.max(ym + tot_b);
                mean_ray.push([x, ym]);
                inner_hi.push([x, ym + stat_b]);
                inner_lo.push([x, ym - stat_b]);
                outer_hi.push([x, ym + tot_b]);
                outer_lo.push([x, ym - tot_b]);
            }
        }
        let proj_pad_y = ((proj_max_y - proj_min_y) * 0.10).max(0.2);

        let mut outer_poly = outer_hi.clone();
        outer_poly.extend(outer_lo.iter().rev().copied());
        let mut inner_poly = inner_hi.clone();
        inner_poly.extend(inner_lo.iter().rev().copied());

        let avail_h = remaining_viewport_height(ui).max(ui.available_height());
        let proj_plot_h_def = (avail_h - 235.0).max(300.0);
        let proj_plot_h = crate::theme::resizable_chart_height(
            ui,
            "deep_projection_cone_plot",
            proj_plot_h_def,
            140.0,
            900.0,
        );

        let proj_x0 = hist_pts.first().map(|p| p[0]).unwrap_or(t_now_x);
        let proj_x1 = t_now_x + proj_span_d * 86_400.0;
        let proj_span_secs = (proj_x1 - proj_x0).max(86_400.0);
        let proj_pad_x = proj_span_secs * 0.02;
        let proj_fallback_x = if time_mode.is_elapsed() {
            (0.0, proj_x1 + proj_pad_x)
        } else {
            (proj_x0 - proj_pad_x * 0.5, proj_x1 + proj_pad_x)
        };

        let proj_resp = with_subtle_plot_grid(ui, pal, |ui| {
            configure_time_axis_plot(
                interactive_plot("deep_projection_cone_plot", nonce)
                    .y_axis_label("Projected Δ ppm")
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(proj_plot_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .y_axis_min_width(50.0)
                    .height(proj_plot_h),
                time_mode,
                proj_span_secs,
                Some("Historical + 30-Day Forward Forecast"),
            )
            .show(ui, |plot_ui| {
                apply_time_axis_plot_zoom_and_bounds(
                    plot_ui,
                    "deep_projection_cone_plot",
                    nonce,
                    time_mode,
                    proj_fallback_x,
                    (proj_min_y - proj_pad_y, proj_max_y + proj_pad_y),
                    preset_x,
                    preset_y,
                );
                plot_ui.hline(
                    HLine::new(2.60)
                        .color(pal.bad.gamma_multiply(0.75))
                        .style(LineStyle::Dotted { spacing: 5.0 }),
                );
                plot_ui.hline(
                    HLine::new(-2.60)
                        .color(pal.bad.gamma_multiply(0.75))
                        .style(LineStyle::Dotted { spacing: 5.0 }),
                );
                plot_ui.vline(
                    VLine::new(t_now_x)
                        .color(pal.border_strong)
                        .style(LineStyle::Dashed { length: 4.0 }),
                );
                plot_ui.polygon(
                    Polygon::new(PlotPoints::from(outer_poly))
                        .fill_color(
                            pal.weak
                                .gamma_multiply(if pal.is_dark { 0.14 } else { 0.12 }),
                        )
                        .stroke(egui::Stroke::new(1.0_f32, pal.weak.gamma_multiply(0.65))),
                );
                plot_ui.polygon(
                    Polygon::new(PlotPoints::from(inner_poly))
                        .fill_color(col.gamma_multiply(if pal.is_dark { 0.22 } else { 0.18 }))
                        .stroke(egui::Stroke::new(0.8_f32, col.gamma_multiply(0.65))),
                );
                if !hist_pts.is_empty() {
                    plot_ui.line(
                        Line::new(decimate_minmax_pts(&hist_pts, 400))
                            .color(col)
                            .width(2.2_f32),
                    );
                }
                plot_ui.line(
                    Line::new(mean_ray.clone())
                        .color(col)
                        .width(2.0_f32)
                        .style(LineStyle::Dashed { length: 6.0 }),
                );

                snap_plot_cursor(
                    plot_ui,
                    pal,
                    &[
                        SnapSeries {
                            name: "Observed Temp-Corrected",
                            points: &hist_pts,
                            color: col,
                        },
                        SnapSeries {
                            name: "30-Day Forecast Trajectory",
                            points: &mean_ray,
                            color: col,
                        },
                    ],
                )
            })
        });
        draw_plot_reset_zoom_button(
            ui,
            pal,
            &proj_resp.response,
            "deep_projection_cone_plot",
            nonce,
        );
        show_snapped_hover_tooltip(proj_resp.response, pal, proj_resp.inner, |x, y| {
            let (ts_u, el_s) =
                pandora_core::plot_x_to_timestamp_and_elapsed(time_mode, x, origin_unix);
            format!(
                "{} (Elapsed {})\nΔ = {y:+.4} ppm",
                pandora_core::format_utc_timestamp_full(ts_u),
                pandora_core::format_elapsed_engineering(el_s)
            )
        });
        crate::theme::resizable_chart_handle(
            ui,
            "deep_projection_cone_plot",
            proj_plot_h_def,
            140.0,
            900.0,
            pal,
        );

        ui.add_space(7.0);
        ui.columns(2, |cols| {
            cols[0].push_id("deep_horizons_col_scope_v2", |ui| {
                ui.label(
                    RichText::new("Cumulative Forecast Horizons (+1d to +1 Year)")
                        .strong()
                        .color(pal.table_chart_title),
                );
                crate::theme::show_bidirectional_table(
                    ui,
                    "deep_horizons_hscroll_v2",
                    36.0,
                    80.0,
                    Some(240.0),
                    |ui, tbl_h| {
                        TableBuilder::new(ui)
                            .id_salt("deep_horizons_tbl_v2")
                            .striped(true)
                            .resizable(true)
                            .min_scrolled_height(80.0)
                            .max_scroll_height(tbl_h)
                            .column(Column::initial(160.0))
                            .column(Column::initial(88.0))
                            .column(Column::initial(92.0))
                            .column(Column::initial(100.0))
                            .column(Column::remainder().at_least(110.0))
                            .header(24.0, |mut h| {
                                for title in [
                                    "Horizon",
                                    "Δ From Now",
                                    "±95% Pred",
                                    "Worst w/ ±ΔT",
                                    &format!("Proj. {const_short}"),
                                ] {
                                    h.col(|ui| {
                                        ui.label(
                                            RichText::new(title).strong().color(pal.text_secondary),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, pr.horizons.len(), |mut row| {
                                    let r = &pr.horizons[row.index()];
                                    row.col(|ui| {
                                        ui.label(RichText::new(&r.label).strong());
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:+.2} ppm", r.delta_from_now_ppm));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("±{:.2} ppm", r.stat_ci95_ppm));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!(
                                            "±{:.2} ppm",
                                            r.worst_case_with_temp_guard_ppm
                                        ));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.8}", r.projected_cal72));
                                    });
                                });
                            });
                    },
                );
            });

            cols[1].push_id("deep_budgets_col_scope_v2", |ui| {
                ui.label(
                    RichText::new("Time to Consume 3458A Metrology Budgets (Point & 95% CI)")
                        .strong()
                        .color(pal.table_chart_title),
                );
                crate::theme::show_bidirectional_table(
                    ui,
                    "deep_budgets_hscroll_v2",
                    36.0,
                    80.0,
                    Some(240.0),
                    |ui, tbl_h| {
                        TableBuilder::new(ui)
                            .id_salt("deep_budgets_tbl_v2")
                            .striped(true)
                            .resizable(true)
                            .min_scrolled_height(80.0)
                            .max_scroll_height(tbl_h)
                            .column(Column::initial(310.0))
                            .column(Column::initial(64.0))
                            .column(Column::initial(106.0))
                            .column(Column::remainder().at_least(140.0))
                            .header(24.0, |mut h| {
                                for title in
                                    ["Metrology Budget", "Limit", "95% CI Range", "Hold Status"]
                                {
                                    h.col(|ui| {
                                        ui.label(
                                            RichText::new(title).strong().color(pal.text_secondary),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, pr.budgets.len(), |mut row| {
                                    let b = &pr.budgets[row.index()];
                                    row.col(|ui| {
                                        ui.label(&b.budget_name);
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("±{:.2}", b.limit_ppm));
                                    });
                                    row.col(|ui| {
                                        let ci_str = match (b.days_ci_low, b.days_ci_high) {
                                            (Some(lo), Some(hi)) => format!("{lo:.1}..{hi:.1} d"),
                                            (Some(lo), None) => format!("{lo:.1}..∞ d"),
                                            _ => "∞".into(),
                                        };
                                        ui.monospace(ci_str);
                                    });
                                    row.col(|ui| {
                                        let c = match b.days_to_reach {
                                            Some(d) if d < 7.0 => pal.bad,
                                            Some(d) if d < 30.0 => pal.weak,
                                            _ => pal.good,
                                        };
                                        ui.label(RichText::new(&b.status_note).color(c).strong());
                                    });
                                });
                            });
                    },
                );
            });
        });
    }

    fn render_allan_plot(
        ui: &mut egui::Ui,
        pal: &Palette,
        col: Color32,
        deep: &DeepSlotAnalysis,
        id_str: &'static str,
        nonce: u64,
        height: f32,
    ) {
        let st = &deep.stability;
        let valid_strides: Vec<&pandora_core::AllanStridePoint> = st
            .allan_strides
            .iter()
            .filter(|a| {
                a.tau_hours.is_finite()
                    && a.raw_allan_ppm.is_finite()
                    && a.temp_norm_allan_ppm.is_finite()
                    && a.norm_ci_low_ppm.is_finite()
                    && a.norm_ci_high_ppm.is_finite()
            })
            .collect();
        let raw_ll: Vec<[f64; 2]> = valid_strides
            .iter()
            .map(|a| {
                [
                    a.tau_hours.max(1e-3).log10(),
                    a.raw_allan_ppm.max(1e-5).log10(),
                ]
            })
            .collect();
        let norm_ll: Vec<[f64; 2]> = valid_strides
            .iter()
            .map(|a| {
                [
                    a.tau_hours.max(1e-3).log10(),
                    a.temp_norm_allan_ppm.max(1e-5).log10(),
                ]
            })
            .collect();
        let ((ax0, ax1), (ay0, ay1)) = if valid_strides.is_empty() {
            ((0.0, 2.5), (-3.0, 0.0))
        } else {
            let mut lx0 = f64::INFINITY;
            let mut lx1 = f64::NEG_INFINITY;
            let mut ly0 = f64::INFINITY;
            let mut ly1 = f64::NEG_INFINITY;
            for a in &valid_strides {
                let lx = a.tau_hours.max(1e-3).log10();
                let lo = a.norm_ci_low_ppm.min(a.raw_allan_ppm).max(1e-5).log10();
                let hi = a.norm_ci_high_ppm.max(a.raw_allan_ppm).max(1e-5).log10();
                lx0 = lx0.min(lx);
                lx1 = lx1.max(lx);
                ly0 = ly0.min(lo);
                ly1 = ly1.max(hi);
            }
            crate::theme::sanitize_plot_bounds(
                (lx0 - 0.12, (lx1 + 0.12).max(lx0 + 0.3)),
                (ly0 - 0.18, (ly1 + 0.18).max(ly0 + 0.4)),
                false,
            )
        };

        let allan_resp = with_subtle_plot_grid(ui, pal, |ui| {
            interactive_plot(id_str, nonce)
                .y_axis_label("Allan σy(τ) ppm (Log Scale)")
                .y_grid_spacer(bounded_dynamic_y_grid_spacer(height, None))
                .y_axis_min_width(52.0)
                .height(height)
                .x_axis_label("Averaging Interval τ (Log Scale)")
                .x_axis_formatter(format_log10_tau_hours)
                .y_axis_formatter(format_log10_ppm)
                .show(ui, |plot_ui| {
                    apply_plot_zoom_and_preset_bounds(
                        plot_ui,
                        id_str,
                        nonce,
                        (ax0, ax1),
                        (ay0, ay1),
                        None,
                        None,
                    );
                    if valid_strides.is_empty() {
                        return None;
                    }

                    if let (Some(first), Some(last)) = (norm_ll.first(), norm_ll.last()) {
                        let dx = (last[0] - first[0]).max(0.2);
                        plot_ui.line(
                            Line::new(vec![first.to_owned(), [first[0] + dx, first[1] - 0.5 * dx]])
                                .name("τ^(-1/2) White Noise")
                                .color(pal.text_muted)
                                .width(1.2_f32)
                                .style(LineStyle::Dashed { length: 5.0 }),
                        );
                    }
                    if norm_ll.len() >= 2 {
                        let min_pt = norm_ll
                            .iter()
                            .copied()
                            .min_by(|a, b| a[1].total_cmp(&b[1]))
                            .unwrap();
                        let x_last = norm_ll.last().unwrap()[0];
                        if x_last > min_pt[0] + 0.05 {
                            let dx = x_last - min_pt[0];
                            plot_ui.line(
                                Line::new(vec![min_pt, [x_last, min_pt[1] + 0.5 * dx]])
                                    .name("τ^(+1/2) Rate Drift")
                                    .color(pal.weak.gamma_multiply(0.85))
                                    .width(1.2_f32)
                                    .style(LineStyle::Dotted { spacing: 4.0 }),
                            );
                        }
                    }

                    plot_ui.line(
                        Line::new(raw_ll.clone())
                            .name("Raw σy(τ)")
                            .color(col.gamma_multiply(0.48))
                            .width(1.5_f32)
                            .style(LineStyle::Dotted { spacing: 4.0 }),
                    );
                    plot_ui.line(
                        Line::new(norm_ll.clone())
                            .name("Temp-Norm σy(τ)")
                            .color(col)
                            .width(2.2_f32),
                    );

                    let mut hi_conf_pts = Vec::new();
                    let mut low_edf_pts = Vec::new();
                    for a in &valid_strides {
                        let x = a.tau_hours.max(1e-3).log10();
                        let y = a.temp_norm_allan_ppm.max(1e-5).log10();
                        let y_lo = a.norm_ci_low_ppm.max(1e-5).log10();
                        let y_hi = a.norm_ci_high_ppm.max(1e-5).log10();
                        let w_col = if a.reliable {
                            col.gamma_multiply(0.85)
                        } else {
                            col.gamma_multiply(0.40)
                        };
                        plot_ui.line(
                            Line::new(vec![[x, y_lo], [x, y_hi]])
                                .color(w_col)
                                .width(1.5_f32),
                        );
                        plot_ui.line(
                            Line::new(vec![[x - 0.025, y_lo], [x + 0.025, y_lo]])
                                .color(w_col)
                                .width(1.3_f32),
                        );
                        plot_ui.line(
                            Line::new(vec![[x - 0.025, y_hi], [x + 0.025, y_hi]])
                                .color(w_col)
                                .width(1.3_f32),
                        );
                        if a.reliable {
                            hi_conf_pts.push([x, y]);
                        } else {
                            low_edf_pts.push([x, y]);
                        }
                    }
                    if !hi_conf_pts.is_empty() {
                        plot_ui.points(Points::new(hi_conf_pts).color(col).radius(4.5_f32));
                    }
                    if !low_edf_pts.is_empty() {
                        plot_ui.points(
                            Points::new(low_edf_pts)
                                .color(col.gamma_multiply(0.55))
                                .filled(false)
                                .radius(4.5_f32),
                        );
                    }

                    snap_plot_cursor(
                        plot_ui,
                        pal,
                        &[
                            SnapSeries {
                                name: "Temp-Norm σy(τ)",
                                points: &norm_ll,
                                color: col,
                            },
                            SnapSeries {
                                name: "Raw σy(τ)",
                                points: &raw_ll,
                                color: col.gamma_multiply(0.65),
                            },
                        ],
                    )
                })
        });
        draw_plot_reset_zoom_button(ui, pal, &allan_resp.response, id_str, nonce);
        show_snapped_hover_tooltip(allan_resp.response, pal, allan_resp.inner, |lx, ly| {
            let tau_h = 10.0_f64.powf(lx);
            let sig = 10.0_f64.powf(ly);
            format!(
                "τ = {tau_h:.2} h ({:.2} d)\nσy(τ) = {sig:.4} ppm",
                tau_h / 24.0
            )
        });
    }

    // ========================================================================
    // TAB 4: True Log-Log Allan Deviation + Detrended Step-Jump Detector
    // ========================================================================
    fn show_tab_noise_allan_steps(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let slot_label = app.cal72_slots[slot_idx].label.clone();
        let meter_hdr = Self::meter_chart_prefix(&slot_label, &deep.meter_id);
        let const_short = constant_short_title(&deep.active_constant_key);
        let st = &deep.stability;
        let nonce = app.cal72_plot_bounds_nonce;
        let (preset_x, preset_y) = Self::active_preset_bounds(app);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "Cadence: {}  •  Detrended ACAL Floor: {} (Robust MAD: {})  •  Step Threshold: {}  •  40k Span: {}  •  7V Span: {}  •  Persistent Jumps: {}",
                    st.median_cadence_hours
                        .map(|h| format!("{h:.2} h"))
                        .unwrap_or_else(|| "—".into()),
                    st.acal_repeatability_floor_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "—".into()),
                    st.robust_acal_floor_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "—".into()),
                    st.step_threshold_ppm
                        .map(|v| format!("±{v:.2} ppm"))
                        .unwrap_or_else(|| "—".into()),
                    st.cal_40k_span_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "n/a".into()),
                    st.cal_7v_span_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "n/a".into()),
                    st.step_jumps.len(),
                ))
                .size(12.2)
                .color(pal.text_secondary),
            );
        });
        ui.add_space(6.0);

        let avail_h = remaining_viewport_height(ui).max(ui.available_height());
        let tab4_plot_h_def = (avail_h - 225.0).max(300.0);
        let tab4_plot_h = crate::theme::resizable_chart_height(
            ui,
            "deep_tab4_allan_step_row",
            tab4_plot_h_def,
            140.0,
            900.0,
        );

        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(format!("{meter_hdr} — {const_short} Log-Log Allan σy(τ)"))
                    .size(12.6)
                    .strong()
                    .color(pal.table_chart_title),
            );
            let allan_leg = [
                (LegendGlyph::SolidLine(col), "Temp-Norm σy(τ)"),
                (LegendGlyph::DottedLine(col), "Raw σy(τ)"),
                (LegendGlyph::DashedLine(pal.text_muted), "τ^(-1/2) White"),
                (LegendGlyph::DottedLine(pal.weak), "τ^(+1/2) Drift"),
            ];
            draw_external_legend(&mut cols[0], pal, &allan_leg);
            Self::render_allan_plot(
                &mut cols[0],
                pal,
                col,
                deep,
                "deep_allan_loglog_plot",
                nonce,
                tab4_plot_h,
            );

            let max_abs_inv = st
                .detrended_step_innovations
                .iter()
                .map(|&(_, inv)| inv.abs())
                .fold(0.0_f64, f64::max);
            let thresh_val = st.step_threshold_ppm.unwrap_or(0.65);
            let draw_thresh_lines = max_abs_inv >= 0.30 * thresh_val || !st.step_jumps.is_empty();
            cols[1].label(
                RichText::new(format!(
                    "{meter_hdr} — {const_short} Detrended Step Innovations"
                ))
                .size(12.6)
                .strong(),
            );
            let thr_lbl = format!("±{thresh_val:.2} ppm Jump Limit");
            let step_leg = [
                (LegendGlyph::SolidLine(col), "Step Innovation (ppm)"),
                (LegendGlyph::FilledDiamond(pal.bad), "Persistent Jump"),
                (LegendGlyph::DashedLine(pal.bad), thr_lbl.as_str()),
            ];
            draw_external_legend(&mut cols[1], pal, &step_leg);

            let time_mode = app.graph_time_axis_mode;
            let step_nonce = nonce ^ ((time_mode.is_elapsed() as u64) << 40);
            let origin_unix = deep
                .points
                .first()
                .map(|p| {
                    pandora_core::datetime_to_unix_secs(p.timestamp_utc)
                        - (p.hours * 3_600.0).max(0.0)
                })
                .unwrap_or_else(|| pandora_core::datetime_to_unix_secs(chrono::Utc::now()));
            let step_pts: Vec<[f64; 2]> = st
                .detrended_step_innovations
                .iter()
                .map(|&(h, inv)| {
                    [
                        pandora_core::elapsed_days_to_plot_x(
                            time_mode,
                            (h / 24.0).max(0.0),
                            origin_unix,
                        ),
                        inv,
                    ]
                })
                .collect();
            let flagged_pts: Vec<[f64; 2]> = st
                .step_jumps
                .iter()
                .map(|j| {
                    [
                        pandora_core::elapsed_days_to_plot_x(
                            time_mode,
                            (j.elapsed_hours / 24.0).max(0.0),
                            origin_unix,
                        ),
                        j.temp_adjusted_step_ppm,
                    ]
                })
                .collect();
            let x_min_s = step_pts
                .first()
                .map(|p| p[0])
                .unwrap_or(if time_mode.is_timestamp() {
                    origin_unix
                } else {
                    0.0
                });
            let x_max_s = step_pts.last().map(|p| p[0]).unwrap_or(x_min_s + 3_600.0);
            let step_span_secs = (x_max_s - x_min_s).max(60.0);
            let step_pad_x = (step_span_secs * 0.02).max(1.0);
            let step_fallback_x = if time_mode.is_elapsed() {
                (0.0, (x_max_s + step_pad_x).max(60.0))
            } else {
                (x_min_s - step_pad_x * 0.5, x_max_s + step_pad_x)
            };
            let y_lim_s = max_abs_inv.max(thresh_val * 0.5).max(0.1) * 1.2;

            let step_resp = with_subtle_plot_grid(&mut cols[1], pal, |ui| {
                configure_time_axis_plot(
                    interactive_plot("deep_step_diff_plot", step_nonce)
                        .y_axis_label("Detrended Step Δ ppm")
                        .y_grid_spacer(bounded_dynamic_y_grid_spacer(tab4_plot_h, None))
                        .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                        .y_axis_min_width(52.0)
                        .height(tab4_plot_h),
                    time_mode,
                    step_span_secs,
                    None,
                )
                .show(ui, |plot_ui| {
                    apply_time_axis_plot_zoom_and_bounds(
                        plot_ui,
                        "deep_step_diff_plot",
                        step_nonce,
                        time_mode,
                        step_fallback_x,
                        (-y_lim_s, y_lim_s),
                        preset_x,
                        preset_y,
                    );
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                    if draw_thresh_lines {
                        if let Some(th) = st.step_threshold_ppm {
                            plot_ui.hline(
                                HLine::new(th)
                                    .color(pal.bad)
                                    .style(LineStyle::Dashed { length: 6.0 }),
                            );
                            plot_ui.hline(
                                HLine::new(-th)
                                    .color(pal.bad)
                                    .style(LineStyle::Dashed { length: 6.0 }),
                            );
                        }
                    }
                    if !step_pts.is_empty() {
                        plot_ui.line(
                            Line::new(decimate_minmax_pts(&step_pts, 450))
                                .color(col)
                                .width(1.5_f32),
                        );
                        plot_ui.points(
                            Points::new(super::cal72_monitor::sample_marker_points(&step_pts, 200))
                                .color(col)
                                .radius(3.0_f32)
                                .shape(MarkerShape::Circle),
                        );
                    }
                    if !flagged_pts.is_empty() {
                        plot_ui.points(
                            Points::new(flagged_pts.clone())
                                .color(pal.bad)
                                .radius(6.2_f32)
                                .shape(MarkerShape::Diamond),
                        );
                    }

                    let mut snap_list = vec![SnapSeries {
                        name: "Detrended Step Innovation",
                        points: &step_pts,
                        color: col,
                    }];
                    if !flagged_pts.is_empty() {
                        snap_list.push(SnapSeries {
                            name: "Persistent Step Jump",
                            points: &flagged_pts,
                            color: pal.bad,
                        });
                    }
                    snap_plot_cursor(plot_ui, pal, &snap_list)
                })
            });
            draw_plot_reset_zoom_button(
                &mut cols[1],
                pal,
                &step_resp.response,
                "deep_step_diff_plot",
                step_nonce,
            );
            show_snapped_hover_tooltip(step_resp.response, pal, step_resp.inner, |x, y| {
                let (ts_u, el_s) =
                    pandora_core::plot_x_to_timestamp_and_elapsed(time_mode, x, origin_unix);
                format!(
                    "{} (Elapsed {})\nStep Δ = {y:+.4} ppm",
                    pandora_core::format_utc_timestamp_full(ts_u),
                    pandora_core::format_elapsed_engineering(el_s)
                )
            });
        });
        crate::theme::resizable_chart_handle(
            ui,
            "deep_tab4_allan_step_row",
            tab4_plot_h_def,
            140.0,
            900.0,
            pal,
        );

        ui.add_space(6.0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new("Verified Persistent Step Jumps (Gap-Filtered & Post-Step Verified)")
                    .strong()
                    .color(pal.table_chart_title),
            );
            if st.step_jumps.is_empty() {
                cols[0].label(
                    RichText::new(
                        "Zero persistent discrete step discontinuities detected in this window.",
                    )
                    .color(pal.good),
                );
            } else {
                crate::theme::show_bidirectional_table(
                    &mut cols[0],
                    "deep_step_jumps_hscroll",
                    36.0,
                    60.0,
                    Some(125.0),
                    |ui, tbl_h| {
                        TableBuilder::new(ui)
                            .id_salt("deep_step_jumps_tbl")
                            .striped(true)
                            .resizable(true)
                            .min_scrolled_height(60.0)
                            .max_scroll_height(tbl_h)
                            .column(Column::initial(46.0))
                            .column(Column::initial(114.0))
                            .column(Column::initial(64.0))
                            .column(Column::initial(92.0))
                            .column(Column::initial(96.0))
                            .column(Column::remainder().at_least(72.0))
                            .header(22.0, |mut h| {
                                for title in
                                    ["Row #", "UTC Time", "Day", "Raw Step", "Detrended", "z-MAD"]
                                {
                                    h.col(|ui| {
                                        ui.label(
                                            RichText::new(title).strong().color(pal.text_secondary),
                                        );
                                    });
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, st.step_jumps.len(), |mut row| {
                                    let j = &st.step_jumps[row.index()];
                                    row.col(|ui| {
                                        ui.monospace(format!("{}", j.original_index + 1));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(
                                            j.timestamp_utc.format("%m-%d %H:%M").to_string(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.2}d", j.elapsed_hours / 24.0));
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:+.2} ppm", j.raw_step_ppm));
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{:+.2} ppm",
                                                j.temp_adjusted_step_ppm
                                            ))
                                            .monospace()
                                            .color(pal.bad)
                                            .strong(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.monospace(format!("{:.1}σ", j.robust_z_score));
                                    });
                                });
                            });
                    },
                );
            }

            if !st.residual_acf.is_empty() {
                let acf_txt: Vec<String> = st
                    .residual_acf
                    .iter()
                    .take(6)
                    .map(|&(k, r)| format!("ρ({k})={r:+.2}"))
                    .collect();
                cols[0].add_space(4.0);
                cols[0].label(
                    RichText::new(format!(
                        "Residual Autocorrelation: {}",
                        acf_txt.join("  •  ")
                    ))
                    .monospace()
                    .size(12.0)
                    .color(pal.text_muted),
                );
            }

            cols[1].label(RichText::new("Expert Metrology Synthesis").strong());
            for note in &deep.expert_notes {
                cols[1].label(RichText::new(format!("• {note}")).size(12.2));
            }
        });
    }

    // ========================================================================
    // Built-in Cross-Platform File Browser Modal for WinGPIB / xDevs / CSVs
    // ========================================================================
    pub fn show_file_browser_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.cal72_file_browser_open {
            return;
        }

        let mut open = app.cal72_file_browser_open;
        let mut close_now = false;

        const IMP_W: f32 = 740.0;
        let imp_resp =
            egui::Window::new("Import External 3458A Log (WinGPIB / 3458a_diag / xDevs / CSV)")
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .default_width(IMP_W)
                .min_width(IMP_W)
                .max_width(IMP_W)
                .show(ctx, |ui| {
                    ui.set_min_width(IMP_W);
                    ui.set_max_width(IMP_W);
                    ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Source Log Format:").strong());
                    egui::ComboBox::from_id_salt("modal_imp_fmt")
                        .selected_text(app.cal72_import_format.menu_label())
                        .width(290.0)
                        .show_ui(ui, |ui| {
                            for fmt in [
                                ExternalLogFormat::AutoDetect,
                                ExternalLogFormat::IanJohnstonWinGpib,
                                ExternalLogFormat::Tin3458aDiag,
                                ExternalLogFormat::XdevsX18Dsv,
                                ExternalLogFormat::XdevsLegacyKeyValDsv,
                                ExternalLogFormat::TestController,
                                ExternalLogFormat::GenericDelimited,
                            ] {
                                ui.selectable_value(
                                    &mut app.cal72_import_format,
                                    fmt,
                                    fmt.menu_label(),
                                );
                            }
                        });
                    if ui
                        .button("Save Example Template")
                        .on_hover_text("Writes a sample template file for the selected format into your CSV folder")
                        .clicked()
                    {
                        let fmt = app.cal72_import_format;
                        app.save_import_format_template(fmt);
                    }
                });
                ui.add_space(4.0);
                if !app.cal72_slots.is_empty()
                    && app.cal72_import_slot_idx >= app.cal72_slots.len()
                {
                    app.cal72_import_slot_idx = 0;
                }
                ui.horizontal(|ui| {
                    if ui.button("Up Dir").clicked() {
                        if let Some(parent) = app.cal72_browser_dir.parent() {
                            app.cal72_browser_dir = parent.to_path_buf();
                        }
                    }
                    if ui.button("Workspace Root").clicked() {
                        if let Ok(cwd) = std::env::current_dir() {
                            app.cal72_browser_dir = cwd;
                        }
                    }
                    let temp_sub = std::env::current_dir()
                        .unwrap_or_else(|_| PathBuf::from("."))
                        .join("temp");
                    if temp_sub.is_dir() && ui.button("./temp").clicked() {
                        app.cal72_browser_dir = temp_sub;
                    }
                    ui.label(
                        RichText::new(app.cal72_browser_dir.display().to_string())
                            .monospace()
                            .size(12.0)
                            .color(pal.text_secondary),
                    );
                });

                ui.add_space(4.0);
                ui.separator();

                #[derive(Clone)]
                struct CachedBrowserDir {
                    dir: PathBuf,
                    dirs: Vec<PathBuf>,
                    files: Vec<PathBuf>,
                }
                let dir_cache_id = egui::Id::new("cal72_file_browser_dir_cache");
                let mut force_refresh = false;
                ui.horizontal(|ui| {
                    if ui.small_button("Refresh Folder").clicked() {
                        force_refresh = true;
                    }
                });
                let cached = if !force_refresh {
                    ui.ctx()
                        .data_mut(|d| d.get_temp::<CachedBrowserDir>(dir_cache_id))
                        .filter(|c| c.dir == app.cal72_browser_dir)
                } else {
                    None
                };
                let (dirs, files) = if let Some(hit) = cached {
                    (hit.dirs, hit.files)
                } else {
                    let mut dirs = Vec::new();
                    let mut files = Vec::new();
                    if let Ok(rd) = std::fs::read_dir(&app.cal72_browser_dir) {
                        for entry in rd.flatten() {
                            let p = entry.path();
                            if p.is_dir() {
                                dirs.push(p);
                            } else if p.is_file() {
                                let ext = p
                                    .extension()
                                    .and_then(|e| e.to_str())
                                    .map(|s| s.to_ascii_lowercase())
                                    .unwrap_or_default();
                                if matches!(ext.as_str(), "csv" | "dsv" | "tsv" | "txt" | "log") {
                                    files.push(p);
                                }
                            }
                        }
                    }
                    dirs.sort();
                    files.sort();
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(
                            dir_cache_id,
                            CachedBrowserDir {
                                dir: app.cal72_browser_dir.clone(),
                                dirs: dirs.clone(),
                                files: files.clone(),
                            },
                        );
                    });
                    (dirs, files)
                };

                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .show(ui, |ui| {
                        for d in dirs {
                            let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("dir");
                            if ui
                                .selectable_label(false, format!("[DIR]  {name}"))
                                .clicked()
                            {
                                app.cal72_browser_dir = d;
                            }
                        }
                        for f in files {
                            let full_s = f.display().to_string();
                            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("file.csv");
                            let sel = app.cal72_import_path_text == full_s;
                            if ui.selectable_label(sel, format!("       {name}")).clicked() {
                                app.cal72_import_path_text = full_s;
                            }
                        }
                    });

                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Selected File:");
                    ui.add(
                        egui::TextEdit::singleline(&mut app.cal72_import_path_text)
                            .desired_width(490.0),
                    );
                });

                ui.add_space(4.0);
                if !app.cal72_slots.is_empty()
                    && app.cal72_import_slot_idx >= app.cal72_slots.len()
                {
                    app.cal72_import_slot_idx = 0;
                }
                ui.horizontal(|ui| {
                    let slot_lbl = app
                        .cal72_slots
                        .get(app.cal72_import_slot_idx)
                        .map(|s| s.label.clone())
                        .unwrap_or_else(|| "Slot 1".into());
                    egui::ComboBox::from_id_salt("modal_imp_slot")
                        .selected_text(format!("Target: {slot_lbl}"))
                        .width(195.0)
                        .show_ui(ui, |ui| {
                            for (i, s) in app.cal72_slots.iter().enumerate() {
                                ui.selectable_value(&mut app.cal72_import_slot_idx, i, &s.label);
                            }
                        });
                    ui.checkbox(&mut app.cal72_import_merge, "Merge with existing");

                    let can_imp = !app.cal72_import_path_text.trim().is_empty();
                    if ui
                        .add_enabled(can_imp, egui::Button::new("Import Only"))
                        .clicked()
                    {
                        let cfg = app.build_cal72_config();
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::ImportExternalCal72Log {
                                config: cfg,
                                slot_index: app.cal72_import_slot_idx,
                                external_path: PathBuf::from(app.cal72_import_path_text.trim()),
                                format: app.cal72_import_format,
                                merge_with_existing: app.cal72_import_merge,
                                start_session_after_import: false,
                            });
                        close_now = true;
                    }

                    let start_btn = egui::Button::new(
                        RichText::new("Import & Start Live Session")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.good);
                    if ui.add_enabled(can_imp, start_btn).clicked() {
                        if let Some(s) = app.cal72_slots.get_mut(app.cal72_import_slot_idx) {
                            s.enabled = true;
                        }
                        let cfg = app.build_cal72_config();
                        app.persist_local_state();
                        let _ = app
                            .channels
                            .cmd_tx
                            .send(EngineCommand::ImportExternalCal72Log {
                                config: cfg,
                                slot_index: app.cal72_import_slot_idx,
                                external_path: PathBuf::from(app.cal72_import_path_text.trim()),
                                format: app.cal72_import_format,
                                merge_with_existing: app.cal72_import_merge,
                                start_session_after_import: true,
                            });
                        close_now = true;
                    }
                });
            });
        if let Some(r) = imp_resp {
            app.last_modal_rects.insert("file_browser", r.response.rect);
        }

        if close_now {
            open = false;
        }
        app.cal72_file_browser_open = open;
    }

    fn show_tab_all_253_constants(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let Some(slot) = app.cal72_slots.get(slot_idx) else {
            return;
        };
        let slot_label = slot.label.clone();

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "All 253 HP 3458A U132 Calibration Constants (CAL? 1,1 .. CAL? 253,1) — {slot_label} [{}]",
                    deep.meter_id
                ))
                .size(13.0)
                .strong()
                .color(pal.text_primary),
            );
            ui.separator();
            ui.label(RichText::new("Search:").size(12.0).color(pal.text_secondary));
            ui.add(
                egui::TextEdit::singleline(&mut app.cal72_const_search_filter)
                    .hint_text("Index (1..253), name, ACAL DCV/OHMS/AC, SCAL...")
                    .desired_width(250.0),
            );
            if !app.cal72_const_search_filter.is_empty() && ui.small_button("Clear").clicked() {
                app.cal72_const_search_filter.clear();
            }
            ui.checkbox(&mut app.cal72_const_populated_only, "Recorded only");
        });
        ui.add_space(6.0);

        let q = app.cal72_const_search_filter.trim().to_ascii_lowercase();
        struct ConstRow {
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
            rows.push(ConstRow {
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

        let avail_h = (remaining_viewport_height(ui) - 36.0).max(320.0);
        let mut pick_key: Option<String> = None;

        crate::theme::show_bidirectional_table(
            ui,
            "deep_all_253_constants_hscroll",
            36.0,
            80.0,
            Some(avail_h),
            |ui, tbl_h| {
                TableBuilder::new(ui)
                    .id_salt("deep_all_253_constants_tbl")
                    .striped(true)
                    .resizable(true)
                    .min_scrolled_height(80.0)
                    .max_scroll_height(tbl_h)
                    .column(Column::initial(52.0))
                    .column(Column::initial(104.0))
                    .column(Column::initial(215.0))
                    .column(Column::initial(114.0))
                    .column(Column::initial(126.0))
                    .column(Column::initial(126.0))
                    .column(Column::initial(102.0))
                    .column(Column::initial(72.0))
                    .column(Column::remainder().at_least(130.0))
                    .header(25.0, |mut h| {
                        for col in [
                            "Index",
                            "HPL Query",
                            "Official Constant Name",
                            "Updated By",
                            "Baseline Value",
                            "Latest Value",
                            "Net Δ (ppm)",
                            "Samples",
                            "Inspect",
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
                        body.rows(23.0, rows.len(), |mut row| {
                            let r = &rows[row.index()];
                            let is_cur = deep.active_constant_key == r.canon_key;
                            row.col(|ui| {
                                ui.monospace(format!("{:>3}", r.idx));
                            });
                            row.col(|ui| {
                                let q_lbl = format!("CAL? {},1", r.idx);
                                if is_cur {
                                    ui.label(
                                        RichText::new(q_lbl).monospace().strong().color(pal.accent),
                                    );
                                } else {
                                    ui.monospace(q_lbl);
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
                                if ui.small_button("Plot in Analyzer ->").clicked() {
                                    pick_key = Some(r.canon_key.clone());
                                }
                            });
                        });
                    });
            },
        );

        if let Some(k) = pick_key {
            app.cal72_analyzer_spec.constant_key = k.clone();
            app.cal72_monitor_constant_key = k;
            app.cal72_analyzer_subtab = 0;
            app.reset_plot_zoom();
        }
    }
}

pub fn compute_deep_for_slot(app: &Cal5700App, slot_idx: usize) -> DeepSlotAnalysis {
    let slot = &app.cal72_slots[slot_idx];
    if slot.analysis.sample_count > slot.samples.len() {
        if let Some(full) = slot
            .csv_path
            .as_deref()
            .filter(|p| p.exists())
            .and_then(|p| pandora_core::load_slot_csv(p, &slot.slot_id).ok())
            .filter(|rows| !rows.is_empty())
        {
            let eff = if let Some(t_epoch) = slot.epoch_origin_utc {
                pandora_core::reanchor_samples_at_epoch_utc(&full, Some(t_epoch))
            } else if let Some(idx) = slot.epoch_origin_idx.filter(|&i| i > 0) {
                pandora_core::reanchor_samples_at_epoch(&full, Some(idx))
            } else {
                full
            };
            return analyze_slot_deep(&slot.slot_id, &eff, &app.cal72_analyzer_spec);
        }
    }
    let eff = slot.epoch_samples();
    analyze_slot_deep(&slot.slot_id, eff, &app.cal72_analyzer_spec)
}
