//! Per-Unit HP/Agilent/Keysight 3458A Deep Stability & `U180` Analyzer UI.
//! Opened from any 3458A unit in the Stacked `CAL? 72` Monitor via its `Analyze ->` tool link.
//! Provides:
//! - 1-click and custom `[t_start .. t_end]` window slicing (warm-up skip, trailing, custom range, re-zero),
//! - Interactive Iso-Thermal ("Matched Environmental / Same TEMP?") record matcher & table,
//! - 4-way cross-checked Temperature-Normalized Drift comparison (Bivariate OLS + 95% CI,
//!   Single-Band Iso-Thermal, Multi-Band Fixed-Effects Iso-Thermal, and Step-Immune Continuous),
//! - Internal temperature trends, thermal lag cross-correlation, warming/cooling hysteresis,
//! - Forward drift projections (`+1d` to `+365d`) & time-to-spec-budget calculator,
//! - Multi-stride overlapping Allan deviation `sigma_y(tau)`, `ACAL` repeatability floor,
//!   `CAL? 1,1` / `CAL? 2,1` continuity checks, discrete step-jump table, and WinGPIB CSV import.

use crate::app::{Cal5700App, DriftLabSubView};
use crate::panels::cal72_monitor::Cal72MonitorPanel;
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{
    analyze_slot_deep, AnalysisWindowMode, DeepSlotAnalysis, EngineCommand, ExternalLogFormat,
    SN18A_MAX_DRIFT_PPM_PER_DAY,
};
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, HLine, Line, LineStyle, MarkerShape, Plot, Points, VLine};
use std::path::PathBuf;

