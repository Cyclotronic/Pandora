//! Workspace 3 (Top Half): Scientific Graphing & Tolerance Inspection Card (`57xxCal`):
//! - `Overview`: Cleveland dot-and-interval tolerance gauge with nested `±30%` / `±60%` / `±100%`
//!   specification bands and `±U(k=2)` Student-`t` uncertainty whiskers on Before & After means.
//! - `Sample detail`: Multi-reading burst inspection with `Pre / Post / Both` toggle, shaded `±1σ`
//!   band, Hampel/MAD outlier rings, and Student-`t` settling trend line.
//! - `Burst analysis`: Live streaming / selected-point strip chart with optional `3458A ΔT` overlay.
//! - `% of spec`: Grouped Pre- vs Post-Trim bar chart against `±30%` / `±60%` / `±100%` spec bands.
//! - `Constant shifts`: EEPROM calibration constant shift (`ppm Δ`) bar chart.

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{
    Bar, BarChart, HLine, Legend, Line, LineStyle, MarkerShape, Plot, PlotPoints, Points, Polygon,
};

pub struct PlotsPanel;

impl PlotsPanel {
    pub const OVERVIEW: usize = 3;
    pub const SAMPLES: usize = 4;

    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut app.plot_tab, Self::OVERVIEW, "Tolerance Gauge");
                ui.selectable_value(&mut app.plot_tab, Self::SAMPLES, "Sample Detail");
                ui.separator();
                ui.selectable_value(&mut app.plot_tab, 0, "Live / Strip Chart");
                ui.selectable_value(
                    &mut app.plot_tab,
                    1,
                    format!("% of Spec ({} pts)", app.completed_results.len()),
                );
                ui.selectable_value(&mut app.plot_tab, 2, "Constant Shifts");

                if app.plot_tab == Self::SAMPLES {
                    ui.separator();
                    ui.selectable_value(&mut app.sample_detail_stage_mode, 0, "Active Stage");
                    ui.selectable_value(&mut app.sample_detail_stage_mode, 1, "Pre + Post");
                    ui.selectable_value(&mut app.sample_detail_stage_mode, 2, "Pre Only");
                } else if app.plot_tab == 0 {
                    ui.separator();
                    ui.checkbox(&mut app.plot_y_ppm, "ppm");
                    ui.checkbox(&mut app.plot_x_elapsed, "Time (s)");
                    ui.checkbox(&mut app.show_spec_lines, "±Spec");
                    ui.checkbox(&mut app.show_sigma_band, "±1σ");
                    ui.checkbox(&mut app.show_drift_line, "Drift");
                    ui.checkbox(&mut app.show_temp_overlay, "ΔT");

                    if let Some(sel_idx) = app.selected_result_idx {
                        if let Some(r) = app.completed_results.get(sel_idx) {
                            draw_pill(
                                ui,
                                &format!("#{}: {} {}", r.index + 1, r.function, r.point_label),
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
                _ => Self::show_point(app, ui, pal),
            }
        });
    }

    fn show_point(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
            .or_else(|| app.completed_results.last())
        else {
            if !app.live_pre_samples.is_empty() {
                Self::show_strip_chart(app, ui, pal);
                return;
            }
            ui.heading("Tolerance Gauge & Point Inspection");
            ui.label(
                RichText::new(
                    "Completed verification and range-trim points appear here with ±U(k=2) uncertainty bars against nested ±30% / ±60% / ±100% specification zones.",
                )
                .color(pal.text_muted),
            );
            return;
        };

        let detail = app.plot_tab == Self::SAMPLES;
        let before = &r.pre_stats;
        let after = r.post_stats.as_ref();
        let active = after.unwrap_or(before);

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(format!("{}  ({})", r.point_label, r.function))
                    .size(17.5)
                    .strong(),
            );
            draw_pill(
                ui,
                &format!("Point #{} • {}", r.index + 1, r.range_token),
                pal.accent_fg(),
                pal.accent_soft_bg,
            );
            draw_pill(
                ui,
                &format!(
                    "{:?} ({:+.1}% Spec)",
                    r.effective_grade(),
                    r.effective_pct_of_spec()
                ),
                Color32::WHITE,
                pal.grade_color(r.effective_grade()),
            );
            if let Some(tur) = r.tur {
                draw_pill(
                    ui,
                    &format!("TUR {tur:.2}:1"),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
            ui.label(
                RichText::new(format!(
                    "U(95%, k={:.2}): ±{:.3} ppm  •  1σ: {:.3} ppm (n={})",
                    active.coverage_k95,
                    active.expanded_u_k2_ppm,
                    active.stdev_ppm,
                    active.readings.len()
                ))
                .monospace()
                .size(12.2)
                .color(pal.text_secondary),
            );
        });

        if detail {
            ui.add_space(3.0);
            let has_post = after.is_some_and(|s| !s.errors_ppm.is_empty());
            let show_pre = match app.sample_detail_stage_mode {
                0 => !has_post && !before.errors_ppm.is_empty(),
                1 => !before.errors_ppm.is_empty(),
                _ => !before.errors_ppm.is_empty(),
            };
            let show_post = match app.sample_detail_stage_mode {
                0 => has_post,
                1 => has_post,
                _ => false,
            };

            Plot::new((
                "point_samples_detail",
                r.index,
                app.sample_detail_stage_mode,
            ))
            .legend(
                Legend::default()
                    .position(egui_plot::Corner::LeftTop)
                    .background_alpha(0.72),
            )
            .show_grid([true, true])
            .grid_spacing(18.0..=44.0)
            .y_axis_min_width(52.0)
            .show_background(false)
            .x_axis_label("Reading Index")
            .y_axis_label("Deviation from Nominal (ppm)")
            .show(ui, |p| {
                p.hline(
                    HLine::new(0.0)
                        .color(pal.border_strong)
                        .style(LineStyle::Dashed { length: 4.0 }),
                );
                if show_pre {
                    let n = before.errors_ppm.len();
                    if n >= 2 && before.stdev_ppm > 0.0 && !show_post {
                        let poly = vec![
                            [1.0, before.mean_ppm - before.stdev_ppm],
                            [n as f64, before.mean_ppm - before.stdev_ppm],
                            [n as f64, before.mean_ppm + before.stdev_ppm],
                            [1.0, before.mean_ppm + before.stdev_ppm],
                        ];
                        p.polygon(
                            Polygon::new(PlotPoints::from(poly))
                                .name("Pre ±1σ Band")
                                .fill_color(pal.pass.gamma_multiply(0.16))
                                .stroke(egui::Stroke::new(0.8_f32, pal.pass.gamma_multiply(0.45))),
                        );
                        p.hline(
                            HLine::new(before.mean_ppm)
                                .name(format!("Before Mean ({:+.2} ppm)", before.mean_ppm))
                                .color(pal.pass)
                                .width(1.6_f32)
                                .style(LineStyle::Dashed { length: 5.0 }),
                        );
                    }
                    let pts: Vec<[f64; 2]> = before
                        .errors_ppm
                        .iter()
                        .enumerate()
                        .map(|(i, &v)| [(i + 1) as f64, v])
                        .collect();
                    p.points(
                        Points::new(pts)
                            .name(format!("Before Readings (n={})", before.errors_ppm.len()))
                            .color(pal.pass)
                            .radius(4.8_f32)
                            .shape(MarkerShape::Diamond),
                    );
                }
                if show_post {
                    if let Some(ps) = after {
                        let n = ps.errors_ppm.len();
                        if n >= 2 && ps.stdev_ppm > 0.0 {
                            let poly = vec![
                                [1.0, ps.mean_ppm - ps.stdev_ppm],
                                [n as f64, ps.mean_ppm - ps.stdev_ppm],
                                [n as f64, ps.mean_ppm + ps.stdev_ppm],
                                [1.0, ps.mean_ppm + ps.stdev_ppm],
                            ];
                            p.polygon(
                                Polygon::new(PlotPoints::from(poly))
                                    .name("Post ±1σ Band")
                                    .fill_color(pal.good.gamma_multiply(0.16))
                                    .stroke(egui::Stroke::new(
                                        0.8_f32,
                                        pal.good.gamma_multiply(0.45),
                                    )),
                            );
                            p.hline(
                                HLine::new(ps.mean_ppm)
                                    .name(format!("After Mean ({:+.2} ppm)", ps.mean_ppm))
                                    .color(pal.good)
                                    .width(1.6_f32)
                                    .style(LineStyle::Dashed { length: 5.0 }),
                            );
                        }
                        let pts: Vec<[f64; 2]> = ps
                            .errors_ppm
                            .iter()
                            .enumerate()
                            .map(|(i, &v)| [(i + 1) as f64, v])
                            .collect();
                        p.points(
                            Points::new(pts)
                                .name(format!("After Readings (n={n})"))
                                .color(pal.good)
                                .radius(5.0_f32)
                                .shape(MarkerShape::Circle),
                        );
                    }
                }
            });
        } else {
            // KPI Row + Cleveland Dot-and-Interval Tolerance Gauge
            ui.add_space(4.0);
            ui.columns(3, |cols| {
                cols[0].weak(format!(
                    "Before Trim (Mean ± U95, k={:.2})",
                    before.coverage_k95
                ));
                let pre_txt = if before.readings.is_empty() {
                    "—".to_string()
                } else {
                    format!(
                        "{:+.2} ± {:.2} ppm",
                        before.mean_ppm, before.expanded_u_k2_ppm
                    )
                };
                cols[0].label(
                    RichText::new(pre_txt)
                        .monospace()
                        .size(20.0)
                        .strong()
                        .color(pal.pass),
                );

                let k_post = after.map(|s| s.coverage_k95).unwrap_or(before.coverage_k95);
                cols[1].weak(format!("After Trim (Mean ± U95, k={k_post:.2})"));
                let post_txt = match after.filter(|s| !s.readings.is_empty()) {
                    Some(ps) => format!("{:+.2} ± {:.2} ppm", ps.mean_ppm, ps.expanded_u_k2_ppm),
                    None => "As-Found Only".to_string(),
                };
                cols[1].label(
                    RichText::new(post_txt)
                        .monospace()
                        .size(22.0)
                        .strong()
                        .color(pal.good),
                );

                cols[2].weak("SM Rev 2 Specification (100% Limit)");
                cols[2].label(
                    RichText::new(format!("±{:.2} ppm", r.spec_ppm))
                        .monospace()
                        .size(20.0)
                        .strong()
                        .color(pal.text_primary),
                );
            });

            ui.add_space(4.0);
            let spec = r.spec_ppm.abs().max(1e-3);
            let mut lo = -spec * 1.18;
            let mut hi = spec * 1.18;
            for s in std::iter::once(before)
                .chain(after)
                .filter(|s| !s.readings.is_empty())
            {
                lo = lo.min(s.mean_ppm - s.expanded_u_k2_ppm - 0.08 * spec);
                hi = hi.max(s.mean_ppm + s.expanded_u_k2_ppm + 0.08 * spec);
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
                    egui::FontId::monospace(11.0),
                    col,
                );
            }

            // Draw Before & After dot-and-interval markers with `±U(k=2)` whiskers
            for (lbl, stats_opt, y_row, lbl_dy, color, filled) in [
                (
                    "Before",
                    Some(before),
                    y_mid + 4.5,
                    13.5_f32,
                    pal.pass,
                    false,
                ),
                ("After", after, y_mid - 4.5, -17.0_f32, pal.good, true),
            ] {
                if let Some(s) = stats_opt.filter(|s| !s.readings.is_empty()) {
                    let cx = x(s.mean_ppm);
                    let lx = x(s.mean_ppm - s.expanded_u_k2_ppm);
                    let rx = x(s.mean_ppm + s.expanded_u_k2_ppm);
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
                        egui::FontId::proportional(11.8),
                        color,
                    );
                }
            }
        }
    }

    fn show_strip_chart(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let x_lbl = if app.plot_x_elapsed && app.selected_result_idx.is_none() {
            "Elapsed Time (s)"
        } else {
            "Sample Number"
        };
        let y_lbl = if app.plot_y_ppm {
            "Error from Nominal (ppm)"
        } else {
            "Measured Value"
        };

        let plot = Plot::new("cal5700_strip_chart")
            .legend(Legend::default())
            .show_grid([true, true])
            .grid_spacing(34.0..=84.0)
            .show_background(false)
            .x_axis_label(x_lbl)
            .y_axis_label(y_lbl);

        plot.show(ui, |plot_ui| {
            if let Some(sel_idx) = app.selected_result_idx {
                if let Some(r) = app.completed_results.get(sel_idx) {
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
                    plot_ui.line(
                        Line::new(pre_series.clone())
                            .name(format!("{} Pre-Trim", r.point_label))
                            .width(2.0_f32)
                            .color(pal.pass),
                    );
                    plot_ui.points(
                        Points::new(pre_series)
                            .name("Pre Samples")
                            .radius(4.4_f32)
                            .shape(MarkerShape::Diamond)
                            .color(pal.pass),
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

                    if let Some(ref ps) = r.post_stats {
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
                        plot_ui.line(
                            Line::new(post_series.clone())
                                .name(format!("{} Post-Trim", r.point_label))
                                .width(2.2_f32)
                                .color(pal.good),
                        );
                        plot_ui.points(
                            Points::new(post_series)
                                .name("Post Samples")
                                .radius(4.4_f32)
                                .shape(MarkerShape::Circle)
                                .color(pal.good),
                        );
                    }

                    let active = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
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
                        if app.show_drift_line && active.is_trending && active.errors_ppm.len() >= 2
                        {
                            let n = active.errors_ppm.len();
                            let xm = (n - 1) as f64 * 0.5;
                            let y0 = active.mean_ppm + active.slope_ppm_per_read * (0.0 - xm);
                            let y1 =
                                active.mean_ppm + active.slope_ppm_per_read * ((n - 1) as f64 - xm);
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
                plot_ui.line(
                    Line::new(pre_pts.clone())
                        .name(format!("Live Pre ({})", app.active_point_label))
                        .width(2.0_f32)
                        .color(pal.pass),
                );
                plot_ui.points(Points::new(pre_pts).radius(4.4_f32).color(pal.pass));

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
                    if let Some(t0) = app.live_pre_samples.first().and_then(|s| s.meter_temp_c) {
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
                plot_ui.line(
                    Line::new(post_pts.clone())
                        .name(format!("Live Post ({})", app.active_point_label))
                        .width(2.2_f32)
                        .color(pal.good),
                );
                plot_ui.points(Points::new(post_pts).radius(4.4_f32).color(pal.good));
            }
        });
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

        Plot::new("cal5700_pct_spec_bars")
            .legend(Legend::default())
            .show_grid([true, true])
            .grid_spacing(34.0..=84.0)
            .show_background(false)
            .x_axis_label("Test Point #")
            .y_axis_label("% of SM Rev 2 Specification")
            .show(ui, |plot_ui| {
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
                    plot_ui.bar_chart(BarChart::new(pre_bars).name("Pre-Trim (% Spec)"));
                }
                if !post_bars.is_empty() {
                    plot_ui.bar_chart(BarChart::new(post_bars).name("Post-Trim (% Spec)"));
                }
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

            Plot::new("cal5700_vault_shift_plot")
                .legend(Legend::default())
                .show_grid([true, true])
                .grid_spacing(34.0..=84.0)
                .show_background(false)
                .x_axis_label("Changed Calibration Constant #")
                .y_axis_label("Shift (ppm Δ)")
                .show(ui, |plot_ui| {
                    plot_ui.bar_chart(BarChart::new(bars).name(format!(
                        "{} vs {} (ppm Δ)",
                        diff.left_label, diff.right_label
                    )));
                });
        } else {
            ui.add_space(24.0);
            ui.label(
                RichText::new(
                    "Capture a 5700/5720A EEPROM backup in '4. Cal Data Vault' to plot constant shifts.",
                )
                .color(pal.text_muted),
            );
        }
    }
}
