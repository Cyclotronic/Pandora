//! Workspace 3 (Top Half): Scientific Graphing & Tolerance Inspection Card (`57xxCal`):
//! - `Overview`: Cleveland dot-and-interval tolerance gauge with nested `±30%` / `±60%` / `±100%`
//!   specification bands and `±U(k=2)` Student-`t` uncertainty whiskers on Before & After means.
//! - `Sample detail`: Multi-reading burst inspection with `Pre / Post / Both` toggle, shaded `±1σ`
//!   band, Hampel/MAD outlier rings, and Student-`t` settling trend line.
//! - `Burst analysis`: Live streaming / selected-point strip chart with optional `3458A ΔT` overlay.
//! - `% of spec`: Grouped Pre- vs Post-Trim bar chart against `±30%` / `±60%` / `±100%` spec bands.
//! - `Constant shifts`: EEPROM calibration constant shift (`ppm Δ`) bar chart.

use crate::app::Cal5700App;
use crate::theme::{
    apply_time_plot_zoom_and_bounds, card_frame, draw_pill, interactive_plot,
    update_and_draw_ab_delta_cursors, with_subtle_plot_grid, Palette,
};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{
    Bar, BarChart, HLine, Legend, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon, VLine,
};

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
                        if let Some(sel_pt) = app
                            .selected_result_idx
                            .and_then(|i| app.completed_results.get(i))
                            .or_else(|| app.completed_results.last())
                            .cloned()
                        {
                            if ui
                                .small_button("Export Suncal (.yaml)")
                                .on_hover_text(
                                    "Exports this test point's Type A + Type B uncertainty budget to a Sandia PSL Suncal-compatible .yaml project file",
                                )
                                .clicked()
                            {
                                app.export_suncal_yaml_only_for_point(&sel_pt);
                            }
                            let is_running_suncal = app.suncal_running_point.is_some();
                            if ui
                                .add_enabled(
                                    !is_running_suncal,
                                    egui::Button::new("Run Suncal PDF").small(),
                                )
                                .on_hover_text(
                                    "Saves the Sandia Suncal .yaml file, invokes the host 'suncal' Python installation, and links the generated PDF report",
                                )
                                .clicked()
                            {
                                app.trigger_host_suncal_for_point(&sel_pt);
                            }
                            if is_running_suncal {
                                draw_pill(ui, "Running Suncal…", Color32::WHITE, pal.accent);
                            }
                            if let Some((yaml_p, pdf_p)) =
                                app.suncal_reports.get(&sel_pt.index).cloned()
                            {
                                if pdf_p.exists()
                                    && ui
                                        .add(egui::Link::new(
                                            RichText::new("📄 Open Suncal PDF")
                                                .strong()
                                                .color(pal.accent_fg()),
                                        ))
                                        .on_hover_text(format!(
                                            "Open Sandia Suncal PDF report:\nPDF: {}\nYAML: {}",
                                            pdf_p.display(),
                                            yaml_p.display()
                                        ))
                                        .clicked()
                                {
                                    Cal5700App::open_file_with_os_default(&pdf_p);
                                }
                            }
                        }
                    }
                } else if app.plot_tab == Self::SAMPLES {
                    ui.separator();
                    ui.selectable_value(&mut app.sample_detail_stage_mode, 0, "Active Stage");
                    ui.selectable_value(&mut app.sample_detail_stage_mode, 1, "As-Found + As-Left");
                    ui.selectable_value(&mut app.sample_detail_stage_mode, 2, "As-Found Only");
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
        let Some(r) = app
            .selected_result_idx
            .and_then(|i| app.completed_results.get(i))
            .or_else(|| app.completed_results.last())
            .cloned()
        else {
            if !app.live_pre_samples.is_empty() {
                Self::show_strip_chart(app, ui, pal);
                return;
            }
            ui.heading("Error vs Specification & Point Inspection");
            ui.label(
                RichText::new(
                    "Completed verification and range-adjustment points appear here with ±U(k=2) uncertainty bars against ±30% / ±60% / ±100% specification limits.",
                )
                .color(pal.text_muted),
            );
            return;
        };

        let detail = app.plot_tab == Self::SAMPLES;
        let before = &r.pre_stats;
        let after = r.post_stats.as_ref();
        let active = after.unwrap_or(before);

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
            let act_grade = r.stage_grade_by_total_uncert(active);
            let act_verdict = r.stage_verdict(active);
            let act_pct = r.stage_pct_of_uut_spec(active);
            draw_pill(
                ui,
                &format!("{} • {act_grade:?} ({act_pct:+.1}% UUT Spec)", act_verdict.short_label()),
                Color32::WHITE,
                pal.grade_color(act_grade),
            );
            if let Some(tur) = r.stage_tur(active) {
                draw_pill(
                    ui,
                    &format!("TUR {tur:.2}:1"),
                    pal.text_primary,
                    pal.card_alt_bg,
                );
            }
            let u_meas = r
                .measurement_uncert_ppm(active)
                .unwrap_or(active.expanded_u_k2_ppm);
            let tot_u = r.total_uncertainty_ppm(active);
            let kept_n = active.effective_kept_count();
            let rej_n = active.effective_discarded_count();
            let n_note = if rej_n > 0 {
                format!("kept {kept_n}, rej {rej_n}")
            } else {
                format!("n={kept_n}")
            };
            ui.label(
                RichText::new(format!(
                    "Med: {:+.2}  •  DMM Unc: ±{u_meas:.2}  •  UUT Spec: ±{:.2}  •  Total Unc (RSS): ±{tot_u:.2} ppm ({n_note})",
                    active.median_ppm,
                    r.spec_ppm,
                ))
                .monospace()
                .size(12.0)
                .color(pal.text_secondary),
            );
            if app.plot_tab != Self::OVERVIEW || app.gum_view_mode != 1 {
                let busy = app.suncal_running_point.is_some();
                if ui
                    .add_enabled(!busy, egui::Button::new("Run Suncal PDF").small())
                    .on_hover_text(
                        "Saves the Sandia Suncal .yaml file for this point, runs host 'suncal', and links the PDF report",
                    )
                    .clicked()
                {
                    app.trigger_host_suncal_for_point(&r);
                }
                if let Some((yaml_p, pdf_p)) = app.suncal_reports.get(&r.index).cloned() {
                    if pdf_p.exists()
                        && ui
                            .add(egui::Link::new(
                                RichText::new("📄 Open Suncal PDF")
                                    .strong()
                                    .color(pal.accent_fg()),
                            ))
                            .on_hover_text(format!(
                                "Open Sandia Suncal PDF report:\nPDF: {}\nYAML: {}",
                                pdf_p.display(),
                                yaml_p.display()
                            ))
                            .clicked()
                    {
                        Cal5700App::open_file_with_os_default(&pdf_p);
                    }
                }
            }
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
                ^ (app.sample_detail_stage_mode as u64)
                ^ ((show_uncert_bars as u64) << 20)
                ^ app.cal72_plot_bounds_nonce;

            with_subtle_plot_grid(ui, pal, |ui| {
                interactive_plot("point_samples_detail", detail_nonce)
                    .legend(
                        Legend::default()
                            .position(egui_plot::Corner::LeftTop)
                            .background_alpha(0.72),
                    )
                    .grid_spacing(18.0..=44.0)
                    .y_axis_min_width(52.0)
                    .x_axis_label("Reading Index")
                    .y_axis_label("Error (ppm)")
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
            let use_post = after.is_some_and(|s| !s.readings.is_empty());
            Self::show_gum_mc_plot(app, &r, use_post, ui, pal);
        } else {
            // KPI Row + Cleveland Dot-and-Interval Tolerance Gauge
            ui.add_space(4.0);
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
                        let post_u = r.measurement_uncert_ppm(ps).unwrap_or(ps.expanded_u_k2_ppm);
                        format!("{:+.2} ± {post_u:.2} ppm", ps.mean_ppm)
                    }
                    None => "As-Found Only".to_string(),
                };
                cols[1].label(
                    RichText::new(post_txt)
                        .monospace()
                        .size(22.0)
                        .strong()
                        .color(pal.good),
                );

                let tot_u = r.total_uncertainty_ppm(active);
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

            ui.add_space(4.0);
            let spec = r.total_uncertainty_ppm(active).abs().max(1e-3);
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
            ^ ((show_uncert_bars as u64) << 20);

        with_subtle_plot_grid(ui, pal, |ui| {
            let plot = interactive_plot("cal5700_strip_chart", strip_nonce)
                .legend(Legend::default())
                .grid_spacing(34.0..=84.0)
                .x_axis_label(x_lbl)
                .y_axis_label(y_lbl);

            plot.show(ui, |plot_ui| {
                let mut x_max = 10.0_f64;
                let mut y_min = -1.0_f64;
                let mut y_max = 1.0_f64;
                if let Some(sel_idx) = app.selected_result_idx {
                    if let Some(r) = app.completed_results.get(sel_idx) {
                        let vals = if app.plot_y_ppm {
                            &r.pre_stats.errors_ppm
                        } else {
                            &r.pre_stats.readings
                        };
                        x_max = (vals.len().max(2) as f64) + 1.0;
                        let tot_bar = if show_uncert_bars {
                            let u_ppm = r.total_uncertainty_ppm(&r.pre_stats).abs();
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
                        x_max = if app.plot_x_elapsed {
                            last.elapsed_secs.max(1.0) * 1.05
                        } else {
                            (last.sample_index + 2) as f64
                        };
                    }
                    let mut first = true;
                    for s in app
                        .live_pre_samples
                        .iter()
                        .chain(app.live_post_samples.iter())
                    {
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
                }
                let pad_y = ((y_max - y_min).abs() * 0.15).max(1e-6);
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
                                    .name(format!("{} As-Left", r.point_label))
                                    .width(2.2_f32)
                                    .color(pal.good),
                            );
                            plot_ui.points(
                                Points::new(post_series)
                                    .name("As-Left Samples")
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
                .grid_spacing(34.0..=84.0)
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
                    .grid_spacing(34.0..=84.0)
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
                    "Capture a 5700/5720A EEPROM backup in '4. Calibration Constants' to plot constant shifts.",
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

        let prec = if app.gum_hist_in_ppm { 3 } else { 6 };
        ui.label(
            RichText::new(format!(
                "μ = {:+.*} {u}  •  u_c = {:.*} {u}  •  95% MC: [{:+.*}, {:+.*}] {u}  •  99% MC: [{:+.*}, {:+.*}] {u}  •  ν_eff = {:.0}",
                prec,
                dist.mean_value,
                prec,
                dist.combined_std_uncert,
                prec,
                dist.interval_95.0,
                prec,
                dist.interval_95.1,
                prec,
                dist.interval_99.0,
                prec,
                dist.interval_99.1,
                dist.effective_dof.min(9999.0),
                u = dist.unit_label
            ))
            .monospace()
            .size(11.6)
            .color(pal.text_secondary),
        );

        let x_lo_mc = dist
            .bin_centers
            .first()
            .copied()
            .unwrap_or(dist.mean_value - 1.0)
            - dist.bin_width;
        let x_hi_mc = dist
            .bin_centers
            .last()
            .copied()
            .unwrap_or(dist.mean_value + 1.0)
            + dist.bin_width;
        let mc_span = (x_hi_mc - x_lo_mc).abs().max(1e-12);
        let y_peak = dist
            .mc_density
            .iter()
            .copied()
            .chain(dist.gum_curve_points.iter().map(|p| p[1]))
            .fold(0.0_f64, f64::max)
            .max(1e-9);

        let gum_nonce = ((r.index as u64) << 12)
            ^ ((use_post as u64) << 4)
            ^ (app.gum_hist_in_ppm as u64)
            ^ app.cal72_plot_bounds_nonce;
        let x_lbl = if app.gum_hist_in_ppm {
            "Deviation from Nominal (ppm)".to_string()
        } else {
            format!("Measured Value ({})", dist.unit_label)
        };

        let bars: Vec<Bar> = dist
            .bin_centers
            .iter()
            .zip(dist.mc_density.iter())
            .map(|(&cx, &dens)| {
                Bar::new(cx, dens)
                    .width(dist.bin_width * 0.92)
                    .fill(pal.accent.gamma_multiply(0.42))
                    .stroke(egui::Stroke::new(0.6_f32, pal.accent.gamma_multiply(0.75)))
            })
            .collect();

        with_subtle_plot_grid(ui, pal, |ui| {
            interactive_plot("cal5700_gum_mc_plot", gum_nonce)
                .legend(
                    Legend::default()
                        .position(egui_plot::Corner::LeftTop)
                        .background_alpha(0.72),
                )
                .grid_spacing(22.0..=52.0)
                .y_axis_min_width(48.0)
                .x_axis_label(x_lbl)
                .y_axis_label("Density")
                .show(ui, |plot_ui| {
                    apply_time_plot_zoom_and_bounds(
                        plot_ui,
                        "cal5700_gum_mc_plot",
                        gum_nonce,
                        (x_lo_mc - 0.12 * mc_span, x_hi_mc + 0.12 * mc_span),
                        (0.0, y_peak * 1.18),
                        None,
                        None,
                    );
                    plot_ui.bar_chart(
                        BarChart::new(bars)
                            .name("Monte Carlo (JCGM 101, M=25k)")
                            .color(pal.accent),
                    );
                    plot_ui.line(
                        Line::new(dist.gum_curve_points.clone())
                            .name(format!(
                                "GUM PDF (ν_eff={:.0})",
                                dist.effective_dof.min(999.0)
                            ))
                            .width(2.2_f32)
                            .color(pal.cyan),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_68.0)
                            .name("68% Coverage")
                            .style(LineStyle::Dashed { length: 4.0 })
                            .width(1.3_f32)
                            .color(pal.pass),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_68.1)
                            .style(LineStyle::Dashed { length: 4.0 })
                            .width(1.3_f32)
                            .color(pal.pass),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_95.0)
                            .name("95% Coverage")
                            .style(LineStyle::Dashed { length: 6.0 })
                            .width(1.5_f32)
                            .color(pal.good),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_95.1)
                            .style(LineStyle::Dashed { length: 6.0 })
                            .width(1.5_f32)
                            .color(pal.good),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_99.0)
                            .name("99% Coverage")
                            .style(LineStyle::Dotted { spacing: 4.0 })
                            .width(1.3_f32)
                            .color(pal.weak),
                    );
                    plot_ui.vline(
                        VLine::new(dist.interval_99.1)
                            .style(LineStyle::Dotted { spacing: 4.0 })
                            .width(1.3_f32)
                            .color(pal.weak),
                    );
                    if app.show_spec_lines && r.spec_ppm > 0.0 {
                        plot_ui.vline(
                            VLine::new(dist.uut_spec_limits.0)
                                .name("±UUT Spec")
                                .style(LineStyle::Dashed { length: 8.0 })
                                .width(1.4_f32)
                                .color(pal.bad),
                        );
                        plot_ui.vline(
                            VLine::new(dist.uut_spec_limits.1)
                                .style(LineStyle::Dashed { length: 8.0 })
                                .width(1.4_f32)
                                .color(pal.bad),
                        );
                    }
                });
        });
    }

    fn show_thp_env_plot(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        let Some(env) = cal5700_core::LabEnvSummary::from_results(&app.completed_results) else {
            ui.add_space(18.0);
            ui.label(
                RichText::new(
                    "No ambient THP telemetry recorded in the current results. Enable the external Temperature / Humidity / Pressure sensor in '1. Connect & Setup' to log ambient conditions per test point.",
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
        });
        ui.add_space(3.0);

        let temp_pts: Vec<[f64; 2]> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| Some([(i + 1) as f64, r.env_temp_c?]))
            .collect();
        let rh_delta_pts: Vec<[f64; 2]> = app
            .completed_results
            .iter()
            .enumerate()
            .filter_map(|(i, r)| {
                let rh = r.env_rh_pct?;
                Some([
                    (i + 1) as f64,
                    env.mean_temp_c + (rh - env.mean_rh_pct) * 0.1,
                ])
            })
            .collect();

        let mut y_min = env.mean_temp_c - 0.5;
        let mut y_max = env.mean_temp_c + 0.5;
        for &[_, y] in temp_pts.iter().chain(rh_delta_pts.iter()) {
            y_min = y_min.min(y - 0.15);
            y_max = y_max.max(y + 0.15);
        }
        let x_max = (app.completed_results.len().max(4) as f64) + 1.0;

        with_subtle_plot_grid(ui, pal, |ui| {
            interactive_plot("cal5700_thp_env_plot", app.cal72_plot_bounds_nonce)
                .legend(
                    Legend::default()
                        .position(egui_plot::Corner::LeftTop)
                        .background_alpha(0.72),
                )
                .grid_spacing(24.0..=56.0)
                .x_axis_label("Test Point #")
                .y_axis_label("Temp (°C)")
                .show(ui, |plot_ui| {
                    apply_time_plot_zoom_and_bounds(
                        plot_ui,
                        "cal5700_thp_env_plot",
                        app.cal72_plot_bounds_nonce,
                        (0.0, x_max),
                        (y_min, y_max),
                        None,
                        None,
                    );
                    plot_ui.line(
                        Line::new(temp_pts.clone())
                            .name("Ambient Temp (°C)")
                            .width(2.0_f32)
                            .color(pal.cyan),
                    );
                    plot_ui.points(Points::new(temp_pts).radius(4.5_f32).color(pal.cyan));
                    if !rh_delta_pts.is_empty() {
                        plot_ui.line(
                            Line::new(rh_delta_pts)
                                .name("ΔRH Overlay (0.1 °C / %RH)")
                                .style(LineStyle::Dashed { length: 6.0 })
                                .width(1.6_f32)
                                .color(pal.pass),
                        );
                    }
                });
        });
    }
}