pub struct Cal72AnalyzerPanel;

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
                ui.add_space(8.0);

                Self::show_window_and_isothermal_bar(app, ui, pal, slot_idx, &deep);
                ui.add_space(8.0);

                Self::show_normalized_drift_kpi_strip(ui, pal, &deep);
                ui.add_space(8.0);

                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            0,
                            "1. Windowed Drift & Matched-Temp Records",
                        );
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            1,
                            "2. Temp Trends, Lag & Hysteresis",
                        );
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            2,
                            "3. Drift Projections & Spec Budgets",
                        );
                        ui.selectable_value(
                            &mut app.cal72_analyzer_subtab,
                            3,
                            "4. Noise, Allan Dev & Step Jumps",
                        );
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.add_space(6.0);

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

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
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
                    .size(12.5)
                    .color(pal.text_secondary),
                );
            });
        });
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

            // Row 1: Easy 1-click Analysis Window Presets + Custom [Start .. End] Days + Re-zero
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Analysis Window:").strong());

                let is_full = matches!(app.cal72_analyzer_spec.mode, AnalysisWindowMode::FullSession);
                if ui.selectable_label(is_full, "Full Session").clicked() {
                    app.cal72_analyzer_spec.mode = AnalysisWindowMode::FullSession;
                }

                for (lbl, skip_h) in [("Skip 6h Soak", 6.0), ("Skip 12h Soak", 12.0), ("Skip 24h Soak", 24.0)] {
                    let active = matches!(
                        app.cal72_analyzer_spec.mode,
                        AnalysisWindowMode::SkipInitialHours(h) if (h - skip_h).abs() < 0.01
                    );
                    if ui
                        .selectable_label(active, lbl)
                        .on_hover_text("Drops initial thermal equilibration hours from the start of the log")
                        .clicked()
                    {
                        app.cal72_analyzer_spec.mode = AnalysisWindowMode::SkipInitialHours(skip_h);
                    }
                }

                for (lbl, tr_h) in [("Last 24h", 24.0), ("Last 7d", 168.0), ("Last 10d (SN18A)", 240.0)] {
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

            ui.add_space(5.0);

            // Row 2: Iso-Thermal ("Same Environmental Temperature") Record Matcher & Normalization Ref Temp
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Match Same TEMP?:").strong());

                let auto_iso = app.cal72_analyzer_spec.iso_target_temp_c.is_none();
                if ui
                    .selectable_label(
                        auto_iso,
                        format!("Auto Best ({:.1} °C)", deep.iso_thermal.target_temp_c),
                    )
                    .on_hover_text(
                        "Automatically selects the recurring 0.1 °C temperature band with the widest time span and sample count",
                    )
                    .clicked()
                {
                    app.cal72_analyzer_spec.iso_target_temp_c = None;
                }

                // Top 4 clickable recurring temperature chips right from the data!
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
                ui.label("Normalize T_ref:");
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
            // Card 1: Bivariate Temp-Normalized Drift (OLS + 95% CI)
            Self::kpi_box(
                &mut cols[0],
                pal,
                "1. Temp-Normalized Drift (OLS)",
                &fmt_rate(d.bivariate_ols_ppm_per_day),
                rate_col(d.bivariate_ols_ppm_per_day),
                &format!(
                    "±{} (95% CI) • β = {}",
                    d.bivariate_ols_ci95_ppm_per_day
                        .map(|c| format!("{c:.3}"))
                        .unwrap_or_else(|| "—".into()),
                    d.tempco_ppm_per_c
                        .map(|b| format!("{b:+.3} ppm/°C"))
                        .unwrap_or_else(|| "—".into())
                ),
            );

            // Card 2: Iso-Thermal Matched-Temp Drift (Zero Tempco Assumption!)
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
                    "{} matched pts ({:.1} d) • Pooled {} strata: {}",
                    deep.iso_thermal.matched_rows.len(),
                    deep.iso_thermal.matched_span_hours / 24.0,
                    deep.iso_thermal.multi_band_count,
                    d.iso_multi_band_ppm_per_day
                        .map(|m| format!("{m:+.3} ppm/d"))
                        .unwrap_or_else(|| "—".into())
                ),
            );

            // Card 3: Step- & Outlier-Immune Continuous Drift
            Self::kpi_box(
                &mut cols[2],
                pal,
                "3. Step-Immune Continuous Slope",
                &fmt_rate(d.robust_theil_sen_ppm_per_day),
                rate_col(d.robust_theil_sen_ppm_per_day),
                &format!(
                    "{} step jump(s) • ACAL floor: {}",
                    deep.stability.step_jumps.len(),
                    deep.stability
                        .robust_acal_floor_ppm
                        .map(|f| format!("{f:.3} ppm"))
                        .unwrap_or_else(|| "—".into())
                ),
            );

            // Card 4: Unadjusted Raw SN18A Endpoint Slope (for comparison)
            Self::kpi_box(
                &mut cols[3],
                pal,
                "4. Unadjusted Raw SN18A Slope",
                &fmt_rate(d.raw_endpoint_ppm_per_day),
                rate_col(d.raw_endpoint_ppm_per_day),
                &format!(
                    "Endpoint ΔT = {} • Limit: ±0.4300 ppm/d",
                    d.endpoint_temp_mismatch_c
                        .map(|dt| format!("{dt:+.2} °C"))
                        .unwrap_or_else(|| "0.0 °C".into())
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
                        .size(12.0)
                        .strong()
                        .color(pal.text_secondary),
                );
                ui.add_space(2.0);
                ui.label(
                    RichText::new(big_val)
                        .monospace()
                        .size(17.5)
                        .strong()
                        .color(val_color),
                );
                ui.label(RichText::new(sub).size(11.5).color(pal.text_muted));
            });
    }

    // ========================================================================
    // TAB 1: Windowed Drift + Highlighted Iso-Thermal Matched Records & Table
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
            Color32::from_rgb(202, 138, 4)
        };
        let x_link = egui::Id::new("deep_analyzer_time_link");

        ui.label(
            RichText::new(format!(
                "Solid = Raw CAL? 72 (ppm)  •  Dashed = Temp-Normalized at {:.1} °C  •  Gold Rings = Exact Same-TEMP? Matches ({:.1} ± {:.2} °C)  •  Dotted Red = ±0.43 ppm/d SN18A",
                deep.drift.reference_temp_c,
                deep.iso_thermal.target_temp_c,
                deep.iso_thermal.tolerance_c
            ))
            .size(12.2)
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
            .height(175.0)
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
                // Highlight discrete step jumps with vertical dashed markers
                for jmp in &deep.stability.step_jumps {
                    plot_ui.vline(
                        VLine::new(jmp.elapsed_hours / 24.0)
                            .color(pal.weak)
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                }
                if !raw_pts.is_empty() {
                    plot_ui.line(
                        Line::new(raw_pts)
                            .color(col.gamma_multiply(0.55))
                            .width(1.5_f32),
                    );
                }
                if !norm_pts.is_empty() {
                    plot_ui.line(
                        Line::new(norm_pts)
                            .color(col)
                            .width(2.3_f32)
                            .style(LineStyle::Dashed { length: 7.0 }),
                    );
                }
                if !iso_pts.is_empty() {
                    plot_ui.points(
                        Points::new(iso_pts)
                            .color(gold)
                            .radius(5.0_f32)
                            .shape(MarkerShape::Circle),
                    );
                }
            });

        ui.add_space(4.0);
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
            .height(74.0)
            .link_axis(x_link, [true, false])
            .x_axis_label("Elapsed Time (Days)")
            .y_axis_label("°C")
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
                    plot_ui.line(Line::new(temp_pts).color(col).width(1.7_f32));
                }
                if !temp_iso_pts.is_empty() {
                    plot_ui.points(Points::new(temp_iso_pts).color(gold).radius(4.2_f32));
                }
            });

        ui.add_space(8.0);
        ui.columns(2, |cols| {
            // Left Table: Exact Matched Same-Temperature Records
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
                    .max_scroll_height(175.0)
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
                        body.rows(23.0, rows.len(), |mut row| {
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

            // Right Table: All Recurring Iso-Thermal Temperature Bands (click any row to select!)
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
                    .max_scroll_height(175.0)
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
                        body.rows(23.0, bands.len(), |mut row| {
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
    // TAB 2: Temperature Trends, Lag Cross-Correlation & Hysteresis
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
                    "TEMP? Range: {:.1} .. {:.1} °C (Δ {:.2} °C p-p, σ = {:.2} °C)  •  Modal: {:.1} °C  •  Ambient Drift: {}  •  Best Sensor Lag: {} cycle(s)  •  Warming/Cooling Hysteresis: {}",
                    tt.min_c,
                    tt.max_c,
                    tt.pk_to_pk_c,
                    tt.std_dev_c,
                    tt.modal_c,
                    tt.ambient_trend_c_per_day
                        .map(|s| format!("{s:+.2} °C/day"))
                        .unwrap_or_else(|| "—".into()),
                    tt.best_lag_samples,
                    tt.hysteresis_gap_ppm
                        .map(|h| format!("{h:+.3} ppm"))
                        .unwrap_or_else(|| "< 3 warm/cool steps".into()),
                ))
                .size(12.5)
                .color(pal.text_secondary),
            );
        });
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            // Left: Time-Detrended CAL? 72 vs TEMP? Trajectory & Linear Tempco Fit
            cols[0].label(
                RichText::new(
                    "Time-Detrended Δ CAL? 72 vs Internal TEMP? (Connected Trajectory Shows Thermal Hysteresis)",
                )
                .size(12.5)
                .strong(),
            );
            let scatter: Vec<[f64; 2]> = deep
                .points
                .iter()
                .map(|p| [p.temp_c, p.time_detrended_ppm])
                .collect();
            Plot::new("deep_tempco_hysteresis_plot")
                .height(185.0)
                .x_axis_label("Internal Temperature TEMP? (°C)")
                .y_axis_label("Detrended Δ ppm")
                .show(&mut cols[0], |plot_ui| {
                    if scatter.len() >= 2 {
                        plot_ui.line(
                            Line::new(scatter.clone())
                                .color(col.gamma_multiply(0.35))
                                .width(1.2_f32),
                        );
                    }
                    if !scatter.is_empty() {
                        plot_ui.points(Points::new(scatter.clone()).color(col).radius(4.0_f32));
                    }
                    if let Some(beta) = deep.drift.tempco_ppm_per_c {
                        if tt.pk_to_pk_c >= 0.15 && !scatter.is_empty() {
                            let mean_y =
                                scatter.iter().map(|p| p[1]).sum::<f64>() / (scatter.len() as f64);
                            let ref_t = deep.drift.reference_temp_c;
                            let y_lo = mean_y + beta * (tt.min_c - ref_t);
                            let y_hi = mean_y + beta * (tt.max_c - ref_t);
                            plot_ui.line(
                                Line::new(vec![[tt.min_c, y_lo], [tt.max_c, y_hi]])
                                    .color(pal.bad)
                                    .width(2.0_f32)
                                    .style(LineStyle::Dashed { length: 6.0 }),
                            );
                        }
                    }
                });

            // Right: 0.5 °C Temperature Occupancy Histogram
            cols[1].label(
                RichText::new("Internal TEMP? Occupancy Histogram (0.5 °C Bins)")
                    .size(12.5)
                    .strong(),
            );
            let bars: Vec<Bar> = tt
                .histogram_bins
                .iter()
                .map(|b| Bar::new(b.bin_center_c, b.share_pct).width(0.42).fill(col))
                .collect();
            Plot::new("deep_temp_hist_plot")
                .height(185.0)
                .x_axis_label("TEMP? Bin Center (°C)")
                .y_axis_label("Run Share (%)")
                .show(&mut cols[1], |plot_ui| {
                    if !bars.is_empty() {
                        plot_ui.bar_chart(BarChart::new(bars));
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
                    "  <-- strongest thermal coupling"
                } else {
                    ""
                };
                cols[0].monospace(format!("Lag -{lag} cycle(s):  r = {r:+.4}{tag}"));
            }

            cols[1].label(
                RichText::new("Empirical Thermal Offset by Operating Temperature Bin").strong(),
            );
            TableBuilder::new(&mut cols[1])
                .id_salt("deep_temp_bins_tbl")
                .striped(true)
                .max_scroll_height(130.0)
                .column(Column::initial(78.0))
                .column(Column::initial(78.0))
                .column(Column::initial(112.0))
                .column(Column::remainder())
                .header(22.0, |mut h| {
                    for title in [
                        "TEMP? Bin",
                        "Occupancy",
                        "Detrended Offset",
                        "Expected CAL? 72",
                    ] {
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
    // TAB 3: Forward Drift Projections & Calibration Interval Budgets
    // ========================================================================
    fn show_tab_projections(
        ui: &mut egui::Ui,
        pal: &Palette,
        slot_idx: usize,
        deep: &DeepSlotAnalysis,
    ) {
        let col = Cal72MonitorPanel::slot_color(slot_idx, pal.is_dark);
        let pr = &deep.projections;

        ui.label(
            RichText::new(format!(
                "Forward Projection Basis: α = {:+.4} ± {:.4} ppm/day (95% CI)  •  Lab Thermal Swing Guard: ±{:.1} °C × |{:+.3}| ppm/°C = ±{:.3} ppm",
                pr.used_drift_ppm_per_day,
                pr.used_ci95_ppm_per_day,
                pr.lab_temp_guard_c,
                pr.used_tempco_ppm_per_c,
                pr.lab_temp_guard_c * pr.used_tempco_ppm_per_c.abs()
            ))
            .size(12.5)
            .color(pal.text_secondary),
        );
        ui.add_space(4.0);

        // Plot historical normalized curve + 90-day forward projection cone!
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
        let t_fut_d = t_now_d + proj_span_d;
        let y_fut = y_now + pr.used_drift_ppm_per_day * proj_span_d;
        let band_fut = pr.used_ci95_ppm_per_day * proj_span_d
            + pr.lab_temp_guard_c * pr.used_tempco_ppm_per_c.abs();

        Plot::new("deep_projection_cone_plot")
            .height(145.0)
            .x_axis_label("Days (Historical + 30-Day Forward Horizon)")
            .y_axis_label("Projected Δ ppm")
            .show(ui, |plot_ui| {
                plot_ui.vline(
                    VLine::new(t_now_d)
                        .color(pal.border_strong)
                        .style(LineStyle::Dashed { length: 4.0 }),
                );
                if !hist_pts.is_empty() {
                    plot_ui.line(Line::new(hist_pts).color(col).width(2.2_f32));
                }
                plot_ui.line(
                    Line::new(vec![[t_now_d, y_now], [t_fut_d, y_fut]])
                        .color(col)
                        .width(2.0_f32)
                        .style(LineStyle::Dashed { length: 6.0 }),
                );
                plot_ui.line(
                    Line::new(vec![[t_now_d, y_now], [t_fut_d, y_fut + band_fut]])
                        .color(pal.weak)
                        .width(1.3_f32)
                        .style(LineStyle::Dotted { spacing: 4.0 }),
                );
                plot_ui.line(
                    Line::new(vec![[t_now_d, y_now], [t_fut_d, y_fut - band_fut]])
                        .color(pal.weak)
                        .width(1.3_f32)
                        .style(LineStyle::Dotted { spacing: 4.0 }),
                );
            });

        ui.add_space(8.0);
        ui.columns(2, |cols| {
            cols[0].label(RichText::new("Cumulative Drift Horizons (+1d to +1 Year)").strong());
            TableBuilder::new(&mut cols[0])
                .id_salt("deep_horizons_tbl")
                .striped(true)
                .column(Column::initial(135.0))
                .column(Column::initial(92.0))
                .column(Column::initial(96.0))
                .column(Column::initial(104.0))
                .column(Column::remainder())
                .header(24.0, |mut h| {
                    for title in [
                        "Horizon",
                        "Δ From Now",
                        "±95% CI",
                        "Worst w/ ±ΔT",
                        "Projected CAL? 72",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
                        });
                    }
                })
                .body(|body| {
                    body.rows(23.0, pr.horizons.len(), |mut row| {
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
                RichText::new("Estimated Time to Consume 3458A DCV 10 V Budgets (Without ACAL)")
                    .strong(),
            );
            TableBuilder::new(&mut cols[1])
                .id_salt("deep_budgets_tbl")
                .striped(true)
                .column(Column::initial(235.0))
                .column(Column::initial(72.0))
                .column(Column::remainder())
                .header(24.0, |mut h| {
                    for title in ["Metrology Budget", "Limit", "Projected Hold Time"] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
                        });
                    }
                })
                .body(|body| {
                    body.rows(23.0, pr.budgets.len(), |mut row| {
                        let b = &pr.budgets[row.index()];
                        row.col(|ui| {
                            ui.label(&b.budget_name);
                        });
                        row.col(|ui| {
                            ui.monospace(format!("±{:.2} ppm", b.limit_ppm));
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
    // TAB 4: Noise, Overlapping Allan Deviation, Reference Audit & Step Jumps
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
                    "Median Cadence: {}  •  ACAL Repeatability Floor: {} (Robust: {})  •  CAL? 1,1 (40k) Span: {}  •  CAL? 2,1 (7V) Span: {}  •  Step Jumps: {}",
                    st.median_cadence_hours
                        .map(|h| format!("{:.2} h", h))
                        .unwrap_or_else(|| "—".into()),
                    st.acal_repeatability_floor_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "—".into()),
                    st.robust_acal_floor_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "—".into()),
                    st.cal_40k_span_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "n/a".into()),
                    st.cal_7v_span_ppm
                        .map(|v| format!("{v:.3} ppm"))
                        .unwrap_or_else(|| "n/a".into()),
                    st.step_jumps.len(),
                ))
                .size(12.5)
                .color(pal.text_secondary),
            );
        });
        ui.add_space(6.0);

        ui.columns(2, |cols| {
            // Left: Multi-Stride Overlapping Allan Deviation sigma_y(tau)
            cols[0].label(
                RichText::new(
                    "Overlapping Allan Deviation σy(τ) Across ACAL Strides (Solid = Temp-Normalized, Dotted = Raw)",
                )
                .size(12.5)
                .strong(),
            );
            let raw_al: Vec<[f64; 2]> = st
                .allan_strides
                .iter()
                .map(|a| [a.tau_hours, a.raw_allan_ppm])
                .collect();
            let norm_al: Vec<[f64; 2]> = st
                .allan_strides
                .iter()
                .map(|a| [a.tau_hours, a.temp_norm_allan_ppm])
                .collect();
            Plot::new("deep_allan_stride_plot")
                .height(160.0)
                .x_axis_label("Averaging Interval τ (Hours)")
                .y_axis_label("σy(τ) ppm")
                .show(&mut cols[0], |plot_ui| {
                    if !raw_al.is_empty() {
                        plot_ui.line(
                            Line::new(raw_al)
                                .color(col.gamma_multiply(0.5))
                                .width(1.5_f32)
                                .style(LineStyle::Dotted { spacing: 4.0 }),
                        );
                    }
                    if !norm_al.is_empty() {
                        plot_ui.line(Line::new(norm_al.clone()).color(col).width(2.2_f32));
                        plot_ui.points(Points::new(norm_al).color(col).radius(4.2_f32));
                    }
                });

            // Right: Step-to-Step ACAL Difference Series (Popcorn / Jump Detector)
            cols[1].label(
                RichText::new(
                    "Consecutive ACAL Step Differences Δ_step (ppm, Temp-Adjusted — Spikes Reveal U180 Popcorn Steps)",
                )
                .size(12.5)
                .strong(),
            );
            let mut step_pts = Vec::new();
            for i in 1..deep.points.len() {
                let dp = deep.points[i].temp_normalized_ppm - deep.points[i - 1].temp_normalized_ppm;
                step_pts.push([deep.points[i].hours / 24.0, dp]);
            }
            Plot::new("deep_step_diff_plot")
                .height(160.0)
                .x_axis_label("Elapsed Time (Days)")
                .y_axis_label("Step Δ ppm")
                .show(&mut cols[1], |plot_ui| {
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 4.0 }),
                    );
                    if !step_pts.is_empty() {
                        plot_ui.line(Line::new(step_pts.clone()).color(col).width(1.6_f32));
                        plot_ui.points(Points::new(step_pts).color(col).radius(3.2_f32));
                    }
                });
        });

        ui.add_space(6.0);
        ui.columns(2, |cols| {
            cols[0].label(RichText::new("Detected Discrete Step Jumps (> 4.5 × MAD & >= 0.65 ppm)").strong());
            if st.step_jumps.is_empty() {
                cols[0].label(
                    RichText::new("Zero discrete step discontinuities detected in this window — drift is smooth.")
                        .color(pal.good),
                );
            } else {
                TableBuilder::new(&mut cols[0])
                    .id_salt("deep_step_jumps_tbl")
                    .striped(true)
                    .max_scroll_height(135.0)
                    .column(Column::initial(46.0))
                    .column(Column::initial(118.0))
                    .column(Column::initial(68.0))
                    .column(Column::initial(96.0))
                    .column(Column::initial(96.0))
                    .column(Column::remainder())
                    .header(22.0, |mut h| {
                        for title in ["Row #", "UTC Time", "Day", "Raw Step", "Temp-Adj Step", "z-MAD"] {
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

            cols[1].label(RichText::new("Expert Diagnostic Synthesis").strong());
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
                            let name = d
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("dir");
                            if ui.selectable_label(false, format!("[DIR]  {name}")).clicked() {
                                app.cal72_browser_dir = d;
                            }
                        }
                        for f in files {
                            let full_s = f.display().to_string();
                            let name = f
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("file.csv");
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
                    if ui
                        .add_enabled(can_imp, start_btn)
                        .on_hover_text(
                            "Imports the WinGPIB / 3458a_diag / CSV history into this 3458A slot, preserves Day-1 baseline, and immediately starts continuous background monitoring",
                        )
                        .clicked()
                    {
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
