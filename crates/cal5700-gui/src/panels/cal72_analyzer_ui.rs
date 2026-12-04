//! Per-Unit HP/Agilent/Keysight 3458A Deep Stability & `U180` Analyzer UI (`3458aStudy`).
//! Provides:
//! - 1-click and custom `[t_start .. t_end]` window slicing + per-unit/all-unit baseline reset,
//! - Interactive Iso-Thermal ("Matched Environmental / Same TEMP?") record matcher & table,
//! - 4-way cross-checked Temperature-Normalized Drift comparison with Student-`t` / AR(1) HAC 95% CIs,
//!   `VIF` collinearity diagnostics, and `Durbin-Watson` / `AR(1) ρ₁` serial correlation readouts,
//! - Tab 1: Shaded 95% OLS Confidence Ribbon + Open Gold Iso-Thermal Rings + Cleveland Residual Plot,
//! - Tab 2: Time-Colored Hysteresis Trajectory (`▲` Warming / `▼` Cooling) + Parabolic `β₁ΔT + β₂ΔT²`
//!   Curve + Gap-Free `0.5 °C` Occupancy Histogram,
//! - Tab 3: Forward Drift Projections with Shaded 95% Prediction Interval & Thermal Guard Cones,
//! - Tab 4: True Log-Log Block-Averaged Allan Deviation `log10 σ_y(τ)` vs `log10 τ` with 95% `χ²`
//!   Confidence Whiskers, `τ⁻¹/²` White-Noise & `τ⁺¹/²` Drift Slope Guides, and Detrended Step-Jump
//!   Innovation Plot with `±Threshold` Detection Bands.

use crate::app::{Cal5700App, DriftLabSubView};
use crate::panels::cal72_monitor::Cal72MonitorPanel;
use crate::theme::{card_frame, decimate_minmax_pts, draw_pill, time_gradient_color, Palette};
use cal5700_core::{
    analyze_slot_deep, AnalysisWindowMode, DeepSlotAnalysis, EngineCommand, ExternalLogFormat,
    SN18A_MAX_DRIFT_PPM_PER_DAY,
};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{
    Bar, BarChart, GridMark, HLine, Legend, Line, LineStyle, MarkerShape, Plot, PlotPoints, Points,
    Polygon, VLine,
};
use std::ops::RangeInclusive;
use std::path::PathBuf;

pub struct Cal72AnalyzerPanel;

