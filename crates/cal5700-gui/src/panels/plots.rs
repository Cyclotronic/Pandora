//! Workspace 3 (Top Half): Interactive `egui_plot` Graphing Card:
//! 1. Sample Burst & Settling Strip Chart (Pre, Post, ±1σ, Drift Fit, >2.5σ Outliers, ±Spec, 3458A ΔT)
//! 2. Pre vs Post `% of Spec` Summary Bar Chart
//! 3. Calibration Constant Shift (`ppm Δ`) Bar Chart

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, Palette};
use eframe::egui::{self, Color32, RichText};
use egui_plot::{Bar, BarChart, HLine, Legend, Line, LineStyle, MarkerShape, Plot, Points};

pub struct PlotsPanel;

impl PlotsPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut app.plot_tab, 0, "1. Burst Strip-Chart");
                ui.selectable_value(
                    &mut app.plot_tab,
                    1,
                    format!("2. % of Spec ({} pts)", app.completed_results.len()),
                );
                ui.selectable_value(&mut app.plot_tab, 2, "3. Constant Shifts");

                if app.plot_tab == 0 {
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
                        if ui.small_button("Live").clicked() {
                            app.selected_result_idx = None;
                        }
                    }
                }
            });

            ui.add_space(4.0);
            match app.plot_tab {
                0 => Self::show_strip_chart(app, ui, pal),
                1 => Self::show_pct_spec_bars(app, ui, pal),
                _ => Self::show_vault_shift_plot(app, ui, pal),
            }
        });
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
            .x_axis_label(x_lbl)
            .y_axis_label(y_lbl);

        plot.show(ui, |plot_ui| {
            // Inspect user-selected completed point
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
                            .radius(4.5_f32)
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
                                .name(">2.5σ Outlier")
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
                                .radius(4.5_f32)
                                .shape(MarkerShape::Square)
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
                        if app.show_sigma_band && active.stdev_ppm > 0.0 {
                            plot_ui.hline(
                                HLine::new(active.mean_ppm + active.stdev_ppm)
                                    .style(LineStyle::Dashed { length: 5.0 })
                                    .color(pal.weak)
                                    .name("+1σ"),
                            );
                            plot_ui.hline(
                                HLine::new(active.mean_ppm - active.stdev_ppm)
                                    .style(LineStyle::Dashed { length: 5.0 })
                                    .color(pal.weak)
                                    .name("-1σ"),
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
                                    .name("Linear Drift")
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
                plot_ui.points(Points::new(pre_pts).radius(4.5_f32).color(pal.pass));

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
                plot_ui.points(Points::new(post_pts).radius(4.5_f32).color(pal.good));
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
            .x_axis_label("Test Point #")
            .y_axis_label("% of SM Rev 2 Specification")
            .show(ui, |plot_ui| {
                plot_ui.hline(HLine::new(100.0).color(pal.bad).name("+100% Spec Limit"));
                plot_ui.hline(HLine::new(-100.0).color(pal.bad).name("-100% Spec Limit"));
                plot_ui.hline(
                    HLine::new(30.0)
                        .style(LineStyle::Dashed { length: 5.0 })
                        .color(pal.good)
                        .name("+30% Good Band"),
                );
                plot_ui.hline(
                    HLine::new(-30.0)
                        .style(LineStyle::Dashed { length: 5.0 })
                        .color(pal.good)
                        .name("-30% Good Band"),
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
