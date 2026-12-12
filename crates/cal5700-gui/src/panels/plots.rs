//! Workspace 3 (Top Half): Scientific Graphing & Tolerance Inspection Card (`57xxCal`):
//! - `Overview`: Cleveland dot-and-interval tolerance gauge with nested `±30%` / `±60%` / `±100%`
//!   specification bands and `±U(k=2)` Student-`t` uncertainty whiskers on Before & After means.
//! - `Sample detail`: Multi-reading burst inspection with `Pre / Post / Both` toggle, shaded `±1σ`
//!   band, Hampel/MAD outlier rings, and Student-`t` settling trend line.
//! - `Burst analysis`: Live streaming / selected-point strip chart with optional `3458A ΔT` overlay.
//! - `% of spec`: Grouped Pre- vs Post-Trim bar chart against `±30%` / `±60%` / `±100%` spec bands.
//! - `Constant shifts`: EEPROM calibration constant shift (`ppm Δ`) bar chart.

use crate::app::Cal5700App;
use crate::panels::results::verdict_color;
use crate::panels::stage::{stage_label, stage_stats};
use crate::theme::{
    apply_plot_zoom_and_preset_bounds, apply_time_plot_zoom_and_bounds, card_frame, draw_pill,
    interactive_plot, update_and_draw_ab_delta_cursors, with_subtle_plot_grid, Palette,
};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{
    Bar, BarChart, GridInput, GridMark, HLine, Legend, Line, LineStyle, MarkerShape, PlotPoints,
    Points, Polygon, VLine,
};

fn choose_125_step(span: f64, target_intervals: f64) -> f64 {
    let raw_step = (span / target_intervals).max(1e-15);
    let exp10 = 10.0_f64.powf(raw_step.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0]
        .into_iter()
        .map(|m| m * exp10)
        .min_by(|a, b| {
            ((span / *a) - target_intervals)
                .abs()
                .total_cmp(&((span / *b) - target_intervals).abs())
        })
        .unwrap_or(exp10)
        .max(1e-15)
}

/// Generates multi-tier 1-2-5 Y-axis tick marks (8–10 primary ticks at normal pane heights,
/// falling back cleanly to 4–5 coarse ticks on compact panes) and explicitly injects `-spec` /
/// `+spec` ticks with guaranteed label priority when `spec_limit` is visible.
pub(crate) fn spec_aware_y_grid_spacer(
    spec_limit: Option<f64>,
) -> impl Fn(GridInput) -> Vec<GridMark> + 'static {
    move |input: GridInput| {
        let (lo, hi) = input.bounds;
        let span = (hi - lo).abs().max(1e-12);
        let fine_step = choose_125_step(span, 8.5);
        let sub_step = fine_step * 0.5;
        let coarse_step = fine_step * 2.0;

        let mut marks = Vec::with_capacity(36);
        let k_start = (lo / sub_step).floor() as i64;
        let k_end = (hi / sub_step).ceil() as i64;
        if (k_end - k_start) <= 96 {
            for k in k_start..=k_end {
                let v = (k as f64) * sub_step;
                let v_clean = if v.abs() < sub_step * 1e-9 { 0.0 } else { v };
                if v_clean >= lo - sub_step * 0.02 && v_clean <= hi + sub_step * 0.02 {
                    let step_size = if k % 4 == 0 {
                        coarse_step
                    } else if k % 2 == 0 {
                        fine_step
                    } else {
                        sub_step
                    };
                    marks.push(GridMark {
                        value: v_clean,
                        step_size,
                    });
                }
            }
        }

        if let Some(sp) = spec_limit.filter(|s| s.is_finite() && *s > 0.0) {
            let min_gap = span * 0.085;
            let spec_priority_step = span.max(coarse_step * 2.0);
            for target in [-sp, sp] {
                if target >= lo - span * 0.02 && target <= hi + span * 0.02 {
                    marks.retain(|m| (m.value - target).abs() > min_gap);
                    marks.push(GridMark {
                        value: target,
                        step_size: spec_priority_step,
                    });
                }
            }
        }
        marks.sort_by(|a, b| a.value.total_cmp(&b.value));
        marks
    }
}

/// Formats Y-axis tick values cleanly to uniform 1-2-5 step precision while preserving exact
/// specification limit values (such as `+3.64` / `-3.64`) without integer rounding.
pub(crate) fn spec_aware_y_axis_formatter(
    spec_limit: Option<f64>,
) -> impl Fn(GridMark, &std::ops::RangeInclusive<f64>) -> String + 'static {
    move |mark: GridMark, range: &std::ops::RangeInclusive<f64>| {
        let v = mark.value;
        if let Some(sp) = spec_limit.filter(|s| s.is_finite() && *s > 0.0) {
            let tol = sp * 1e-5 + 1e-9;
            if (v - sp).abs() <= tol || (v + sp).abs() <= tol {
                if (sp - sp.round()).abs() < 1e-6 {
                    return format!("{v:+.0}");
                }
                let s3 = format!("{v:+.3}");
                let s2 = format!("{v:+.2}");
                if s3.ends_with('0') {
                    return s2;
                }
                return s3;
            }
        }
        let span = (range.end() - range.start()).abs().max(1e-12);
        let ref_step = mark
            .step_size
            .abs()
            .min(choose_125_step(span, 8.5))
            .max(1e-15);
        if v.abs() < ref_step * 1e-6 {
            return "0".to_string();
        }
        let base_dec = ((-ref_step.log10()).ceil().max(0.0) as usize).min(6);
        let scaled = ref_step * 10.0_f64.powi(base_dec as i32);
        let extra = usize::from((scaled - 2.5).abs() < 0.05 || (scaled - 0.25).abs() < 0.01);
        let dec = (base_dec + extra).min(7);
        format!("{v:.dec$}")
    }
}

pub struct PlotsPanel;

impl PlotsPanel {
    pub const OVERVIEW: usize = 3;
    pub const SAMPLES: usize = 4;
    pub const THP_ENV: usize = 5;

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            let uncert_bar_id = egui::Id::new("cal5700_show_total_uncert_bars");
            let mut show_uncert_bars = ui
                .ctx()
                .data(|d| d.get_temp::<bool>(uncert_bar_id).unwrap_or(true));

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Stage:").strong());
                ui.selectable_value(&mut app.results_stage_as_returned, false, "As-Found");
                ui.selectable_value(&mut app.results_stage_as_returned, true, "As-Returned");
                ui.separator();
                ui.selectable_value(&mut app.plot_tab, Self::OVERVIEW, "Error vs Spec");
                ui.selectable_value(&mut app.plot_tab, Self::SAMPLES, "Sample Detail");
                ui.separator();
                ui.selectable_value(&mut app.plot_tab, 0, "Live / Strip Chart");
                ui.selectable_value(
                    &mut app.plot_tab,
                    1,
                    format!("% Total Uncert ({} pts)", app.completed_results.len()),
                );
                ui.selectable_value(&mut app.plot_tab, 2, "Constant Shifts");
                ui.selectable_value(&mut app.plot_tab, Self::THP_ENV, "Environment (THP)");