fn format_log10_tau_hours(mark: GridMark, _range: &RangeInclusive<f64>) -> String {
    let h = 10.0_f64.powf(mark.value);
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
    let v = 10.0_f64.powf(mark.value);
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

        let deep = app.get_or_compute_deep_analysis(slot_idx);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Self::show_analyzer_header_card(app, ui, pal, slot_idx, &deep);
                ui.add_space(7.0);

                Self::show_window_and_isothermal_bar(app, ui, pal, slot_idx, &deep);
                ui.add_space(7.0);

                Self::show_normalized_drift_kpi_strip(ui, pal, &deep);
                ui.add_space(7.0);

                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            0,
                            "1. Drift, 95% CI & Residuals",
                        );
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            1,
                            "2. Hysteresis Loop & Tempco",
                        );
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            2,
                            "3. Forecast Cone & Spec Budgets",
                        );
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            3,
                            "4. Log-Log Allan & Step Jumps",
                        );
                    });
                    ui.add_space(5.0);
                    ui.separator();
                    ui.add_space(5.0);

                    match app.cal72_analyzer_subtab {
                        0 => Self::show_tab_drift_and_isothermal(app, ui, pal, slot_idx, &deep),
                        1 => Self::show_tab_temp_trends(ui, pal, slot_idx, &deep),
                        2 => Self::show_tab_projections(ui, pal, slot_idx, &deep),
                        _ => Self::show_tab_noise_allan_steps(ui, pal, slot_idx, &deep),
                    }
                });
            });

        Self::show_file_browser_modal(app, ui.ctx(), pal);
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

                ui.separator();
                let (r, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 6.0, swatch);
                ui.heading(format!("Deep Stability Analyzer — {slot_label}"));

                let (v_fg, v_bg) =
                    Cal72MonitorPanel::verdict_colors(deep.drift.window_verdict, pal);
                draw_pill(ui, deep.drift.window_verdict.badge_text(), v_fg, v_bg);

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if slot_count > 1 {
                        if ui.small_button("Next Unit >").clicked() {
                            let nxt = (slot_idx + 1) % slot_count;
                            app.open_deep_analyzer(nxt);
                        }
                        if ui.small_button("< Prev Unit").clicked() {
                            let prv = (slot_idx + slot_count - 1) % slot_count;
                            app.open_deep_analyzer(prv);
                        }
                    }

                    // Per-unit fresh baseline control right inside the unit analyzer!
                    if !app.cal72_slots[slot_idx].samples.is_empty() {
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
                    }

                    ui.menu_button("Import Data v", |ui| {
                        for fmt in [
                            ExternalLogFormat::IanJohnstonWinGpib,
                            ExternalLogFormat::Tin3458aDiag,
                            ExternalLogFormat::XdevsX18Dsv,
                            ExternalLogFormat::TestController,
                            ExternalLogFormat::GenericDelimited,
                            ExternalLogFormat::AutoDetect,
                        ] {
                            if ui.button(fmt.menu_label()).clicked() {
                                app.cal72_import_slot_idx = slot_idx;
                                app.open_import_modal_for_format(fmt);
                                ui.close_menu();
                            }
                        }
                    });
                });
            });

            ui.add_space(3.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Instrument: {}  •  Window: {:.2}d .. {:.2}d ({} / {} samples, {:.1} h span)  •  Baseline CAL? 72: {:.8}  •  Latest: {:.8}",
                        deep.meter_id,
                        deep.window_start_hours / 24.0,
                        deep.window_end_hours / 24.0,
                        deep.points.len(),
                        deep.total_session_samples,
                        deep.window_span_hours,
                        deep.baseline_cal72,
                        deep.latest_cal72,
                    ))
                    .size(12.3)
                    .color(pal.text_secondary),
                );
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

    fn show_window_and_isothermal_bar(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let max_days = (deep.total_session_span_hours / 24.0).max(0.1);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Analysis Window:").strong());

                let is_full = matches!(
                    app.cal72_analyzer_spec.mode,
                    AnalysisWindowMode::FullSession
                );
                if ui.selectable_label(is_full, "Full Session").clicked() {
                    app.cal72_analyzer_spec.mode = AnalysisWindowMode::FullSession;
                }

                for (lbl, skip_h) in [
                    ("Skip 6h Soak", 6.0),
                    ("Skip 12h Soak", 12.0),
                    ("Skip 24h Soak", 24.0),
                ] {
                    let active = matches!(
                        app.cal72_analyzer_spec.mode,
                        AnalysisWindowMode::SkipInitialHours(h) if (h - skip_h).abs() < 0.01
                    );
                    if ui.selectable_label(active, lbl).clicked() {
                        app.cal72_analyzer_spec.mode = AnalysisWindowMode::SkipInitialHours(skip_h);
                    }
                }

                for (lbl, tr_h) in [
                    ("Last 24h", 24.0),
                    ("Last 7d", 168.0),
                    ("Last 10d (SN18A)", 240.0),
                ] {
                    let active = matches!(
                        app.cal72_analyzer_spec.mode,
                        AnalysisWindowMode::TrailingHours(h) if (h - tr_h).abs() < 0.01
                    );
                    if ui.selectable_label(active, lbl).clicked() {
                        app.cal72_analyzer_spec.mode = AnalysisWindowMode::TrailingHours(tr_h);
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
                }

                if is_custom {
                    ui.label("Start (d):");
                    let r1 = ui.add(
                        egui::DragValue::new(&mut app.cal72_custom_start_days)
                            .speed(0.05)
                            .range(0.0..=max_days)
                            .fixed_decimals(2),
                    );
                    ui.label("End (d):");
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
                    }
                }

                ui.separator();
                ui.checkbox(
                    &mut app.cal72_analyzer_spec.rezero_to_window_start,
                    "Re-zero Δppm at Window Start",
                );
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Match Same TEMP?:").strong());

                let auto_iso = app.cal72_analyzer_spec.iso_target_temp_c.is_none();
                if ui
                    .selectable_label(
                        auto_iso,
                        format!("Auto Best ({:.1} °C)", deep.iso_thermal.target_temp_c),
                    )
                    .clicked()
                {
                    app.cal72_analyzer_spec.iso_target_temp_c = None;
                }

                for band in deep.iso_thermal.recurring_bands.iter().take(4) {
                    let selected_chip = app
                        .cal72_analyzer_spec
                        .iso_target_temp_c
                        .is_some_and(|t| (t - band.center_temp_c).abs() < 0.04);
                    let chip_lbl = format!(
                        "{:.1} °C ({} pts, {:.1}d)",
                        band.center_temp_c,
                        band.sample_count,
                        band.span_hours / 24.0
                    );
                    if ui.selectable_label(selected_chip, chip_lbl).clicked() {
                        app.cal72_analyzer_spec.iso_target_temp_c = Some(band.center_temp_c);
                    }
                }

                ui.separator();
                ui.label("Band ±°C:");
                for (tol_lbl, tol_v) in [("±0.05", 0.055), ("±0.10", 0.105), ("±0.25", 0.255)] {
                    let sel = (app.cal72_analyzer_spec.iso_tolerance_c - tol_v).abs() < 0.01;
                    if ui.selectable_label(sel, tol_lbl).clicked() {
                        app.cal72_analyzer_spec.iso_tolerance_c = tol_v;
                    }
                }

                ui.separator();
                let modal_t = deep.temp_trends.modal_c;
                let ref_is_modal = app.cal72_analyzer_spec.reference_temp_c.is_none();
                ui.label("T_ref:");
                if ui
                    .selectable_label(ref_is_modal, format!("Modal ({modal_t:.1} °C)"))
                    .clicked()
                {
                    app.cal72_analyzer_spec.reference_temp_c = None;
                }
                let ref_is_iso = app
                    .cal72_analyzer_spec
                    .reference_temp_c
                    .is_some_and(|t| (t - deep.iso_thermal.target_temp_c).abs() < 0.04);
                if ui
                    .selectable_label(
                        ref_is_iso,
                        format!("Matched ({:.1} °C)", deep.iso_thermal.target_temp_c),
                    )
                    .clicked()
                {
                    app.cal72_analyzer_spec.reference_temp_c = Some(deep.iso_thermal.target_temp_c);
                }
                let _ = slot_idx;
            });
        });
    }

    fn show_normalized_drift_kpi_strip(ui: &mut egui::Ui, pal: &Palette, deep: &DeepSlotAnalysis) {
        let d = &deep.drift;
        let fmt_rate = |v: Option<f64>| -> String {
            v.map(|x| format!("{x:+.4} ppm/d"))
                .unwrap_or_else(|| "Need span".into())
        };
        let rate_col = |v: Option<f64>| -> Color32 {
            match v {
                Some(x) if x.abs() > SN18A_MAX_DRIFT_PPM_PER_DAY => pal.bad,
                Some(x) if x.abs() > 0.20 => pal.weak,
                Some(_) => pal.good,
                None => pal.text_muted,
            }
        };

        ui.columns(4, |cols| {
            let primary_val = d.bivariate_ols_ppm_per_day.or(d.recommended_ppm_per_day);
            let primary_ci = d
                .bivariate_ols_ci95_ppm_per_day
                .or(d.recommended_ci95_ppm_per_day);
            Self::kpi_box(
                &mut cols[0],
                pal,
                "1. Temp-Normalized Drift (t + HAC)",
                &fmt_rate(primary_val),
                rate_col(primary_val),
                &format!(
                    "±{} (95% CI) • β={} • VIF={}",
                    primary_ci
                        .map(|c| format!("{c:.3}"))
                        .unwrap_or_else(|| "—".into()),
                    d.tempco_ppm_per_c
                        .map(|b| format!("{b:+.2}/°C"))
                        .unwrap_or_else(|| "—".into()),
                    d.collinearity_vif
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "1.0".into()),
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
                    "±{} • {} strata FE: {}",
                    d.iso_single_band_ci95_ppm_per_day
                        .map(|c| format!("{c:.3}"))
                        .unwrap_or_else(|| "—".into()),
                    deep.iso_thermal.multi_band_count,
                    d.iso_multi_band_ppm_per_day
                        .map(|m| format!("{m:+.3}/d"))
                        .unwrap_or_else(|| "—".into())
                ),
            );

            Self::kpi_box(
                &mut cols[2],
                pal,
                "3. De-Stepped Theil-Sen Slope",
                &fmt_rate(d.robust_theil_sen_ppm_per_day),
                rate_col(d.robust_theil_sen_ppm_per_day),
                &format!(
                    "±{} • {} jump(s) • Floor: {}",
                    d.theil_sen_ci95_ppm_per_day
                        .map(|c| format!("{c:.3}"))
                        .unwrap_or_else(|| "—".into()),
                    deep.stability.step_jumps.len(),
                    deep.stability
                        .robust_acal_floor_ppm
                        .map(|f| format!("{f:.3} ppm"))
                        .unwrap_or_else(|| "—".into())
                ),
            );

            Self::kpi_box(
                &mut cols[3],
                pal,
                "4. Unadjusted Raw SN18A Slope",
                &fmt_rate(d.raw_endpoint_ppm_per_day),
                rate_col(d.raw_endpoint_ppm_per_day),
                &format!(
                    "ΔT_end = {} • DW = {}",
                    d.endpoint_temp_mismatch_c
                        .map(|dt| format!("{dt:+.2}°C"))
                        .unwrap_or_else(|| "0.0°C".into()),
                    d.durbin_watson
                        .map(|dw| format!("{dw:.2}"))
                        .unwrap_or_else(|| "—".into()),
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
            .inner_margin(Margin::symmetric(11, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(title)
                        .size(11.8)
                        .strong()
                        .color(pal.text_secondary),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(big_val)
                        .monospace()
                        .size(17.2)
                        .strong()
                        .color(val_color),
                );
                ui.label(RichText::new(sub).size(11.2).color(pal.text_muted));
            });
    }

    // ========================================================================
    // TAB 1: Windowed Drift + Shaded 95% CI Ribbon + Cleveland Residual Plot
    // ========================================================================
    fn show_tab_drift_and_isothermal(
        app: &mut Cal5700App,
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let gold = if pal.is_dark {
            Color32::from_rgb(250, 204, 21)
        } else {
            Color32::from_rgb(180, 83, 9)
        };
        let x_link = egui::Id::new("deep_analyzer_time_link");

        ui.label(
            RichText::new(format!(
                "Solid: Raw CAL? 72  •  Dashed: Temp-Normalized ({:.1}°C)  •  Shaded Band: 95% Student-t/HAC Fit CI  •  Open Gold Rings: Matched TEMP? ({:.1}±{:.2}°C)  •  Red Cone: ±0.43 ppm/d SN18A",
                deep.drift.reference_temp_c,
                deep.iso_thermal.target_temp_c,
                deep.iso_thermal.tolerance_c
            ))
            .size(12.0)
            .color(pal.text_secondary),
        );

        let raw_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [p.hours / 24.0, p.raw_ppm])
            .collect();
        let norm_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [p.hours / 24.0, p.temp_normalized_ppm])
            .collect();
        let fit_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [p.hours / 24.0, p.ols_fitted_ppm])
            .collect();
        let iso_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .filter(|p| p.is_iso_matched)
            .map(|p| [p.hours / 24.0, p.raw_ppm])
            .collect();

        let x0 = deep.points.first().map(|p| p.hours / 24.0).unwrap_or(0.0);
        let x1 = deep.points.last().map(|p| p.hours / 24.0).unwrap_or(1.0);
        let y0 = deep
            .points
            .first()
            .map(|p| p.temp_normalized_ppm)
            .unwrap_or(0.0);

        Plot::new("deep_drift_plot")
            .legend(
                Legend::default()
                    .position(egui_plot::Corner::LeftTop)
                    .background_alpha(0.72),
            )
            .show_background(false)
            .show_grid([true, true])
            .grid_spacing(18.0..=44.0)
            .y_axis_min_width(54.0)
            .height(210.0)
            .link_cursor(x_link, [true, false])
            .link_axis(x_link, [true, false])
            .y_axis_label("Δ ppm")
            .show(ui, |plot_ui| {
                plot_ui.hline(
                    HLine::new(y0)
                        .color(pal.border_strong)
                        .style(LineStyle::Dashed { length: 4.0 }),
                );
                if x1 > x0 {
                    let bound = SN18A_MAX_DRIFT_PPM_PER_DAY * (x1 - x0);
                    plot_ui.polygon(
                        Polygon::new(PlotPoints::from(vec![
                            [x0, y0],
                            [x1, y0 + bound],
                            [x1, y0 - bound],
                        ]))
                        .name("±0.43 ppm/d SN18A Cone")
                        .fill_color(
                            pal.bad
                                .gamma_multiply(if pal.is_dark { 0.09 } else { 0.07 }),
                        )
                        .stroke(egui::Stroke::NONE),
                    );
                    plot_ui.line(
                        Line::new(vec![[x0, y0], [x1, y0 + bound]])
                            .color(pal.bad)
                            .width(1.3_f32)
                            .style(LineStyle::Dotted { spacing: 5.0 }),
                    );
                    plot_ui.line(
                        Line::new(vec![[x0, y0], [x1, y0 - bound]])
                            .color(pal.bad)
                            .width(1.3_f32)
                            .style(LineStyle::Dotted { spacing: 5.0 }),
                    );
                }

                // Shaded 95% Student-t / HAC OLS Confidence Ribbon
                if deep.points.len() >= 4 && deep.points.iter().any(|p| p.ols_ci95_band_ppm > 1e-6)
                {
                    let stride = (deep.points.len() / 160).max(1);
                    let mut poly = Vec::new();
                    for p in deep.points.iter().step_by(stride) {
                        poly.push([p.hours / 24.0, p.ols_fitted_ppm + p.ols_ci95_band_ppm]);
                    }
                    if let Some(last) = deep.points.last() {
                        poly.push([
                            last.hours / 24.0,
                            last.ols_fitted_ppm + last.ols_ci95_band_ppm,
                        ]);
                        poly.push([
                            last.hours / 24.0,
                            last.ols_fitted_ppm - last.ols_ci95_band_ppm,
                        ]);
                    }
                    for p in deep.points.iter().step_by(stride).rev() {
                        poly.push([p.hours / 24.0, p.ols_fitted_ppm - p.ols_ci95_band_ppm]);
                    }
                    plot_ui.polygon(
                        Polygon::new(PlotPoints::from(poly))
                            .name("95% OLS Fit CI")
                            .fill_color(col.gamma_multiply(if pal.is_dark { 0.20 } else { 0.17 }))
                            .stroke(egui::Stroke::new(0.9_f32, col.gamma_multiply(0.65))),
                    );
                    plot_ui.line(
                        Line::new(decimate_minmax_pts(&fit_pts, 250))
                            .name("OLS Trend")
                            .color(pal.pass)
                            .width(1.3_f32)
                            .style(LineStyle::Dotted { spacing: 4.0 }),
                    );
                }

                for jmp in &deep.stability.step_jumps {
                    plot_ui.vline(
                        VLine::new(jmp.elapsed_hours / 24.0)
                            .name("Step Jump")
                            .color(Color32::from_rgb(244, 63, 94))
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                }
                if !raw_pts.is_empty() {
                    plot_ui.line(
                        Line::new(decimate_minmax_pts(&raw_pts, 450))
                            .name("Raw CAL? 72")
                            .color(pal.text_muted)
                            .width(1.4_f32),
                    );
                }
                if !norm_pts.is_empty() {
                    plot_ui.line(
                        Line::new(decimate_minmax_pts(&norm_pts, 450))
                            .name("Temp-Normalized")
                            .color(col)
                            .width(2.2_f32)
                            .style(LineStyle::Dashed { length: 7.0 }),
                    );
                }
                if !iso_pts.is_empty() {
                    // Open gold rings so underlying trace remains completely visible!
                    plot_ui.points(
                        Points::new(iso_pts)
                            .name("Same-TEMP? Match")
                            .color(gold)
                            .filled(false)
                            .radius(5.4_f32)
                            .shape(MarkerShape::Circle),
                    );
                }
            });

        // Cleveland Residual Diagnostic Plot (`observed - model` vs time)
        let res_rms = deep.drift.bivariate_residual_rms_ppm.unwrap_or(0.0);
        ui.add_space(3.0);
        ui.label(
            RichText::new(format!(
                "OLS Regression Residuals (Observed − Model)  •  RMS = {:.4} ppm  •  Durbin-Watson = {}  •  AR(1) ρ₁ = {}  •  VIF = {}",
                res_rms,
                deep.drift
                    .durbin_watson
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "—".into()),
                deep.drift
                    .ar1_rho
                    .map(|v| format!("{v:+.2}"))
                    .unwrap_or_else(|| "—".into()),
                deep.drift
                    .collinearity_vif
                    .map(|v| format!("{v:.2}"))
                    .unwrap_or_else(|| "1.00".into()),
            ))
            .size(11.6)
            .strong()
            .color(pal.text_secondary),
        );
        let res_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [p.hours / 24.0, p.ols_residual_ppm])
            .collect();
        Plot::new("deep_residual_plot")
            .show_background(false)
            .show_grid([true, true])
            .grid_spacing(18.0..=40.0)
            .y_axis_min_width(54.0)
            .height(86.0)
            .link_cursor(x_link, [true, false])
            .link_axis(x_link, [true, false])
            .y_axis_label("Resid ppm")
            .show(ui, |plot_ui| {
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
                        Line::new(decimate_minmax_pts(&res_pts, 450))
                            .color(col.gamma_multiply(0.75))
                            .width(1.4_f32),
                    );
                    if res_pts.len() <= 140 {
                        plot_ui.points(Points::new(res_pts).color(col).radius(2.8_f32));
                    }
                }
            });

        ui.add_space(3.0);
        let temp_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [p.hours / 24.0, p.temp_c])
            .collect();
        let temp_iso_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .filter(|p| p.is_iso_matched)
            .map(|p| [p.hours / 24.0, p.temp_c])
            .collect();
        Plot::new("deep_temp_band_plot")
            .show_background(false)
            .show_grid([true, true])
            .grid_spacing(18.0..=40.0)
            .y_axis_min_width(54.0)
            .height(88.0)
            .link_cursor(x_link, [true, false])
            .link_axis(x_link, [true, false])
            .x_axis_label("Elapsed Time (Days)")
            .y_axis_label("TEMP? °C")
            .show(ui, |plot_ui| {
                let t_iso = deep.iso_thermal.target_temp_c;
                let tol = deep.iso_thermal.tolerance_c;
                plot_ui.hline(
                    HLine::new(t_iso + tol)
                        .color(gold)
                        .style(LineStyle::Dotted { spacing: 4.0 }),
                );
                plot_ui.hline(
                    HLine::new(t_iso - tol)
                        .color(gold)
                        .style(LineStyle::Dotted { spacing: 4.0 }),
                );
                if !temp_pts.is_empty() {
                    plot_ui.line(
                        Line::new(decimate_minmax_pts(&temp_pts, 450))
                            .color(col)
                            .width(1.7_f32),
                    );
                }
                if !temp_iso_pts.is_empty() {
                    plot_ui.points(
                        Points::new(temp_iso_pts)
                            .color(gold)
                            .filled(false)
                            .radius(4.5_f32),
                    );
                }
            });

        ui.add_space(7.0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(format!(
                    "Matched Environmental Records (TEMP? = {:.1} ± {:.2} °C — {} matches)",
                    deep.iso_thermal.target_temp_c,
                    deep.iso_thermal.tolerance_c,
                    deep.iso_thermal.matched_rows.len()
                ))
                .strong(),
            );
            cols[0].add_space(3.0);
            egui::Frame::NONE.show(&mut cols[0], |ui| {
                TableBuilder::new(ui)
                    .id_salt("iso_matched_records_tbl")
                    .striped(true)
                    .max_scroll_height(160.0)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::initial(42.0))
                    .column(Column::initial(122.0))
                    .column(Column::initial(64.0))
                    .column(Column::initial(58.0))
                    .column(Column::initial(98.0))
                    .column(Column::initial(84.0))
                    .column(Column::remainder())
                    .header(24.0, |mut h| {
                        for title in [
                            "#",
                            "UTC Timestamp",
                            "Span",
                            "TEMP?",
                            "CAL? 72",
                            "Δ First",
                            "Seg Slope",
                        ] {
                            h.col(|ui| {
                                ui.label(RichText::new(title).strong().color(pal.text_secondary));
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
                                ui.monospace(r.timestamp_utc.format("%m-%d %H:%M").to_string());
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:.2}d", r.hours_from_first_match / 24.0));
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:.1}°C", r.temp_c));
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:.8}", r.cal72));
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:+.3} ppm", r.delta_ppm_from_first_match));
                            });
                            row.col(|ui| {
                                ui.monospace(
                                    r.step_ppm_per_day_from_prev
                                        .map(|s| format!("{s:+.2}/d"))
                                        .unwrap_or_else(|| "base".into()),
                                );
                            });
                        });
                    });
            });

            cols[1].label(
                RichText::new(
                    "All Recurring Constant-TEMP? Strata (Click any band to inspect its records)",
                )
                .strong(),
            );
            cols[1].add_space(3.0);
            let mut pick_band_temp: Option<f64> = None;
            egui::Frame::NONE.show(&mut cols[1], |ui| {
                TableBuilder::new(ui)
                    .id_salt("iso_bands_summary_tbl")
                    .striped(true)
                    .sense(egui::Sense::click())
                    .max_scroll_height(160.0)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(Column::initial(74.0))
                    .column(Column::initial(54.0))
                    .column(Column::initial(72.0))
                    .column(Column::initial(92.0))
                    .column(Column::initial(106.0))
                    .column(Column::remainder())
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
                                ui.label(RichText::new(title).strong().color(pal.text_secondary));
                            });
                        }
                    })
                    .body(|body| {
                        let bands = &deep.iso_thermal.recurring_bands;
                        body.rows(22.0, bands.len(), |mut row| {
                            let b = &bands[row.index()];
                            let is_cur =
                                (b.center_temp_c - deep.iso_thermal.target_temp_c).abs() < 0.04;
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
            });
            if let Some(t_sel) = pick_band_temp {
                app.cal72_analyzer_spec.iso_target_temp_c = Some(t_sel);
            }
        });
    }

    // ========================================================================
    // TAB 2: Time-Colored Hysteresis Loop, Parabolic Tempco & Histogram
    // ========================================================================
    fn show_tab_temp_trends(
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let tt = &deep.temp_trends;

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "TEMP?: {:.1}..{:.1} °C ({:.2} °C p-p, σ={:.2} °C)  •  Modal: {:.1} °C  •  Lag: -{} cyc  •  Hysteresis Gap: {}  •  Parabolic β₂: {}",
                    tt.min_c,
                    tt.max_c,
                    tt.pk_to_pk_c,
                    tt.std_dev_c,
                    tt.modal_c,
                    tt.best_lag_samples,
                    tt.hysteresis_gap_ppm
                        .map(|h| format!("{h:+.3} ppm"))
                        .unwrap_or_else(|| "< 3 warm/cool steps".into()),
                    tt.quadratic_beta2_ppm_per_c2
                        .map(|b2| format!("{b2:+.3} ppm/°C²"))
                        .unwrap_or_else(|| "linear".into()),
                ))
                .size(12.3)
                .color(pal.text_secondary),
            );
        });
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(
                    "Thermal Hysteresis Loop (Color: Early Cyan -> Mid Gold -> Latest Rose  •  Up: Warming  Down: Cooling)",
                )
                .size(12.0)
                .strong(),
            );
            let n_pts = deep.points.len();
            Plot::new("deep_tempco_hysteresis_plot")
                .legend(
                    Legend::default()
                        .position(egui_plot::Corner::LeftBottom)
                        .background_alpha(0.72),
                )
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(18.0..=44.0)
                .y_axis_min_width(48.0)
                .height(215.0)
                .x_axis_label("Internal Temperature TEMP? (°C)")
                .y_axis_label("Time-Detrended Δ ppm")
                .show(&mut cols[0], |plot_ui| {
                    // Time-progression colored trajectory segments (8 gradient bands for clean rendering)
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
                                let mut line = Line::new(seg)
                                    .color(seg_col.gamma_multiply(0.72))
                                    .width(1.6_f32);
                                if b_idx == 0 {
                                    line = line.name("Early Trajectory");
                                } else if b_idx + 1 == bands {
                                    line = line.name("Latest Trajectory");
                                }
                                plot_ui.line(line);
                            }
                        }
                    }

                    // Separate Warming (`▲`), Cooling (`▼`), and Steady (`●`) markers!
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
                    if !warm_pts.is_empty() {
                        plot_ui.points(
                            Points::new(warm_pts)
                                .name("Warming (dT/dt > 0)")
                                .color(pal.fail)
                                .radius(4.8_f32)
                                .shape(MarkerShape::Up),
                        );
                    }
                    if !cool_pts.is_empty() {
                        plot_ui.points(
                            Points::new(cool_pts)
                                .name("Cooling (dT/dt < 0)")
                                .color(pal.pass)
                                .radius(4.8_f32)
                                .shape(MarkerShape::Down),
                        );
                    }
                    if !steady_pts.is_empty() {
                        plot_ui.points(
                            Points::new(steady_pts)
                                .color(col)
                                .radius(3.8_f32)
                                .shape(MarkerShape::Circle),
                        );
                    }

                    // Linear tempco line + Parabolic `β₁ ΔT + β₂ ΔT²` curve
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
                            let y_lo = c0 + beta * (tt.min_c - ref_t);
                            let y_hi = c0 + beta * (tt.max_c - ref_t);
                            plot_ui.line(
                                Line::new(vec![[tt.min_c, y_lo], [tt.max_c, y_hi]])
                                    .name(format!("Linear β₁ ({beta:+.2}/°C)"))
                                    .color(pal.pass)
                                    .width(2.0_f32)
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
                                    let t = tt.min_c + (tt.max_c - tt.min_c) * (s as f64 / 40.0);
                                    let u = t - ref_t;
                                    [t, ic + b1 * u + b2 * u * u]
                                })
                                .collect();
                            plot_ui.line(
                                Line::new(curve)
                                    .name(format!("Parabolic (β₂={b2:+.3}/°C²)"))
                                    .color(Color32::from_rgb(234, 179, 8))
                                    .width(2.0_f32),
                            );
                        }
                    }
                });

            cols[1].label(
                RichText::new("Internal TEMP? Occupancy Distribution (0.5 °C Bins)")
                    .size(12.0)
                    .strong(),
            );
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
            Plot::new("deep_temp_hist_plot")
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(34.0..=86.0)
                .height(215.0)
                .x_axis_label("TEMP? Bin Center (°C)")
                .y_axis_label("Session Share (%)")
                .show(&mut cols[1], |plot_ui| {
                    if !bars.is_empty() {
                        plot_ui.bar_chart(BarChart::new(bars).name("TEMP? Share (%)"));
                    }
                });
        });

        ui.add_space(6.0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new(
                    "Sensor Lag Cross-Correlation r(TEMP?[t - lag], Detrended CAL? 72[t])",
                )
                .strong(),
            );
            for &(lag, r) in &tt.lag_correlations {
                let tag = if lag == tt.best_lag_samples {
                    "  <-- peak thermal coupling"
                } else {
                    ""
                };
                let lag_lbl = if lag == 0 {
                    "Lag  0".to_string()
                } else {
                    format!("Lag -{lag}")
                };
                cols[0].monospace(format!("{lag_lbl} cycle(s):  r = {r:+.4}{tag}"));
            }

            cols[1].label(
                RichText::new("Empirical Thermal Offset by Operating Temperature Bin").strong(),
            );
            TableBuilder::new(&mut cols[1])
                .id_salt("deep_temp_bins_tbl")
                .striped(true)
                .max_scroll_height(130.0)
                .column(Column::initial(84.0))
                .column(Column::initial(88.0))
                .column(Column::initial(128.0))
                .column(Column::remainder())
                .header(22.0, |mut h| {
                    for title in ["TEMP? Bin", "Occupancy", "Detrended Δ", "Expected CAL? 72"] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, tt.histogram_bins.len(), |mut row| {
                        let b = &tt.histogram_bins[row.index()];
                        row.col(|ui| {
                            ui.monospace(format!("{:.1} °C", b.bin_center_c));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{} ({:.0}%)", b.count, b.share_pct));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.3} ppm", b.mean_detrended_offset_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:.8}", b.expected_cal72));
                        });
                    });
                });
        });
    }

    // ========================================================================
    // TAB 3: Forward Drift Projections & Shaded Prediction Cones
    // ========================================================================
    fn show_tab_projections(
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let pr = &deep.projections;
        let thermal_guard = pr.lab_temp_guard_c * pr.used_tempco_ppm_per_c.abs();

        ui.label(
            RichText::new(format!(
                "Forecast Basis: α = {:+.4} ± {:.4} ppm/day (95% Student-t/HAC CI + Forecast Scatter)  •  Lab Thermal Guard: ±{:.1} °C × |{:+.3}| = ±{:.3} ppm",
                pr.used_drift_ppm_per_day,
                pr.used_ci95_ppm_per_day,
                pr.lab_temp_guard_c,
                pr.used_tempco_ppm_per_c,
                thermal_guard
            ))
            .size(12.3)
            .color(pal.text_secondary),
        );
        ui.add_space(4.0);

        let hist_pts: Vec<[f64; 2]> = deep
            .points
            .iter()
            .map(|p| [p.hours / 24.0, p.temp_normalized_ppm])
            .collect();
        let t_now_d = deep.points.last().map(|p| p.hours / 24.0).unwrap_or(0.0);
        let y_now = deep
            .points
            .last()
            .map(|p| p.temp_normalized_ppm)
            .unwrap_or(0.0);
        let proj_span_d = 30.0_f64;
        let obs_scatter = pr
            .horizons
            .first()
            .map(|h| {
                (h.stat_ci95_ppm.powi(2) - (pr.used_ci95_ppm_per_day * h.horizon_days).powi(2))
                    .max(0.0)
                    .sqrt()
            })
            .unwrap_or(0.0);

        let mut mean_ray = Vec::with_capacity(21);
        let mut inner_hi = Vec::with_capacity(21);
        let mut inner_lo = Vec::with_capacity(21);
        let mut outer_hi = Vec::with_capacity(21);
        let mut outer_lo = Vec::with_capacity(21);
        for s in 0..=20 {
            let dt = proj_span_d * (s as f64 / 20.0);
            let x = t_now_d + dt;
            let ym = y_now + pr.used_drift_ppm_per_day * dt;
            let stat_b =
                ((pr.used_ci95_ppm_per_day * dt).powi(2) + obs_scatter * obs_scatter).sqrt();
            let tot_b = stat_b + thermal_guard;
            mean_ray.push([x, ym]);
            inner_hi.push([x, ym + stat_b]);
            inner_lo.push([x, ym - stat_b]);
            outer_hi.push([x, ym + tot_b]);
            outer_lo.push([x, ym - tot_b]);
        }

        let mut outer_poly = outer_hi.clone();
        outer_poly.extend(outer_lo.iter().rev().copied());
        let mut inner_poly = inner_hi.clone();
        inner_poly.extend(inner_lo.iter().rev().copied());

        Plot::new("deep_projection_cone_plot")
            .legend(
                Legend::default()
                    .position(egui_plot::Corner::LeftTop)
                    .background_alpha(0.72),
            )
            .show_background(false)
            .show_grid([true, true])
            .grid_spacing(18.0..=44.0)
            .y_axis_min_width(50.0)
            .height(175.0)
            .x_axis_label("Elapsed Time (Days: Historical + 30-Day Forward Forecast)")
            .y_axis_label("Projected Δ ppm")
            .show(ui, |plot_ui| {
                plot_ui.hline(
                    HLine::new(2.60)
                        .name("±2.60 ppm Opt 002 90d Spec")
                        .color(pal.bad.gamma_multiply(0.75))
                        .style(LineStyle::Dotted { spacing: 5.0 }),
                );
                plot_ui.hline(
                    HLine::new(-2.60)
                        .color(pal.bad.gamma_multiply(0.75))
                        .style(LineStyle::Dotted { spacing: 5.0 }),
                );
                plot_ui.vline(
                    VLine::new(t_now_d)
                        .name("Now")
                        .color(pal.border_strong)
                        .style(LineStyle::Dashed { length: 4.0 }),
                );
                plot_ui.polygon(
                    Polygon::new(PlotPoints::from(outer_poly))
                        .name("95% Pred + ±ΔT Lab Guard")
                        .fill_color(
                            pal.weak
                                .gamma_multiply(if pal.is_dark { 0.14 } else { 0.12 }),
                        )
                        .stroke(egui::Stroke::new(1.0_f32, pal.weak.gamma_multiply(0.65))),
                );
                plot_ui.polygon(
                    Polygon::new(PlotPoints::from(inner_poly))
                        .name("95% Statistical Prediction Interval")
                        .fill_color(col.gamma_multiply(if pal.is_dark { 0.22 } else { 0.18 }))
                        .stroke(egui::Stroke::new(0.8_f32, col.gamma_multiply(0.65))),
                );
                if !hist_pts.is_empty() {
                    plot_ui.line(
                        Line::new(decimate_minmax_pts(&hist_pts, 400))
                            .name("Observed Normalized")
                            .color(col)
                            .width(2.2_f32),
                    );
                }
                plot_ui.line(
                    Line::new(mean_ray)
                        .name("Forecast Trajectory")
                        .color(col)
                        .width(2.0_f32)
                        .style(LineStyle::Dashed { length: 6.0 }),
                );
            });

        ui.add_space(7.0);
        ui.columns(2, |cols| {
            cols[0].label(RichText::new("Cumulative Forecast Horizons (+1d to +1 Year)").strong());
            TableBuilder::new(&mut cols[0])
                .id_salt("deep_horizons_tbl")
                .striped(true)
                .column(Column::initial(132.0))
                .column(Column::initial(88.0))
                .column(Column::initial(92.0))
                .column(Column::initial(100.0))
                .column(Column::remainder())
                .header(24.0, |mut h| {
                    for title in [
                        "Horizon",
                        "Δ From Now",
                        "±95% Pred",
                        "Worst w/ ±ΔT",
                        "Proj. CAL? 72",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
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
                            ui.monospace(format!("±{:.2} ppm", r.worst_case_with_temp_guard_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:.8}", r.projected_cal72));
                        });
                    });
                });

            cols[1].label(
                RichText::new("Time to Consume 3458A DCV 10 V Budgets (Point & 95% CI)").strong(),
            );
            TableBuilder::new(&mut cols[1])
                .id_salt("deep_budgets_tbl")
                .striped(true)
                .column(Column::initial(205.0))
                .column(Column::initial(64.0))
                .column(Column::initial(106.0))
                .column(Column::remainder())
                .header(24.0, |mut h| {
                    for title in ["Metrology Budget", "Limit", "95% CI Range", "Hold Status"] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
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
        });
    }

    // ========================================================================
    // TAB 4: True Log-Log Allan Deviation + Detrended Step-Jump Detector
    // ========================================================================
    fn show_tab_noise_allan_steps(
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let st = &deep.stability;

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

        ui.columns(2, |cols| {
            // Left: True Log-Log Block-Averaged Overlapping Allan Deviation
            cols[0].label(
                RichText::new(
                    "Log-Log Block-Averaged Allan σy(τ)  •  Whiskers: White-FM 95% χ² CI  •  Guides: τ^(-1/2) & τ^(+1/2)",
                )
                .size(12.0)
                .strong(),
            );

            Plot::new("deep_allan_loglog_plot")
                .legend(
                    Legend::default()
                        .position(egui_plot::Corner::RightBottom)
                        .background_alpha(0.72),
                )
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(20.0..=48.0)
                .y_axis_min_width(54.0)
                .height(195.0)
                .x_axis_label("Averaging Interval τ (Log Scale)")
                .y_axis_label("Allan σy(τ) ppm (Log Scale)")
                .x_axis_formatter(format_log10_tau_hours)
                .y_axis_formatter(format_log10_ppm)
                .label_formatter(|name, val| {
                    let tau_h = 10.0_f64.powf(val.x);
                    let sig = 10.0_f64.powf(val.y);
                    if name.is_empty() {
                        format!("τ = {tau_h:.2} h ({:.2} d)\nσy = {sig:.4} ppm", tau_h / 24.0)
                    } else {
                        format!("{name}\nτ = {tau_h:.2} h\nσy = {sig:.4} ppm")
                    }
                })
                .show(&mut cols[0], |plot_ui| {
                    if st.allan_strides.is_empty() {
                        return;
                    }
                    let raw_ll: Vec<[f64; 2]> = st
                        .allan_strides
                        .iter()
                        .map(|a| {
                            [
                                a.tau_hours.max(1e-3).log10(),
                                a.raw_allan_ppm.max(1e-5).log10(),
                            ]
                        })
                        .collect();
                    let norm_ll: Vec<[f64; 2]> = st
                        .allan_strides
                        .iter()
                        .map(|a| {
                            [
                                a.tau_hours.max(1e-3).log10(),
                                a.temp_norm_allan_ppm.max(1e-5).log10(),
                            ]
                        })
                        .collect();

                    // Reference Slope Guide 1: τ^(-1/2) White Noise (`slope = -0.5` in log10-log10)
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
                    // Reference Slope Guide 2: τ^(+1/2) Rate Drift (`slope = +0.5` from floor)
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
                        Line::new(raw_ll)
                            .name("Raw σy(τ)")
                            .color(col.gamma_multiply(0.48))
                            .width(1.5_f32)
                            .style(LineStyle::Dotted { spacing: 4.0 }),
                    );
                    plot_ui.line(
                        Line::new(norm_ll)
                            .name("Temp-Norm σy(τ)")
                            .color(col)
                            .width(2.2_f32),
                    );

                    // Draw vertical 95% chi-squared error bars + reliability-coded markers
                    let mut hi_conf_pts = Vec::new();
                    let mut low_edf_pts = Vec::new();
                    for a in &st.allan_strides {
                        let x = a.tau_hours.max(1e-3).log10();
                        let y = a.temp_norm_allan_ppm.max(1e-5).log10();
                        let y_lo = a.norm_ci_low_ppm.max(1e-5).log10();
                        let y_hi = a.norm_ci_high_ppm.max(1e-5).log10();
                        let w_col = if a.reliable {
                            col.gamma_multiply(0.85)
                        } else {
                            col.gamma_multiply(0.40)
                        };
                        plot_ui
                            .line(Line::new(vec![[x, y_lo], [x, y_hi]]).color(w_col).width(1.5_f32));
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
                        plot_ui.points(Points::new(hi_conf_pts).color(col).radius(4.6_f32));
                    }
                    if !low_edf_pts.is_empty() {
                        plot_ui.points(
                            Points::new(low_edf_pts)
                                .name("Low EDF (<4.5)")
                                .color(col.gamma_multiply(0.55))
                                .filled(false)
                                .radius(4.6_f32),
                        );
                    }
                });

            // Right: Detrended Step Innovations + `±Threshold` Detection Bands
            let max_abs_inv = st
                .detrended_step_innovations
                .iter()
                .map(|&(_, inv)| inv.abs())
                .fold(0.0_f64, f64::max);
            let thresh_val = st.step_threshold_ppm.unwrap_or(0.65);
            let draw_thresh_lines = max_abs_inv >= 0.30 * thresh_val || !st.step_jumps.is_empty();
            let step_hdr = if draw_thresh_lines {
                format!(
                    "Detrended ACAL Step Innovations (ppm)  •  Dashed Red: ±{thresh_val:.2} ppm Jump Threshold"
                )
            } else {
                format!(
                    "Detrended ACAL Step Innovations (ppm)  •  Peak ±{max_abs_inv:.3} ppm << ±{thresh_val:.2} ppm Threshold"
                )
            };
            cols[1].label(RichText::new(step_hdr).size(12.0).strong());
            let step_pts: Vec<[f64; 2]> = st
                .detrended_step_innovations
                .iter()
                .map(|&(h, inv)| [h / 24.0, inv])
                .collect();
            let flagged_pts: Vec<[f64; 2]> = st
                .step_jumps
                .iter()
                .map(|j| [j.elapsed_hours / 24.0, j.temp_adjusted_step_ppm])
                .collect();

            Plot::new("deep_step_diff_plot")
                .legend(
                    Legend::default()
                        .position(egui_plot::Corner::LeftTop)
                        .background_alpha(0.72),
                )
                .show_background(false)
                .show_grid([true, true])
                .grid_spacing(18.0..=44.0)
                .y_axis_min_width(52.0)
                .height(195.0)
                .x_axis_label("Elapsed Time (Days)")
                .y_axis_label("Detrended Step Δ ppm")
                .show(&mut cols[1], |plot_ui| {
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                    if draw_thresh_lines {
                        if let Some(th) = st.step_threshold_ppm {
                            plot_ui.hline(
                                HLine::new(th)
                                    .name(format!("±{th:.2} ppm Jump Threshold"))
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
                                .name("Step Innovation")
                                .color(col)
                                .width(1.5_f32),
                        );
                        if step_pts.len() <= 140 {
                            plot_ui.points(Points::new(step_pts).color(col).radius(3.0_f32));
                        }
                    }
                    if !flagged_pts.is_empty() {
                        plot_ui.points(
                            Points::new(flagged_pts)
                                .name("Persistent Step Jump")
                                .color(pal.bad)
                                .radius(6.2_f32)
                                .shape(MarkerShape::Diamond),
                        );
                    }
                });
        });

        ui.add_space(6.0);
        ui.columns(2, |cols| {
            cols[0].label(
                RichText::new("Verified Persistent Step Jumps (Gap-Filtered & Post-Step Verified)")
                    .strong(),
            );
            if st.step_jumps.is_empty() {
                cols[0].label(
                    RichText::new(
                        "Zero persistent discrete step discontinuities detected in this window.",
                    )
                    .color(pal.good),
                );
            } else {
                TableBuilder::new(&mut cols[0])
                    .id_salt("deep_step_jumps_tbl")
                    .striped(true)
                    .max_scroll_height(125.0)
                    .column(Column::initial(46.0))
                    .column(Column::initial(114.0))
                    .column(Column::initial(64.0))
                    .column(Column::initial(92.0))
                    .column(Column::initial(96.0))
                    .column(Column::remainder())
                    .header(22.0, |mut h| {
                        for title in ["Row #", "UTC Time", "Day", "Raw Step", "Detrended", "z-MAD"]
                        {
                            h.col(|ui| {
                                ui.label(RichText::new(title).strong().color(pal.text_secondary));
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
                                ui.monospace(j.timestamp_utc.format("%m-%d %H:%M").to_string());
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:.2}d", j.elapsed_hours / 24.0));
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:+.2} ppm", j.raw_step_ppm));
                            });
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(format!("{:+.2} ppm", j.temp_adjusted_step_ppm))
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
                    .size(11.4)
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
    // Built-in Cross-Platform File Browser Modal for WinGPIB / External CSVs
    // ========================================================================
    pub fn show_file_browser_modal(app: &mut Cal5700App, ctx: &egui::Context, pal: &Palette) {
        if !app.cal72_file_browser_open {
            return;
        }

        let mut open = app.cal72_file_browser_open;
        let mut close_now = false;

        egui::Window::new("Import External 3458A Data (WinGPIB / tin-/3458a_diag / X18 / CSV)")
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_width(720.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Source Tool Format:").strong());
                    egui::ComboBox::from_id_salt("modal_imp_fmt")
                        .selected_text(app.cal72_import_format.menu_label())
                        .width(275.0)
                        .show_ui(ui, |ui| {
                            for fmt in [
                                ExternalLogFormat::AutoDetect,
                                ExternalLogFormat::IanJohnstonWinGpib,
                                ExternalLogFormat::Tin3458aDiag,
                                ExternalLogFormat::XdevsX18Dsv,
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
                });
                ui.add_space(4.0);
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
                            .desired_width(470.0),
                    );
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let slot_lbl = app
                        .cal72_slots
                        .get(app.cal72_import_slot_idx)
                        .map(|s| s.label.clone())
                        .unwrap_or_else(|| "Slot 1".into());
                    egui::ComboBox::from_id_salt("modal_imp_slot")
                        .selected_text(format!("Target: {slot_lbl}"))
                        .width(190.0)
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

        if close_now {
            open = false;
        }
        app.cal72_file_browser_open = open;
    }
}

pub fn compute_deep_for_slot(app: &Cal5700App, slot_idx: usize) -> DeepSlotAnalysis {
    let slot = &app.cal72_slots[slot_idx];
    analyze_slot_deep(&slot.slot_id, &slot.samples, &app.cal72_analyzer_spec)
}