                if app.plot_tab == Self::OVERVIEW {
                    ui.separator();
                    ui.selectable_value(&mut app.gum_view_mode, 1, "GUM + Monte Carlo");
                    ui.selectable_value(&mut app.gum_view_mode, 0, "Tolerance Gauge");
                    if app.gum_view_mode == 1 {
                        ui.separator();
                        ui.selectable_value(&mut app.gum_hist_in_ppm, true, "ppm");
                        ui.selectable_value(&mut app.gum_hist_in_ppm, false, "SI Units");
                        ui.checkbox(&mut app.show_spec_lines, "±Spec");
                        if app.phase_status.3
                            && app.selected_result_idx.is_some()
                            && (!app.live_pre_samples.is_empty()
                                || !app.live_post_samples.is_empty())
                            && ui.small_button("Follow Live Capture").clicked()
                        {
                            app.selected_result_idx = None;
                        }
                        if let Some(sel_pt) = app
                            .focused_result_idx()
                            .map(|i| app.completed_results[i].clone())
                        {
                            let has_stage =
                                stage_stats(&sel_pt, app.results_stage_as_returned).is_some();
                            if ui
                                .add_enabled(
                                    has_stage,
                                    egui::Button::new("Export Suncal (.yaml)").small(),
                                )
                                .on_hover_text(
                                    "Exports the selected point and stage's Type A + Type B uncertainty budget to a Sandia PSL Suncal-compatible .yaml project file",
                                )
                                .clicked()
                            {
                                app.export_suncal_yaml_only_for_point(&sel_pt);
                            }
                        }
                    }
                } else if app.plot_tab == Self::SAMPLES {
                    ui.separator();
                    ui.checkbox(&mut app.overlay_both_stages, "Overlay both stages");
                    ui.separator();
                    if ui
                        .checkbox(&mut show_uncert_bars, "±Total Uncert")
                        .on_hover_text(
                            "Plot per-datapoint error bars using RSS Total Uncertainty sqrt(UUT_Spec² + DMM_Uncert²)",
                        )
                        .changed()
                    {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(uncert_bar_id, show_uncert_bars));
                    }
                } else if app.plot_tab == 0 {
                    ui.separator();
                    if app.selected_result_idx.is_some() {
                        ui.checkbox(&mut app.overlay_both_stages, "Overlay both stages");
                    }
                    ui.checkbox(&mut app.plot_y_ppm, "ppm");
                    ui.checkbox(&mut app.plot_x_elapsed, "Time (s)");
                    if ui
                        .checkbox(&mut show_uncert_bars, "±Total Uncert")
                        .on_hover_text(
                            "Plot per-datapoint error bars using RSS Total Uncertainty sqrt(UUT_Spec² + DMM_Uncert²)",
                        )
                        .changed()
                    {
                        ui.ctx()
                            .data_mut(|d| d.insert_temp(uncert_bar_id, show_uncert_bars));
                    }
                    ui.checkbox(&mut app.show_spec_lines, "±Spec");
                    ui.checkbox(&mut app.show_sigma_band, "±1σ");
                    ui.checkbox(&mut app.show_drift_line, "Drift");
                    ui.checkbox(&mut app.show_temp_overlay, "ΔT");

                    if let Some(sel_idx) = app.selected_result_idx {
                        if let Some(r) = app.completed_results.get(sel_idx) {
                            draw_pill(
                                ui,
                                &format!(
                                    "#{}: {} {}",
                                    r.index + 1,
                                    r.human_function_name(),
                                    r.clean_test_point(false)
                                ),
                                Color32::WHITE,
                                pal.accent,
                            );
                        }
                        if ui.small_button("Follow Live Stream").clicked() {
                            app.selected_result_idx = None;
                        }
                    }
                }
            });

            ui.add_space(4.0);
            match app.plot_tab {
                0 => Self::show_strip_chart(app, ui, pal),
                1 => Self::show_pct_spec_bars(app, ui, pal),
                2 => Self::show_vault_shift_plot(app, ui, pal),
                Self::THP_ENV => Self::show_thp_env_plot(app, ui, pal),
                _ => Self::show_point(app, ui, pal),
            }
        });
    }

    fn show_point(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if app.plot_tab == Self::OVERVIEW
            && app.gum_view_mode == 1
            && app.phase_status.3
            && app.selected_result_idx.is_none()
            && (!app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty())
        {
            Self::show_live_gum_mc_plot(app, ui, pal);
            return;
        }

        let Some(r) = app
            .focused_result_idx()
            .map(|i| app.completed_results[i].clone())
        else {
            if !app.live_pre_samples.is_empty() || !app.live_post_samples.is_empty() {
                if app.plot_tab == Self::OVERVIEW && app.gum_view_mode == 1 {
                    Self::show_live_gum_mc_plot(app, ui, pal);
                } else {
                    Self::show_strip_chart(app, ui, pal);
                }
                return;
            }
            ui.heading("Error vs Specification & Point Inspection");
            ui.label(
                RichText::new(
                    "Completed calibration points appear here with ±U(k=2) uncertainty bars against ±30% / ±60% / ±100% specification limits.",
                )
                .color(pal.text_muted),
            );
            return;
        };

        let detail = app.plot_tab == Self::SAMPLES;
        let as_returned = app.results_stage_as_returned;
        let before = &r.pre_stats;
        let after = r.post_stats.as_ref();
        let selected = stage_stats(&r, as_returned);

        let is_datron = app.config.calibrator_family.is_datron();
        let cal_fn = match r.function.to_ascii_uppercase().as_str() {
            "ACV" => cal5700_instruments::CalFunction::AcVolts,
            "OHM" | "OHM4W" => cal5700_instruments::CalFunction::Resistance4W,
            "OHM2W" => cal5700_instruments::CalFunction::Resistance2W,
            "DCI" => cal5700_instruments::CalFunction::DcCurrent,
            "ACI" => cal5700_instruments::CalFunction::AcCurrent,
            _ => cal5700_instruments::CalFunction::DcVolts,
        };
        let human_range = if is_datron {
            cal5700_instruments::units::human_datron_range_label(cal_fn, &r.range_token)
        } else {
            cal5700_instruments::units::human_calibrator_range_label(&r.range_token)
        };
        // Point, stage, signed error, uncertainty, applicable limit and verdict, together.
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "{}  ({})",
                    r.clean_test_point(false),
                    r.human_function_name()
                ))
                .size(17.5)
                .strong(),
            );
            draw_pill(
                ui,
                &format!("Point #{} • {}", r.index + 1, human_range),
                pal.accent_fg(),
                pal.accent_soft_bg,
            );
            draw_pill(ui, stage_label(as_returned), Color32::WHITE, pal.accent);
            match selected {
                Some(st) => {
                    let verdict = r.stage_verdict(st);
                    draw_pill(
                        ui,
                        verdict.short_label(),
                        Color32::WHITE,
                        verdict_color(verdict, pal),
                    );
                }
                None => draw_pill(ui, "NO DATA", pal.text_primary, pal.card_alt_bg),
            }
        });
        let Some(selected) = selected else {
            ui.add_space(14.0);
            ui.label(
                RichText::new(format!(
                    "Point #{} has no As-Returned reading. Choose As-Found to see its measurement.",
                    r.index + 1
                ))
                .size(14.0)
                .color(pal.text_secondary),
            );
            return;
        };
        let err_disp = r.format_error_with_unit(selected, false);
        let u_meas = r.format_dmm_unc_with_unit(selected, false);
        let spec_disp = r.format_uut_spec_with_unit(selected, false);
        let tot_disp = r.format_total_unc_with_unit(selected, false);
        let tur = r
            .stage_tur(selected)
            .map(|t| format!("  •  TUR {t:.2}:1"))
            .unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            for (name, value) in [
                ("Error", err_disp),
                ("DMM uncert.", u_meas),
                ("Limit (UUT spec)", spec_disp),
            ] {
                ui.label(RichText::new(name).color(pal.text_muted));
                ui.label(RichText::new(value).monospace().size(15.0).strong());
                ui.add_space(10.0);
            }
            ui.label(
                RichText::new(format!(
                    "Median {:+.2} ppm  •  Total (RSS) {tot_disp}{tur}  •  kept {}, rejected {}",
                    selected.median_ppm,
                    selected.effective_kept_count(),
                    selected.effective_discarded_count(),
                ))
                .size(12.0)
                .color(pal.text_secondary),
            );
        });

        if detail {
            ui.add_space(3.0);
            let overlay = app.overlay_both_stages;
            let show_pre = (!as_returned || overlay) && !before.errors_ppm.is_empty();
            let show_post =
                (as_returned || overlay) && after.is_some_and(|s| !s.errors_ppm.is_empty());

            let show_uncert_bars = ui.ctx().data(|d| {
                d.get_temp::<bool>(egui::Id::new("cal5700_show_total_uncert_bars"))
                    .unwrap_or(true)
            });
            let pre_tot_u = if show_uncert_bars {
                r.total_uncertainty_ppm(before).abs()
            } else {
                0.0
            };
            let post_tot_u = if show_uncert_bars {
                after.map_or(0.0, |ps| r.total_uncertainty_ppm(ps).abs())
            } else {
                0.0
            };
            let n_total = (before.discarded_errors_ppm.len() + before.errors_ppm.len())
                .max(after.map_or(0, |ps| ps.discarded_errors_ppm.len() + ps.errors_ppm.len()))
                .max(4) as f64;
            let mut y_lo = -r.spec_ppm.abs().max(0.5);
            let mut y_hi = r.spec_ppm.abs().max(0.5);
            for &v in before
                .errors_ppm
                .iter()
                .chain(before.discarded_errors_ppm.iter())
            {
                y_lo = y_lo.min(v - pre_tot_u - 0.12 * y_hi.abs());
                y_hi = y_hi.max(v + pre_tot_u + 0.12 * y_hi.abs());
            }
            if let Some(ps) = after {
                for &v in ps.errors_ppm.iter().chain(ps.discarded_errors_ppm.iter()) {
                    y_lo = y_lo.min(v - post_tot_u - 0.12 * y_hi.abs());
                    y_hi = y_hi.max(v + post_tot_u + 0.12 * y_hi.abs());
                }
            }
            let detail_nonce = ((r.index as u64) << 8)
                ^ (as_returned as u64)
                ^ ((app.overlay_both_stages as u64) << 1)
                ^ ((show_uncert_bars as u64) << 20)
                ^ app.cal72_plot_bounds_nonce;

            with_subtle_plot_grid(ui, pal, |ui| {
                // The legend is drawn only when the plot is tall enough to keep readings clear.
                let room_for_legend = ui.available_height() >= 230.0;
                let mut plot = interactive_plot("point_samples_detail", detail_nonce);
                if room_for_legend {
                    plot = plot.legend(
                        Legend::default()
                            .position(egui_plot::Corner::LeftTop)
                            .background_alpha(0.72),
                    );
                }
                let y_title = if ui.available_height() >= 130.0 {
                    "Error (ppm)"
                } else {
                    ""
                };
                let spec_tick_opt = (app.show_spec_lines && r.spec_ppm > 0.0).then_some(r.spec_ppm);
                plot.grid_spacing(13.0..=28.0)
                    .y_grid_spacer(spec_aware_y_grid_spacer(spec_tick_opt))
                    .y_axis_formatter(spec_aware_y_axis_formatter(spec_tick_opt))
                    .y_axis_min_width(52.0)
                    .x_axis_label("Reading Index")
                    .y_axis_label(y_title)
                    .show(ui, |p| {
                        apply_time_plot_zoom_and_bounds(
                            p,
                            "point_samples_detail",
                            detail_nonce,
                            (0.0, n_total + 1.0),
                            (y_lo, y_hi),
                            None,
                            None,
                        );
                        p.hline(
                            HLine::new(0.0)
                                .color(pal.border_strong)
                                .style(LineStyle::Dashed { length: 4.0 }),
                        );
                        if show_pre {
                            let rej = before.discarded_errors_ppm.len();
                            if rej > 0 {
                                let rej_pts: Vec<[f64; 2]> = before
                                    .discarded_errors_ppm
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &v)| [(i + 1) as f64, v])
                                    .collect();
                                p.points(
                                    Points::new(rej_pts)
                                        .name(format!("Rejected Settling (m={rej})"))
                                        .color(pal.text_muted)
                                        .radius(4.0_f32)
                                        .shape(MarkerShape::Cross),
                                );
                            }
                            let n = before.errors_ppm.len();
                            let x0 = (rej + 1) as f64;
                            let x1 = (rej + n) as f64;
                            if n >= 2 && before.stdev_ppm > 0.0 && !show_post {
                                let poly = vec![
                                    [x0, before.mean_ppm - before.stdev_ppm],
                                    [x1, before.mean_ppm - before.stdev_ppm],
                                    [x1, before.mean_ppm + before.stdev_ppm],
                                    [x0, before.mean_ppm + before.stdev_ppm],
                                ];
                                p.polygon(
                                    Polygon::new(PlotPoints::from(poly))
                                        .name("As-Found ±1σ Band")
                                        .fill_color(pal.pass.gamma_multiply(0.16))
                                        .stroke(egui::Stroke::new(
                                            0.8_f32,
                                            pal.pass.gamma_multiply(0.45),
                                        )),
                                );
                                p.hline(
                                    HLine::new(before.mean_ppm)
                                        .name(format!(
                                            "As-Found Mean ({:+.2} ppm)",
                                            before.mean_ppm
                                        ))
                                        .color(pal.pass)
                                        .width(1.6_f32)
                                        .style(LineStyle::Dashed { length: 5.0 }),
                                );
                            }
                            let pts: Vec<[f64; 2]> = before
                                .errors_ppm
                                .iter()
                                .enumerate()
                                .map(|(i, &v)| [(rej + i + 1) as f64, v])
                                .collect();
                            if pre_tot_u > 0.0 {
                                Self::draw_vertical_error_bars(
                                    p,
                                    &pts,
                                    pre_tot_u,
                                    0.14,
                                    pal.pass.gamma_multiply(0.58),
                                    Some(&format!("±Total Uncert (±{pre_tot_u:.2} ppm)")),
                                );
                            }
                            p.points(
                                Points::new(pts)
                                    .name(format!(
                                        "As-Found Readings (n={})",
                                        before.errors_ppm.len()
                                    ))
                                    .color(pal.pass)
                                    .radius(4.8_f32)
                                    .shape(MarkerShape::Diamond),
                            );
                        }
                        if show_post {
                            if let Some(ps) = after {
                                let rej = ps.discarded_errors_ppm.len();
                                if rej > 0 && !show_pre {
                                    let rej_pts: Vec<[f64; 2]> = ps
                                        .discarded_errors_ppm
                                        .iter()
                                        .enumerate()
                                        .map(|(i, &v)| [(i + 1) as f64, v])
                                        .collect();
                                    p.points(
                                        Points::new(rej_pts)
                                            .name(format!("Rejected Settling (m={rej})"))
                                            .color(pal.text_muted)
                                            .radius(4.0_f32)
                                            .shape(MarkerShape::Cross),
                                    );
                                }
                                let n = ps.errors_ppm.len();
                                let x0 = (rej + 1) as f64;
                                let x1 = (rej + n) as f64;
                                if n >= 2 && ps.stdev_ppm > 0.0 {
                                    let poly = vec![
                                        [x0, ps.mean_ppm - ps.stdev_ppm],
                                        [x1, ps.mean_ppm - ps.stdev_ppm],
                                        [x1, ps.mean_ppm + ps.stdev_ppm],
                                        [x0, ps.mean_ppm + ps.stdev_ppm],
                                    ];
                                    p.polygon(
                                        Polygon::new(PlotPoints::from(poly))
                                            .name("As-Returned ±1σ Band")
                                            .fill_color(pal.good.gamma_multiply(0.16))
                                            .stroke(egui::Stroke::new(
                                                0.8_f32,
                                                pal.good.gamma_multiply(0.45),
                                            )),
                                    );
                                    p.hline(
                                        HLine::new(ps.mean_ppm)
                                            .name(format!(
                                                "As-Returned Mean ({:+.2} ppm)",
                                                ps.mean_ppm
                                            ))
                                            .color(pal.good)
                                            .width(1.6_f32)
                                            .style(LineStyle::Dashed { length: 5.0 }),
                                    );
                                }
                                let pts: Vec<[f64; 2]> = ps
                                    .errors_ppm
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &v)| [(rej + i + 1) as f64, v])
                                    .collect();
                                if post_tot_u > 0.0 {
                                    Self::draw_vertical_error_bars(
                                        p,
                                        &pts,
                                        post_tot_u,
                                        0.14,
                                        pal.good.gamma_multiply(0.58),
                                        (!show_pre)
                                            .then(|| {
                                                format!("±Total Uncert (±{post_tot_u:.2} ppm)")
                                            })
                                            .as_deref(),
                                    );
                                }
                                p.points(
                                    Points::new(pts)
                                        .name(format!("As-Returned Readings (n={n})"))
                                        .color(pal.good)
                                        .radius(5.0_f32)
                                        .shape(MarkerShape::Circle),
                                );
                            }
                        }
                    });
            });
        } else if app.gum_view_mode == 1 {
            Self::show_gum_mc_plot(app, &r, as_returned, ui, pal);
        } else {
            // KPI Row + Cleveland Dot-and-Interval Tolerance Gauge
            ui.add_space(4.0);
            if ui.available_height() >= 175.0 {
                ui.columns(3, |cols| {
                    let pre_u = r
                        .measurement_uncert_ppm(before)
                        .unwrap_or(before.expanded_u_k2_ppm);
                    cols[0].weak("As-Found (Rel. Dev. ± DMM Uncert., k=2)");
                    let pre_txt = if before.readings.is_empty() {
                        "—".to_string()
                    } else {
                        format!("{:+.2} ± {pre_u:.2} ppm", before.mean_ppm)
                    };
                    cols[0].label(
                        RichText::new(pre_txt)
                            .monospace()
                            .size(20.0)
                            .strong()
                            .color(pal.pass),
                    );

                    cols[1].weak("As-Returned (Rel. Dev. ± DMM Uncert., k=2)");
                    let post_txt = match after.filter(|s| !s.readings.is_empty()) {
                        Some(ps) => {
                            let post_u =
                                r.measurement_uncert_ppm(ps).unwrap_or(ps.expanded_u_k2_ppm);
                            format!("{:+.2} ± {post_u:.2} ppm", ps.mean_ppm)
                        }
                        None => "No reading".to_string(),
                    };
                    cols[1].label(
                        RichText::new(post_txt)
                            .monospace()
                            .size(22.0)
                            .strong()
                            .color(pal.good),
                    );

                    let tot_u = r.total_uncertainty_ppm(selected);
                    cols[2].weak(format!(
                        "Total Uncertainty (RSS: UUT ±{:.2} & DMM)",
                        r.spec_ppm
                    ));
                    cols[2].label(
                        RichText::new(format!("±{tot_u:.2} ppm"))
                            .monospace()
                            .size(20.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                });
            }

            ui.add_space(4.0);
            let spec = r.total_uncertainty_ppm(selected).abs().max(1e-3);
            let mut lo = -spec * 1.18;
            let mut hi = spec * 1.18;
            for s in std::iter::once(before)
                .chain(after)
                .filter(|s| !s.readings.is_empty())
            {
                let u_full = r.measurement_uncert_ppm(s).unwrap_or(s.expanded_u_k2_ppm);
                lo = lo.min(s.mean_ppm - u_full - 0.08 * spec);
                hi = hi.max(s.mean_ppm + u_full + 0.08 * spec);
            }
            let half_sym = lo.abs().max(hi.abs());
            lo = -half_sym;
            hi = half_sym;
            let span = (hi - lo).max(1e-6);

            let gauge_h = ui.available_height().clamp(68.0, 96.0);
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), gauge_h),
                egui::Sense::hover(),
            );
            let pad_x = 46.0_f32;
            let x = |v: f64| -> f32 {
                rect.left()
                    + pad_x
                    + (((v - lo) / span).clamp(0.0, 1.0) as f32)
                        * (rect.width() - 2.0 * pad_x).max(10.0)
            };
            let y_mid = rect.center().y + 1.0;
            let band_half_h = 11.5_f32;
            let painter = ui.painter();

            // Nested Cleveland tolerance zones: ±100% Spec -> ±60% Pass -> ±30% Good
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(-spec), y_mid - band_half_h),
                    egui::pos2(x(spec), y_mid + band_half_h),
                ),
                3.0,
                pal.weak
                    .gamma_multiply(if pal.is_dark { 0.16 } else { 0.14 }),
            );
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(-0.60 * spec), y_mid - band_half_h),
                    egui::pos2(x(0.60 * spec), y_mid + band_half_h),
                ),
                2.0,
                pal.pass
                    .gamma_multiply(if pal.is_dark { 0.20 } else { 0.16 }),
            );
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(x(-0.30 * spec), y_mid - band_half_h),
                    egui::pos2(x(0.30 * spec), y_mid + band_half_h),
                ),
                2.0,
                pal.good
                    .gamma_multiply(if pal.is_dark { 0.26 } else { 0.22 }),
            );
            painter.rect_stroke(
                egui::Rect::from_min_max(
                    egui::pos2(x(-spec), y_mid - band_half_h),
                    egui::pos2(x(spec), y_mid + band_half_h),
                ),
                3.0,
                egui::Stroke::new(1.1_f32, pal.border_strong),
                egui::StrokeKind::Inside,
            );

            // Baseline axis + crisp ticks at `-Spec`, `0.00` (always labeled!), and `+Spec`
            painter.line_segment(
                [egui::pos2(x(lo), y_mid), egui::pos2(x(hi), y_mid)],
                egui::Stroke::new(1.0_f32, pal.border),
            );
            for (val, txt, col) in [
                (-spec, format!("-{spec:.2}"), pal.bad),
                (0.0, "0.00 ppm".to_string(), pal.text_primary),
                (spec, format!("+{spec:.2}"), pal.bad),
            ] {
                let px = x(val);
                painter.line_segment(
                    [
                        egui::pos2(px, y_mid - band_half_h - 3.0),
                        egui::pos2(px, y_mid + band_half_h + 3.0),
                    ],
                    egui::Stroke::new(if val == 0.0 { 1.4_f32 } else { 1.1_f32 }, col),
                );
                painter.text(
                    egui::pos2(px, rect.bottom() - 1.0),
                    egui::Align2::CENTER_BOTTOM,
                    txt,
                    egui::FontId::monospace(12.0),
                    col,
                );
            }

            // Draw As-Found & As-Left dot-and-interval markers with `±U(k=2)` whiskers
            for (lbl, stats_opt, y_row, lbl_dy, color, filled) in [
                (
                    "As-Found",
                    Some(before),
                    y_mid + 4.5,
                    13.5_f32,
                    pal.pass,
                    false,
                ),
                ("As-Returned", after, y_mid - 4.5, -17.0_f32, pal.good, true),
            ] {
                if let Some(s) = stats_opt.filter(|s| !s.readings.is_empty()) {
                    let u_full = r.measurement_uncert_ppm(s).unwrap_or(s.expanded_u_k2_ppm);
                    let cx = x(s.mean_ppm);
                    let lx = x(s.mean_ppm - u_full);
                    let rx = x(s.mean_ppm + u_full);
                    painter.line_segment(
                        [egui::pos2(lx, y_row), egui::pos2(rx, y_row)],
                        egui::Stroke::new(1.8_f32, color),
                    );
                    for wx in [lx, rx] {
                        painter.line_segment(
                            [egui::pos2(wx, y_row - 3.5), egui::pos2(wx, y_row + 3.5)],
                            egui::Stroke::new(1.5_f32, color),
                        );
                    }
                    if filled {
                        painter.circle_filled(egui::pos2(cx, y_row), 5.0, color);
                    } else {
                        painter.circle_filled(egui::pos2(cx, y_row), 5.0, pal.card_bg);
                        painter.circle_stroke(
                            egui::pos2(cx, y_row),
                            5.0,
                            egui::Stroke::new(2.0_f32, color),
                        );
                    }
                    painter.text(
                        egui::pos2(cx, y_row + lbl_dy),
                        egui::Align2::CENTER_CENTER,
                        lbl,
                        egui::FontId::proportional(12.0),
                        color,
                    );
                }
            }
        }
    }

    fn show_strip_chart(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let as_returned = app.results_stage_as_returned;
        let overlay = app.overlay_both_stages;
        if let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
        {
            if !overlay && stage_stats(r, as_returned).is_none() {
                ui.label(
                    RichText::new(format!(
                        "Point #{} has no {} reading.",
                        r.index + 1,
                        stage_label(as_returned)
                    ))
                    .size(14.0)
                    .color(pal.text_secondary),
                );
                return;
            }
        }
        let x_lbl = if app.plot_x_elapsed && app.selected_result_idx.is_none() {
            "Elapsed Time (s)"
        } else {
            "Sample Number"
        };
        let y_lbl = if app.plot_y_ppm {
            "Error (ppm)"
        } else {
            "Measured Value"
        };

        let show_uncert_bars = ui.ctx().data(|d| {
            d.get_temp::<bool>(egui::Id::new("cal5700_show_total_uncert_bars"))
                .unwrap_or(true)
        });
        let mut cursor_readout: Option<String> = None;
        let strip_nonce = app.cal72_plot_bounds_nonce
            ^ (app.selected_result_idx.unwrap_or(usize::MAX) as u64)
            ^ ((app.plot_y_ppm as u64) << 16)
            ^ ((show_uncert_bars as u64) << 20)
            ^ ((as_returned as u64) << 24)
            ^ ((overlay as u64) << 25);

        let strip_spec_tick = if app.show_spec_lines && app.plot_y_ppm {
            app.selected_result_idx
                .and_then(|i| app.completed_results.get(i))
                .map(|r| r.spec_ppm)
                .or_else(|| app.live_pre_samples.first().map(|s| s.spec_ppm))
                .filter(|&sp| sp > 0.0)
        } else {
            None
        };

        with_subtle_plot_grid(ui, pal, |ui| {
            let plot = interactive_plot("cal5700_strip_chart", strip_nonce)
                .legend(Legend::default())
                .grid_spacing(13.0..=28.0)
                .y_grid_spacer(spec_aware_y_grid_spacer(strip_spec_tick))
                .y_axis_formatter(spec_aware_y_axis_formatter(strip_spec_tick))
                .y_axis_min_width(52.0)
                .x_axis_label(x_lbl)
                .y_axis_label(y_lbl);

            plot.show(ui, |plot_ui| {
                let mut x_max = 10.0_f64;
                let mut y_min = -1.0_f64;
                let mut y_max = 1.0_f64;
                if let Some(sel_idx) = app.selected_result_idx {
                    if let Some(r) = app.completed_results.get(sel_idx) {
                        let shown = stage_stats(r, as_returned).unwrap_or(&r.pre_stats);
                        let vals = if app.plot_y_ppm {
                            &shown.errors_ppm
                        } else {
                            &shown.readings
                        };
                        x_max = (vals.len().max(2) as f64) + 1.0;
                        let tot_bar = if show_uncert_bars {
                            let u_ppm = r.total_uncertainty_ppm(shown).abs();
                            if app.plot_y_ppm {
                                u_ppm
                            } else {
                                (u_ppm * 1e-6) * r.nominal.abs().max(1e-12)
                            }
                        } else {
                            0.0
                        };
                        if let Some(&v0) = vals.first() {
                            y_min = v0 - tot_bar;
                            y_max = v0 + tot_bar;
                            for &v in vals {
                                y_min = y_min.min(v - tot_bar);
                                y_max = y_max.max(v + tot_bar);
                            }
                        }
                        if app.plot_y_ppm && r.spec_ppm > 0.0 && app.show_spec_lines {
                            y_min = y_min.min(-r.spec_ppm * 1.1);
                            y_max = y_max.max(r.spec_ppm * 1.1);
                        }
                    }
                } else if !app.live_pre_samples.is_empty() {
                    if let Some(last) = app.live_pre_samples.last() {
                        let expected_n = last
                            .target_samples
                            .max(last.sample_index + 1)
                            .max(
                                app.config
                                    .readings_per_point
                                    .saturating_add(app.config.discard_first_readings),
                            )
                            .max(4);
                        x_max = if app.plot_x_elapsed {
                            crate::panels::sequencer::SequencerPanel::quantize_live_y_half_span(
                                last.elapsed_secs.max(5.0) * 1.15,
                            )
                        } else {
                            (expected_n + 1) as f64
                        };
                    }
                    let mut first = true;
                    let mut max_spec_ppm = 0.0_f64;
                    for s in app
                        .live_pre_samples
                        .iter()
                        .chain(app.live_post_samples.iter())
                    {
                        if s.spec_ppm.is_finite() && s.spec_ppm > 0.0 {
                            max_spec_ppm = max_spec_ppm.max(s.spec_ppm);
                        }
                        let v = if app.plot_y_ppm {
                            s.error_ppm
                        } else {
                            s.raw_reading
                        };
                        let live_tot_bar = if show_uncert_bars {
                            let ref_u = s
                                .tur
                                .filter(|&t| t > 0.0)
                                .map(|t| s.spec_ppm.abs() / t)
                                .unwrap_or(0.0);
                            let u_ppm = s.spec_ppm.abs().hypot(ref_u);
                            if app.plot_y_ppm {
                                u_ppm
                            } else {
                                (u_ppm * 1e-6) * s.nominal.abs().max(1e-12)
                            }
                        } else {
                            0.0
                        };
                        if first {
                            y_min = v - live_tot_bar;
                            y_max = v + live_tot_bar;
                            first = false;
                        } else {
                            y_min = y_min.min(v - live_tot_bar);
                            y_max = y_max.max(v + live_tot_bar);
                        }
                    }
                    if app.plot_y_ppm {
                        let req_half = y_min
                            .abs()
                            .max(y_max.abs())
                            .max(if app.show_spec_lines && max_spec_ppm > 0.0 {
                                max_spec_ppm * 1.25
                            } else {
                                0.5
                            })
                            .max(0.5);
                        let q_half =
                            crate::panels::sequencer::SequencerPanel::quantize_live_y_half_span(
                                req_half,
                            );
                        y_min = -q_half;
                        y_max = q_half;
                    }
                }
                let pad_y = if app.selected_result_idx.is_none() && app.plot_y_ppm {
                    0.0
                } else {
                    ((y_max - y_min).abs() * 0.15).max(1e-6)
                };
                apply_time_plot_zoom_and_bounds(
                    plot_ui,
                    "cal5700_strip_chart",
                    strip_nonce,
                    (0.0, x_max),
                    (y_min - pad_y, y_max + pad_y),
                    None,
                    None,
                );
                if let Some(sel_idx) = app.selected_result_idx {
                    if let Some(r) = app.completed_results.get(sel_idx) {
                        if !as_returned || overlay {
                            let pre_series: Vec<[f64; 2]> = if app.plot_y_ppm {
                                r.pre_stats
                                    .errors_ppm
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &y)| [i as f64 + 1.0, y])
                                    .collect()
                            } else {
                                r.pre_stats
                                    .readings
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &y)| [i as f64 + 1.0, y])
                                    .collect()
                            };
                            let pre_bar = if show_uncert_bars {
                                let u_ppm = r.total_uncertainty_ppm(&r.pre_stats).abs();
                                if app.plot_y_ppm {
                                    u_ppm
                                } else {
                                    (u_ppm * 1e-6) * r.nominal.abs().max(1e-12)
                                }
                            } else {
                                0.0
                            };
                            if pre_bar > 0.0 {
                                Self::draw_vertical_error_bars(
                                    plot_ui,
                                    &pre_series,
                                    pre_bar,
                                    0.14,
                                    pal.pass.gamma_multiply(0.55),
                                    Some("±Total Uncert"),
                                );
                            }
                            plot_ui.line(
                                Line::new(pre_series.clone())
                                    .name(format!("{} As-Found", r.point_label))
                                    .width(2.0_f32)
                                    .color(pal.pass),
                            );
                            plot_ui.points(
                                Points::new(pre_series.clone())
                                    .name("As-Found Samples")
                                    .radius(4.4_f32)
                                    .shape(MarkerShape::Diamond)
                                    .color(pal.pass),
                            );
                            cursor_readout = update_and_draw_ab_delta_cursors(
                                plot_ui,
                                pal,
                                "cal5700_strip_chart",
                                if app.plot_y_ppm { "ppm" } else { "unit" },
                                "rdg",
                                &pre_series,
                            );

                            if !r.pre_stats.outlier_indices.is_empty() {
                                let out_pts: Vec<[f64; 2]> = r
                                    .pre_stats
                                    .outlier_indices
                                    .iter()
                                    .filter_map(|&oi| {
                                        let y = if app.plot_y_ppm {
                                            *r.pre_stats.errors_ppm.get(oi)?
                                        } else {
                                            *r.pre_stats.readings.get(oi)?
                                        };
                                        Some([oi as f64 + 1.0, y])
                                    })
                                    .collect();
                                plot_ui.points(
                                    Points::new(out_pts)
                                        .name("Hampel/MAD Outlier")
                                        .radius(7.0_f32)
                                        .color(pal.bad),
                                );
                            }
                        }

                        if let Some(ps) = r.post_stats.as_ref().filter(|_| as_returned || overlay) {
                            let post_series: Vec<[f64; 2]> = if app.plot_y_ppm {
                                ps.errors_ppm
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &y)| [i as f64 + 1.0, y])
                                    .collect()
                            } else {
                                ps.readings
                                    .iter()
                                    .enumerate()
                                    .map(|(i, &y)| [i as f64 + 1.0, y])
                                    .collect()
                            };
                            let post_bar = if show_uncert_bars {
                                let u_ppm = r.total_uncertainty_ppm(ps).abs();
                                if app.plot_y_ppm {
                                    u_ppm
                                } else {
                                    (u_ppm * 1e-6) * r.nominal.abs().max(1e-12)
                                }
                            } else {
                                0.0
                            };
                            if post_bar > 0.0 {
                                Self::draw_vertical_error_bars(
                                    plot_ui,
                                    &post_series,
                                    post_bar,
                                    0.14,
                                    pal.good.gamma_multiply(0.55),
                                    None,
                                );
                            }
                            plot_ui.line(
                                Line::new(post_series.clone())
                                    .name(format!("{} As-Returned", r.point_label))
                                    .width(2.2_f32)
                                    .color(pal.good),
                            );
                            plot_ui.points(
                                Points::new(post_series)
                                    .name("As-Returned Samples")
                                    .radius(4.4_f32)
                                    .shape(MarkerShape::Circle)
                                    .color(pal.good),
                            );
                        }

                        let active = stage_stats(r, as_returned).unwrap_or(&r.pre_stats);
                        if app.plot_y_ppm {
                            plot_ui.hline(
                                HLine::new(active.mean_ppm)
                                    .name("Mean (ppm)")
                                    .color(pal.good),
                            );
                            if app.show_sigma_band
                                && active.stdev_ppm > 0.0
                                && active.errors_ppm.len() >= 2
                            {
                                let n = active.errors_ppm.len() as f64;
                                let poly = vec![
                                    [1.0, active.mean_ppm - active.stdev_ppm],
                                    [n, active.mean_ppm - active.stdev_ppm],
                                    [n, active.mean_ppm + active.stdev_ppm],
                                    [1.0, active.mean_ppm + active.stdev_ppm],
                                ];
                                plot_ui.polygon(
                                    Polygon::new(PlotPoints::from(poly))
                                        .name("±1σ Band")
                                        .fill_color(pal.weak.gamma_multiply(0.14))
                                        .stroke(egui::Stroke::new(
                                            0.9_f32,
                                            pal.weak.gamma_multiply(0.55),
                                        )),
                                );
                            }
                            if app.show_spec_lines && r.spec_ppm > 0.0 {
                                plot_ui.hline(
                                    HLine::new(r.spec_ppm)
                                        .style(LineStyle::Dashed { length: 8.0 })
                                        .color(pal.bad)
                                        .name("+Spec Limit"),
                                );
                                plot_ui.hline(
                                    HLine::new(-r.spec_ppm)
                                        .style(LineStyle::Dashed { length: 8.0 })
                                        .color(pal.bad)
                                        .name("-Spec Limit"),
                                );
                            }
                            if app.show_drift_line
                                && active.is_trending
                                && active.errors_ppm.len() >= 2
                            {
                                let n = active.errors_ppm.len();
                                let xm = (n - 1) as f64 * 0.5;
                                let y0 = active.mean_ppm + active.slope_ppm_per_read * (0.0 - xm);
                                let y1 = active.mean_ppm
                                    + active.slope_ppm_per_read * ((n - 1) as f64 - xm);
                                plot_ui.line(
                                    Line::new(vec![[1.0, y0], [n as f64, y1]])
                                        .name("Student-t Settling Trend")
                                        .color(pal.weak),
                                );
                            }
                        }
                        return;
                    }
                }

                // Live streaming burst
                if !app.live_pre_samples.is_empty() {
                    let pre_pts: Vec<[f64; 2]> = app
                        .live_pre_samples
                        .iter()
                        .map(|s| {
                            let x = if app.plot_x_elapsed {
                                s.elapsed_secs
                            } else {
                                (s.sample_index + 1) as f64
                            };
                            let y = if app.plot_y_ppm {
                                s.error_ppm
                            } else {
                                s.raw_reading
                            };
                            [x, y]
                        })
                        .collect();
                    if show_uncert_bars {
                        if let Some(s0) = app.live_pre_samples.first() {
                            let ref_u = s0
                                .tur
                                .filter(|&t| t > 0.0)
                                .map(|t| s0.spec_ppm.abs() / t)
                                .unwrap_or(0.0);
                            let u_ppm = s0.spec_ppm.abs().hypot(ref_u);
                            let live_bar = if app.plot_y_ppm {
                                u_ppm
                            } else {
                                (u_ppm * 1e-6) * s0.nominal.abs().max(1e-12)
                            };
                            let cap_w = (x_max * 0.012).max(0.08);
                            if live_bar > 0.0 {
                                Self::draw_vertical_error_bars(
                                    plot_ui,
                                    &pre_pts,
                                    live_bar,
                                    cap_w,
                                    pal.pass.gamma_multiply(0.55),
                                    Some("±Total Uncert"),
                                );
                            }
                        }
                    }
                    plot_ui.line(
                        Line::new(pre_pts.clone())
                            .name(format!("Live Pre ({})", app.active_point_label))
                            .width(2.0_f32)
                            .color(pal.pass),
                    );
                    plot_ui.points(Points::new(pre_pts.clone()).radius(4.4_f32).color(pal.pass));
                    cursor_readout = update_and_draw_ab_delta_cursors(
                        plot_ui,
                        pal,
                        "cal5700_strip_chart",
                        if app.plot_y_ppm { "ppm" } else { "unit" },
                        if app.plot_x_elapsed { "s" } else { "rdg" },
                        &pre_pts,
                    );

                    if app.show_spec_lines && app.plot_y_ppm {
                        let sp = app.live_pre_samples[0].spec_ppm;
                        if sp > 0.0 {
                            plot_ui.hline(
                                HLine::new(sp)
                                    .style(LineStyle::Dashed { length: 8.0 })
                                    .color(pal.bad)
                                    .name("+Spec Limit"),
                            );
                            plot_ui.hline(
                                HLine::new(-sp)
                                    .style(LineStyle::Dashed { length: 8.0 })
                                    .color(pal.bad)
                                    .name("-Spec Limit"),
                            );
                        }
                    }

                    if app.show_temp_overlay {
                        if let Some(t0) = app.live_pre_samples.first().and_then(|s| s.meter_temp_c)
                        {
                            let t_pts: Vec<[f64; 2]> = app
                                .live_pre_samples
                                .iter()
                                .filter_map(|s| {
                                    let x = if app.plot_x_elapsed {
                                        s.elapsed_secs
                                    } else {
                                        (s.sample_index + 1) as f64
                                    };
                                    Some([x, (s.meter_temp_c? - t0) * 10.0])
                                })
                                .collect();
                            plot_ui.line(
                                Line::new(t_pts)
                                    .name("3458A ΔT (0.1°C × 10)")
                                    .color(pal.weak),
                            );
                        }
                    }
                }

                if !app.live_post_samples.is_empty() {
                    let post_pts: Vec<[f64; 2]> = app
                        .live_post_samples
                        .iter()
                        .map(|s| {
                            let x = if app.plot_x_elapsed {
                                s.elapsed_secs
                            } else {
                                (s.sample_index + 1) as f64
                            };
                            let y = if app.plot_y_ppm {
                                s.error_ppm
                            } else {
                                s.raw_reading
                            };
                            [x, y]
                        })
                        .collect();
                    if show_uncert_bars {
                        if let Some(s0) = app.live_post_samples.first() {
                            let ref_u = s0
                                .tur
                                .filter(|&t| t > 0.0)
                                .map(|t| s0.spec_ppm.abs() / t)
                                .unwrap_or(0.0);
                            let u_ppm = s0.spec_ppm.abs().hypot(ref_u);
                            let live_bar = if app.plot_y_ppm {
                                u_ppm
                            } else {
                                (u_ppm * 1e-6) * s0.nominal.abs().max(1e-12)
                            };
                            let cap_w = (x_max * 0.012).max(0.08);
                            if live_bar > 0.0 {
                                Self::draw_vertical_error_bars(
                                    plot_ui,
                                    &post_pts,
                                    live_bar,
                                    cap_w,
                                    pal.good.gamma_multiply(0.55),
                                    None,
                                );
                            }
                        }
                    }
                    plot_ui.line(
                        Line::new(post_pts.clone())
                            .name(format!("Live Post ({})", app.active_point_label))
                            .width(2.2_f32)
                            .color(pal.good),
                    );
                    plot_ui.points(Points::new(post_pts).radius(4.4_f32).color(pal.good));
                }
            });
        });
        if let Some(delta_txt) = cursor_readout {
            ui.label(
                RichText::new(delta_txt)
                    .monospace()
                    .size(12.0)
                    .color(pal.cyan),
            );
        }
    }

    fn show_pct_spec_bars(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let mut pre_bars = Vec::new();
        let mut post_bars = Vec::new();
        for (i, r) in app.completed_results.iter().enumerate() {
            let x = (i + 1) as f64;
            pre_bars.push(
                Bar::new(x - 0.18, r.pct_of_spec_pre.clamp(-200.0, 200.0))
                    .width(0.32)
                    .name(format!("{} Pre", r.point_label))
                    .fill(pal.pass),
            );
            if let Some(post_pct) = r.pct_of_spec_post {
                post_bars.push(
                    Bar::new(x + 0.18, post_pct.clamp(-200.0, 200.0))
                        .width(0.32)
                        .name(format!("{} Post", r.point_label))
                        .fill(pal.grade_color(r.effective_grade())),
                );
            }
        }

        let bar_max_x = (app.completed_results.len().max(4) as f64) + 1.0;
        with_subtle_plot_grid(ui, pal, |ui| {
            interactive_plot("cal5700_pct_spec_bars", app.cal72_plot_bounds_nonce)
                .legend(Legend::default())
                .grid_spacing(13.0..=28.0)
                .y_grid_spacer(spec_aware_y_grid_spacer(Some(100.0)))
                .y_axis_formatter(spec_aware_y_axis_formatter(Some(100.0)))
                .x_axis_label("Test Point #")
                .y_axis_label("% Total Uncert")
                .show(ui, |plot_ui| {
                    apply_time_plot_zoom_and_bounds(
                        plot_ui,
                        "cal5700_pct_spec_bars",
                        app.cal72_plot_bounds_nonce,
                        (0.0, bar_max_x),
                        (-125.0, 125.0),
                        None,
                        None,
                    );
                    plot_ui.hline(HLine::new(100.0).color(pal.bad).name("+100% Spec Limit"));
                    plot_ui.hline(HLine::new(-100.0).color(pal.bad).name("-100% Spec Limit"));
                    plot_ui.hline(
                        HLine::new(60.0)
                            .style(LineStyle::Dotted { spacing: 5.0 })
                            .color(pal.pass)
                            .name("±60% Pass Band"),
                    );
                    plot_ui.hline(
                        HLine::new(-60.0)
                            .style(LineStyle::Dotted { spacing: 5.0 })
                            .color(pal.pass),
                    );
                    plot_ui.hline(
                        HLine::new(30.0)
                            .style(LineStyle::Dashed { length: 5.0 })
                            .color(pal.good)
                            .name("±30% Good Band"),
                    );
                    plot_ui.hline(
                        HLine::new(-30.0)
                            .style(LineStyle::Dashed { length: 5.0 })
                            .color(pal.good),
                    );
                    if !pre_bars.is_empty() {
                        plot_ui.bar_chart(BarChart::new(pre_bars).name("As-Found (% Spec)"));
                    }
                    if !post_bars.is_empty() {
                        plot_ui.bar_chart(BarChart::new(post_bars).name("As-Left (% Spec)"));
                    }
                });
        });
    }

    fn show_vault_shift_plot(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        if let Some(ref diff) = app.vault_diff {
            let bars: Vec<Bar> = diff
                .rows
                .iter()
                .filter(|r| r.changed)
                .enumerate()
                .map(|(i, r)| {
                    let y = r
                        .ppm_delta
                        .or(r.abs_delta)
                        .unwrap_or(0.0)
                        .clamp(-5000.0, 5000.0);
                    Bar::new((i + 1) as f64, y)
                        .width(0.6)
                        .name(&r.name)
                        .fill(pal.accent)
                })
                .collect();

            let n_bars = (bars.len().max(4) as f64) + 1.0;
            with_subtle_plot_grid(ui, pal, |ui| {
                interactive_plot("cal5700_vault_shift_plot", app.cal72_plot_bounds_nonce)
                    .legend(Legend::default())
                    .grid_spacing(13.0..=28.0)
                    .y_grid_spacer(spec_aware_y_grid_spacer(None))
                    .y_axis_formatter(spec_aware_y_axis_formatter(None))
                    .x_axis_label("Changed Calibration Constant #")
                    .y_axis_label("Shift (ppm Δ)")
                    .show(ui, |plot_ui| {
                        apply_time_plot_zoom_and_bounds(
                            plot_ui,
                            "cal5700_vault_shift_plot",
                            app.cal72_plot_bounds_nonce,
                            (0.0, n_bars),
                            (-20.0, 20.0),
                            None,
                            None,
                        );
                        plot_ui.bar_chart(BarChart::new(bars).name(format!(
                            "{} vs {} (ppm Δ)",
                            diff.left_label, diff.right_label
                        )));
                    });
            });
        } else {
            ui.add_space(24.0);
            ui.label(
                RichText::new(
                    "Capture an EEPROM backup in '8. Service & Backups' to plot calibration constant shifts.",
                )
                .color(pal.text_muted),
            );
        }
    }

    fn draw_vertical_error_bars(
        plot_ui: &mut egui_plot::PlotUi,
        pts: &[[f64; 2]],
        half_bar: f64,
        _cap_half_dx: f64,
        color: Color32,
        legend_name: Option<&str>,
    ) {
        if half_bar <= 0.0 || pts.is_empty() {
            return;
        }
        let b = plot_ui.plot_bounds();
        let span_x = {
            let raw = (b.max()[0] - b.min()[0]).abs();
            if raw.is_finite() && raw > 1e-12 {
                raw
            } else {
                (pts.len().max(2) as f64) + 1.0
            }
        };
        let rect_w = plot_ui.response().rect.width().max(120.0) as f64;
        // 5 linewidths total horizontal cap width (5 * 1.25 px -> ±2.5 * 1.25 px)
        let cap_half_dx = (span_x / rect_w) * (2.5 * 1.25);
        // Stride-decimate error bars when > 200 samples so dense bursts stay clean
        let stride = (pts.len() / 200).max(1);
        for (idx, &[x, y]) in pts.iter().enumerate().step_by(stride) {
            let mut stem = Line::new(vec![[x, y - half_bar], [x, y + half_bar]])
                .color(color)
                .width(1.25_f32);
            if idx == 0 {
                if let Some(lbl) = legend_name {
                    stem = stem.name(lbl);
                }
            }
            plot_ui.line(stem);
            plot_ui.line(
                Line::new(vec![
                    [x - cap_half_dx, y - half_bar],
                    [x + cap_half_dx, y - half_bar],
                ])
                .color(color)
                .width(1.15_f32),
            );
            plot_ui.line(
                Line::new(vec![
                    [x - cap_half_dx, y + half_bar],
                    [x + cap_half_dx, y + half_bar],
                ])
                .color(color)
                .width(1.15_f32),
            );
        }
    }

    fn draw_hatched_danger_rect(ui: &egui::Ui, zone_rect: egui::Rect) {
        if zone_rect.width() < 1.5 || zone_rect.height() < 4.0 || !ui.is_rect_visible(zone_rect) {
            return;
        }
        let p = ui.painter().with_clip_rect(zone_rect);
        p.rect_filled(
            zone_rect,
            0.0,
            Color32::from_rgba_unmultiplied(239, 68, 68, 18),
        );
        let hatch_stroke =
            egui::Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(239, 68, 68, 56));
        let h = zone_rect.height();
        let w = zone_rect.width();
        let step = 14.0_f32;
        let mut offset = -h;
        while offset <= w + h {
            p.line_segment(
                [
                    egui::pos2(zone_rect.left() + offset, zone_rect.bottom()),
                    egui::pos2(zone_rect.left() + offset + h, zone_rect.top()),
                ],
                hatch_stroke,
            );
            offset += step;
        }
    }

    fn show_live_gum_mc_plot(app: &Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let mut combined_live =
            Vec::with_capacity(app.live_pre_samples.len() + app.live_post_samples.len());
        combined_live.extend(app.live_pre_samples.iter().cloned());
        combined_live.extend(app.live_post_samples.iter().cloned());

        let Some(last) = combined_live.last() else {
            return;
        };
        let ref_u = last
            .tur
            .filter(|&t| t > 0.0)
            .map(|t| last.spec_ppm.abs() / t);
        let Some(dist) = cal5700_core::gum_mc::compute_live_samples_gum_mc(
            &combined_live,
            app.gum_hist_in_ppm,
            "",
            None,
            ref_u,
        ) else {
            return;
        };

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "Live Capture: {} ({})",
                    last.point_label, last.function
                ))
                .size(17.0)
                .strong(),
            );
            draw_pill(
                ui,
                &format!(
                    "Streaming Sample {}/{}",
                    last.sample_index + 1,
                    last.target_samples.max(dist.sample_count)
                ),
                Color32::WHITE,
                pal.accent,
            );
        });

        let live_nonce = 0x4C49_5645_0000_0000_u64
            ^ ((dist.sample_count as u64) << 8)
            ^ ((app.show_spec_lines as u64) << 2)
            ^ (app.gum_hist_in_ppm as u64)
            ^ app.cal72_plot_bounds_nonce;
        Self::render_gum_mc_distribution(app, &dist, last.spec_ppm, live_nonce, ui, pal);
    }

    fn show_gum_mc_plot(
        app: &Cal5700App,
        r: &cal5700_core::RangePointResult,
        use_post: bool,
        ui: &mut egui::Ui,
        pal: &Palette,
    ) {
        type GumCacheEntry = (
            (usize, bool, bool, i64),
            cal5700_core::gum_mc::GumMcDistribution,
        );
        let cache_id = egui::Id::new("cal5700_gum_mc_cache");
        let key = (
            r.index,
            use_post,
            app.gum_hist_in_ppm,
            r.completed_at.timestamp_millis(),
        );
        let dist = ui
            .ctx()
            .data(|d| d.get_temp::<GumCacheEntry>(cache_id))
            .filter(|(k, _)| *k == key)
            .map(|(_, v)| v)
            .unwrap_or_else(|| {
                let computed = cal5700_core::gum_mc::compute_point_gum_mc(
                    r,
                    use_post,
                    app.gum_hist_in_ppm,
                    25_000,
                );
                ui.ctx()
                    .data_mut(|d| d.insert_temp(cache_id, (key, computed.clone())));
                computed
            });

        let gum_nonce = ((r.index as u64) << 12)
            ^ ((use_post as u64) << 4)
            ^ ((app.show_spec_lines as u64) << 2)
            ^ (app.gum_hist_in_ppm as u64)
            ^ app.cal72_plot_bounds_nonce;
        Self::render_gum_mc_distribution(app, &dist, r.spec_ppm, gum_nonce, ui, pal);
    }

    fn render_gum_mc_distribution(
        app: &Cal5700App,
        dist: &cal5700_core::gum_mc::GumMcDistribution,
        spec_ppm: f64,
        gum_nonce: u64,
        ui: &mut egui::Ui,
        pal: &Palette,
    ) {
        let prec = if app.gum_hist_in_ppm { 3 } else { 7 };
        let uc_dual_lbl = match dist.combined_std_uncert_ppm {
            Some(uc_ppm) => format!("{} ({:.3} ppm)", dist.combined_std_uncert_si_text, uc_ppm),
            None => dist.combined_std_uncert_si_text.clone(),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!(
                    "μ = {:+.*} {u}  •  u_c = {uc_dual_lbl}  •  95% GUM: [{:+.*}, {:+.*}] {u}  •  99% GUM: [{:+.*}, {:+.*}] {u}  •  n = {} (ν_eff = {:.0})",
                    prec,
                    dist.mean_value,
                    prec,
                    dist.interval_95.0,
                    prec,
                    dist.interval_95.1,
                    prec,
                    dist.interval_99.0,
                    prec,
                    dist.interval_99.1,
                    dist.sample_count,
                    dist.effective_dof.min(9999.0),
                    u = dist.unit_label
                ))
                .monospace()
                .size(11.8)
                .color(pal.text_secondary),
            );
            if !dist.sufficient_samples {
                draw_pill(
                    ui,
                    &format!(
                        "Collecting samples ({}/{} for stable histogram)",
                        dist.sample_count,
                        cal5700_core::gum_mc::MIN_GUM_HISTOGRAM_SAMPLES
                    ),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
        });

        // Shift plotted X coordinates by `x_origin` (`nominal_value` in SI Units, `0.0` in ppm)
        // so negative/large setpoints (e.g. -5.000005 V, ±1000 V) retain full sub-ppm f64 precision
        // inside egui's f32 vertex tessellator!
        let x_origin = if app.gum_hist_in_ppm {
            0.0
        } else {
            dist.nominal_value
        };

        let mut x_lo_raw = dist
            .bin_centers
            .first()
            .copied()
            .unwrap_or(dist.mean_value)
            .min(dist.interval_99.0)
            - dist.bin_width;
        let mut x_hi_raw = dist
            .bin_centers
            .last()
            .copied()
            .unwrap_or(dist.mean_value)
            .max(dist.interval_99.1)
            + dist.bin_width;
        if app.show_spec_lines && spec_ppm > 0.0 {
            x_lo_raw = x_lo_raw.min(dist.uut_spec_limits.0);
            x_hi_raw = x_hi_raw.max(dist.uut_spec_limits.1);
        }
        let x_lo_rel = x_lo_raw - x_origin;
        let x_hi_rel = x_hi_raw - x_origin;
        let x_span = (x_hi_rel - x_lo_rel).abs().max(1e-12);

        let y_peak = dist
            .mc_density
            .iter()
            .copied()
            .chain(dist.gum_curve_points.iter().map(|p| p[1]))
            .fold(0.0_f64, f64::max)
            .max(1.0);

        let x_lbl = if app.gum_hist_in_ppm {
            "Deviation from Nominal (ppm)".to_string()
        } else {
            format!("Measured Value ({})", dist.unit_label)
        };

        let bar_w = dist.bin_width.abs().max(x_span * 0.02) * 0.90;
        let bars: Vec<Bar> = dist
            .bin_centers
            .iter()
            .zip(dist.mc_density.iter())
            .map(|(&cx, &cnt)| {
                Bar::new(cx - x_origin, cnt)
                    .width(bar_w)
                    .fill(pal.accent.gamma_multiply(0.42))
                    .stroke(egui::Stroke::new(0.6_f32, pal.accent.gamma_multiply(0.75)))
            })
            .collect();
        let shifted_curve: Vec<[f64; 2]> = dist
            .gum_curve_points
            .iter()
            .map(|&[x, y]| [x - x_origin, y])
            .collect();
        let unit_for_fmt = dist.unit_label.clone();
        let in_ppm_fmt = app.gum_hist_in_ppm;

        with_subtle_plot_grid(ui, pal, |ui| {
            let mut plot = interactive_plot("cal5700_gum_mc_plot", gum_nonce);
            if ui.available_height() >= 230.0 {
                plot = plot.legend(
                    Legend::default()
                        .position(egui_plot::Corner::LeftTop)
                        .background_alpha(0.72),
                );
            }
            let plot_resp = plot
                .grid_spacing(16.0..=32.0)
                .y_axis_min_width(48.0)
                .x_axis_label(x_lbl)
                .y_axis_label("Sample Count (per bin)")
                .x_axis_formatter(move |mark, _range| {
                    let v = mark.value + x_origin;
                    if in_ppm_fmt {
                        format!("{v:+.2}")
                    } else if mark.step_size.abs() < 1e-4 {
                        format!("{v:+.6}")
                    } else if mark.step_size.abs() < 1e-2 {
                        format!("{v:+.4}")
                    } else {
                        format!("{v:+.3}")
                    }
                })
                .label_formatter(move |name, val| {
                    let v = val.x + x_origin;
                    if name.is_empty() {
                        format!("{v:+.7} {unit_for_fmt}\nSamples / bin: {:.2}", val.y)
                    } else {
                        format!(
                            "{name}\n{v:+.7} {unit_for_fmt}\nSamples / bin: {:.2}",
                            val.y
                        )
                    }
                })
                .show(ui, |plot_ui| {
                    apply_plot_zoom_and_preset_bounds(
                        plot_ui,
                        "cal5700_gum_mc_plot",
                        gum_nonce,
                        (x_lo_rel - 0.14 * x_span, x_hi_rel + 0.14 * x_span),
                        (0.0, y_peak * 1.18),
                        None,
                        None,
                    );
                    if !bars.is_empty() {
                        plot_ui.bar_chart(
                            BarChart::new(bars)
                                .name(format!("Sample Count (n={})", dist.sample_count))
                                .color(pal.accent),
                        );
                    }
                    if !shifted_curve.is_empty() {
                        plot_ui.line(
                            Line::new(shifted_curve)
                                .name(format!(
                                    "GUM Expected Count (ν_eff={:.0})",
                                    dist.effective_dof.min(999.0)
                                ))
                                .width(2.2_f32)
                                .color(pal.cyan),
                        );
                    }
                    plot_ui.vline(
                        VLine::new(dist.interval_68.0 - x_origin)
                            .name("68% Coverage")
                            .style(LineStyle::Dashed { length: 4.0 })
                            .width(1.3_f32)
                            .color(pal.pass),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_68.1 - x_origin)
                            .style(LineStyle::Dashed { length: 4.0 })
                            .width(1.3_f32)
                            .color(pal.pass),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_95.0 - x_origin)
                            .name("95% Coverage")
                            .style(LineStyle::Dashed { length: 6.0 })
                            .width(1.5_f32)
                            .color(pal.good),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_95.1 - x_origin)
                            .style(LineStyle::Dashed { length: 6.0 })
                            .width(1.5_f32)
                            .color(pal.good),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_99.0 - x_origin)
                            .name("99% Coverage")
                            .style(LineStyle::Dotted { spacing: 4.0 })
                            .width(1.3_f32)
                            .color(pal.weak),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_99.1 - x_origin)
                            .style(LineStyle::Dotted { spacing: 4.0 })
                            .width(1.3_f32)
                            .color(pal.weak),
                    );
                    if app.show_spec_lines && spec_ppm > 0.0 {
                        plot_ui.vline(
                            VLine::new(dist.uut_spec_limits.0 - x_origin)
                                .name("±UUT Spec")
                                .style(LineStyle::Dashed { length: 8.0 })
                                .width(1.5_f32)
                                .color(pal.bad),
                        );
                        plot_ui.vline(
                            VLine::new(dist.uut_spec_limits.1 - x_origin)
                                .style(LineStyle::Dashed { length: 8.0 })
                                .width(1.5_f32)
                                .color(pal.bad),
                        );
                    }
                });

            // Overlay sparse diagonal faint red hatched out-of-tolerance danger zones outside ±UUT Spec (#15)
            if app.show_spec_lines
                && spec_ppm > 0.0
                && dist.uut_spec_limits.0 < dist.uut_spec_limits.1
            {
                let tf = &plot_resp.transform;
                let frame_rect = *tf.frame();
                let lo_px = tf
                    .position_from_point(&egui_plot::PlotPoint::new(
                        dist.uut_spec_limits.0 - x_origin,
                        0.0,
                    ))
                    .x
                    .clamp(frame_rect.left(), frame_rect.right());
                let hi_px = tf
                    .position_from_point(&egui_plot::PlotPoint::new(
                        dist.uut_spec_limits.1 - x_origin,
                        0.0,
                    ))
                    .x
                    .clamp(frame_rect.left(), frame_rect.right());

                let left_zone = egui::Rect::from_min_max(
                    egui::pos2(frame_rect.left(), frame_rect.top()),
                    egui::pos2(lo_px, frame_rect.bottom()),
                );
                let right_zone = egui::Rect::from_min_max(
                    egui::pos2(hi_px, frame_rect.top()),
                    egui::pos2(frame_rect.right(), frame_rect.bottom()),
                );
                Self::draw_hatched_danger_rect(ui, left_zone);
                Self::draw_hatched_danger_rect(ui, right_zone);
            }
        });
    }

    fn show_thp_env_plot(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(env) = cal5700_core::LabEnvSummary::from_results(&app.completed_results) else {
            ui.add_space(18.0);
            ui.label(
                RichText::new(
                    "No ambient THP telemetry recorded in the current results. Enable the LAN THP Environmental Sensor in '1. Bench Connection' to log Temperature, Humidity, and Pressure with ±1σ spread per test point.",
                )
                .color(pal.text_muted),
            );
            return;
        };

        ui.horizontal_wrapped(|ui| {
            draw_pill(
                ui,
                &format!("Mean Temp: {:+.2} °C", env.mean_temp_c),
                pal.accent_fg(),
                pal.accent_soft_bg,
            );
            draw_pill(
                ui,
                &format!("Mean RH: {:.1}%", env.mean_rh_pct),
                pal.text_primary,
                pal.card_alt_bg,
            );
            if env.mean_pressure_hpa > 0.0 {
                draw_pill(
                    ui,
                    &format!("Mean Pressure: {:.1} hPa", env.mean_pressure_hpa),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
            draw_pill(
                ui,
                "Whiskers: ±1σ per point",
                pal.text_secondary,
                pal.card_alt_bg,
            );
        });
        ui.add_space(3.0);

        // (point_x, mean_val, std_val) triples for all 3 environmental channels (#1)
        let temp_pts: Vec<(f64, f64, f64)> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some((
                    (i + 1) as f64,
                    r.env_temp_c?,
                    r.env_temp_std_c.unwrap_or(0.0).abs(),
                ))
            })
            .collect();
        let rh_pts: Vec<(f64, f64, f64)> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some((
                    (i + 1) as f64,
                    r.env_rh_pct?,
                    r.env_rh_std_pct.unwrap_or(0.0).abs(),
                ))
            })
            .collect();
        let press_pts: Vec<(f64, f64, f64)> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                Some((
                    (i + 1) as f64,
                    r.env_pressure_hpa?,
                    r.env_pressure_std_hpa.unwrap_or(0.0).abs(),
                ))
            })
            .collect();

        let x_max = (app.completed_results.len().max(4) as f64) + 1.0;
        let bounds_for =
            |pts: &[(f64, f64, f64)], min_half_span: f64, fallback_mid: f64| -> (f64, f64) {
                if pts.is_empty() {
                    return (fallback_mid - min_half_span, fallback_mid + min_half_span);
                }
                let lo = pts.iter().map(|p| p.1 - p.2).fold(f64::INFINITY, f64::min);
                let hi = pts
                    .iter()
                    .map(|p| p.1 + p.2)
                    .fold(f64::NEG_INFINITY, f64::max);
                let mid = 0.5 * (lo + hi);
                let half = ((hi - lo) * 0.65).max(min_half_span);
                (mid - half, mid + half)
            };
        let t_bounds = bounds_for(&temp_pts, 0.35, env.mean_temp_c);
        let rh_bounds = bounds_for(&rh_pts, 1.5, env.mean_rh_pct);
        let pr_bounds = bounds_for(
            &press_pts,
            1.2,
            if env.mean_pressure_hpa > 0.0 {
                env.mean_pressure_hpa
            } else {
                1013.25
            },
        );
        let nonce = app.cal72_plot_bounds_nonce;

        let draw_one_thp = |ui: &mut egui::Ui,
                            id_str: &'static str,
                            title: &str,
                            y_lbl: &'static str,
                            pts: Vec<(f64, f64, f64)>,
                            yb: (f64, f64),
                            col: Color32| {
            ui.label(RichText::new(title).size(12.2).strong().color(col));
            let h = (ui.available_height() - 2.0).max(96.0);
            let pts_for_tip = pts.clone();
            with_subtle_plot_grid(ui, pal, |ui| {
                interactive_plot(id_str, nonce)
                    .height(h)
                    .grid_spacing(13.0..=28.0)
                    .y_grid_spacer(spec_aware_y_grid_spacer(None))
                    .y_axis_formatter(spec_aware_y_axis_formatter(None))
                    .y_axis_min_width(48.0)
                    .x_axis_label("Point #")
                    .y_axis_label(y_lbl)
                    .label_formatter(move |name, val| {
                        let nearest = pts_for_tip
                            .iter()
                            .min_by(|a, b| (a.0 - val.x).abs().total_cmp(&(b.0 - val.x).abs()));
                        if let Some(&(px, py, ps)) = nearest.filter(|p| (p.0 - val.x).abs() <= 0.45)
                        {
                            format!("Point #{:.0}\n{py:.3} ± {ps:.3} {y_lbl}", px)
                        } else if name.is_empty() {
                            format!("Pt {:.1}: {:.3} {y_lbl}", val.x, val.y)
                        } else {
                            format!("{name}\nPt {:.1}: {:.3} {y_lbl}", val.x, val.y)
                        }
                    })
                    .show(ui, |plot_ui| {
                        apply_time_plot_zoom_and_bounds(
                            plot_ui,
                            id_str,
                            nonce,
                            (0.0, x_max),
                            yb,
                            None,
                            None,
                        );
                        if !pts.is_empty() {
                            let cap_dx = (x_max / 85.0).clamp(0.08, 0.25);
                            let whisker_col = col.gamma_multiply(0.75);
                            let mut named_err = false;
                            for &(x, y, s) in &pts {
                                if s > 0.0 {
                                    let mut stem = Line::new(vec![[x, y - s], [x, y + s]])
                                        .color(whisker_col)
                                        .width(1.4_f32);
                                    if !named_err {
                                        stem = stem.name("±1σ Spread");
                                        named_err = true;
                                    }
                                    plot_ui.line(stem);
                                    plot_ui.line(
                                        Line::new(vec![[x - cap_dx, y - s], [x + cap_dx, y - s]])
                                            .color(whisker_col)
                                            .width(1.25_f32),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![[x - cap_dx, y + s], [x + cap_dx, y + s]])
                                            .color(whisker_col)
                                            .width(1.25_f32),
                                    );
                                }
                            }
                            let xy: Vec<[f64; 2]> = pts.iter().map(|&(x, y, _)| [x, y]).collect();
                            plot_ui
                                .line(Line::new(xy.clone()).name(title).width(2.0_f32).color(col));
                            plot_ui.points(Points::new(xy).radius(4.2_f32).color(col));
                        }
                    });
            });
        };

        // 1x3 horizontal layout for Temperature, Relative Humidity, and Pressure (stacks cleanly on narrow panes)
        if ui.available_width() >= 680.0 {
            ui.columns(3, |cols| {
                draw_one_thp(
                    &mut cols[0],
                    "cal5700_thp_temp_plot",
                    "Temperature (°C)",
                    "°C",
                    temp_pts,
                    t_bounds,
                    pal.cyan,
                );
                draw_one_thp(
                    &mut cols[1],
                    "cal5700_thp_rh_plot",
                    "Relative Humidity (%RH)",
                    "%RH",
                    rh_pts,
                    rh_bounds,
                    pal.pass,
                );
                draw_one_thp(
                    &mut cols[2],
                    "cal5700_thp_press_plot",
                    "Barometric Pressure (hPa)",
                    "hPa",
                    press_pts,
                    pr_bounds,
                    pal.good,
                );
            });
        } else {
            draw_one_thp(
                ui,
                "cal5700_thp_temp_plot",
                "Temperature (°C)",
                "°C",
                temp_pts,
                t_bounds,
                pal.cyan,
            );
            draw_one_thp(
                ui,
                "cal5700_thp_rh_plot",
                "Relative Humidity (%RH)",
                "%RH",
                rh_pts,
                rh_bounds,
                pal.pass,
            );
            draw_one_thp(
                ui,
                "cal5700_thp_press_plot",
                "Barometric Pressure (hPa)",
                "hPa",
                press_pts,
                pr_bounds,
                pal.good,
            );
        }
    }
}
