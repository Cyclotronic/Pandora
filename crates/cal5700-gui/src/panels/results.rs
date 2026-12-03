//! Workspace 3 (Bottom Half): Color-Graded Results Matrix + CSV/JSON & Vector PDF Certificate Exporters.

use crate::app::Cal5700App;
use crate::formatting::{format_frequency, format_setpoint};
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{model_display_str, EngineCommand, SpecGrade};
use chrono::Utc;
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};

pub struct ResultsPanel;

impl ResultsPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            let mut c_good = 0usize;
            let mut c_pass = 0usize;
            let mut c_weak = 0usize;
            let mut c_fail_bad = 0usize;
            for r in &app.completed_results {
                match r.effective_grade() {
                    SpecGrade::Good => c_good += 1,
                    SpecGrade::Pass => c_pass += 1,
                    SpecGrade::Weak => c_weak += 1,
                    SpecGrade::Fail | SpecGrade::Bad => c_fail_bad += 1,
                }
            }

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Verification & Adjustment Results").size(16.0).strong());
                egui::ComboBox::from_id_salt("res_fn_filter")
                    .selected_text(format!("Func: {}", app.results_func_filter))
                    .width(105.0)
                    .show_ui(ui, |ui| {
                        for f in ["ALL", "DCV", "ACV", "OHM", "DCI", "ACI"] {
                            ui.selectable_value(&mut app.results_func_filter, f.to_string(), f);
                        }
                    });
                egui::ComboBox::from_id_salt("res_grade_filter")
                    .selected_text(match app.results_grade_filter {
                        1 => "Grade: Good",
                        2 => "Grade: Pass",
                        3 => "Grade: Weak",
                        4 => "Grade: Fail/Bad",
                        _ => "Grade: All",
                    })
                    .width(115.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.results_grade_filter, 0, "Grade: All");
                        ui.selectable_value(&mut app.results_grade_filter, 1, "Grade: Good");
                        ui.selectable_value(&mut app.results_grade_filter, 2, "Grade: Pass");
                        ui.selectable_value(&mut app.results_grade_filter, 3, "Grade: Weak");
                        ui.selectable_value(&mut app.results_grade_filter, 4, "Grade: Fail/Bad");
                    });

                draw_pill(ui, &format!("Good: {c_good}"), Color32::WHITE, pal.good);
                draw_pill(ui, &format!("Pass: {c_pass}"), Color32::WHITE, pal.pass);
                if c_weak > 0 {
                    draw_pill(ui, &format!("Weak: {c_weak}"), Color32::WHITE, pal.weak);
                }
                if c_fail_bad > 0 {
                    draw_pill(
                        ui,
                        &format!("Out of Tol: {c_fail_bad}"),
                        Color32::WHITE,
                        pal.bad,
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let pdf_btn = egui::Button::new(
                        RichText::new("Generate PDF Certificate")
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.accent);
                    if ui
                        .add_enabled(!app.completed_results.is_empty(), pdf_btn)
                        .clicked()
                    {
                        app.sync_config_from_forms();
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let pdf_path = app
                            .config
                            .output_dir
                            .join(format!("cal5700_certificate_{ts}.pdf"));
                        let cal_id = app
                            .calibrator_state
                            .as_ref()
                            .map(|s| format!("{} SN {}", model_display_str(s.model), s.serial))
                            .unwrap_or_else(|| "Fluke 5700/5720A".to_string());
                        let meter_id = app
                            .meter_state
                            .as_ref()
                            .map(|s| s.id_string.clone())
                            .unwrap_or_else(|| "HP 3458A".to_string());
                        let _ = app.channels.cmd_tx.send(EngineCommand::GeneratePdfReport {
                            results: app.completed_results.clone(),
                            config: app.config.clone(),
                            calibrator_id: cal_id,
                            meter_id,
                            output_path: pdf_path,
                        });
                    }

                    if ui
                        .add_enabled(
                            !app.completed_results.is_empty(),
                            egui::Button::new("Export CSV + JSON"),
                        )
                        .clicked()
                    {
                        app.sync_config_from_forms();
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let csv_path = app
                            .config
                            .output_dir
                            .join(format!("cal5700_results_{ts}.csv"));
                        let json_path = app
                            .config
                            .output_dir
                            .join(format!("cal5700_results_{ts}.json"));
                        let _ = app.channels.cmd_tx.send(EngineCommand::ExportCsvJson {
                            results: app.completed_results.clone(),
                            csv_path,
                            json_path,
                        });
                    }
                });
            });

            ui.add_space(6.0);

            if app.completed_results.is_empty() {
                ui.add_space(18.0);
                ui.label(
                    RichText::new(
                        "No test points completed yet. Start a run in '2. Calibrate & Verify' — click any completed row here to inspect its sample burst above.",
                    )
                    .color(pal.text_muted),
                );
                return;
            }

            let filtered_indices: Vec<usize> = app
                .completed_results
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    let fn_ok = app.results_func_filter == "ALL"
                        || r.function.eq_ignore_ascii_case(&app.results_func_filter);
                    let g = r.effective_grade();
                    let gr_ok = match app.results_grade_filter {
                        1 => g == SpecGrade::Good,
                        2 => g == SpecGrade::Pass,
                        3 => g == SpecGrade::Weak,
                        4 => matches!(g, SpecGrade::Fail | SpecGrade::Bad),
                        _ => true,
                    };
                    fn_ok && gr_ok
                })
                .map(|(i, _)| i)
                .collect();

            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(38.0))
                .column(Column::initial(56.0))
                .column(Column::initial(84.0))
                .column(Column::initial(150.0))
                .column(Column::initial(84.0))
                .column(Column::initial(84.0))
                .column(Column::initial(74.0))
                .column(Column::initial(78.0))
                .column(Column::initial(76.0))
                .column(Column::initial(68.0))
                .column(Column::initial(76.0))
                .column(Column::remainder())
                .header(26.0, |mut header| {
                    for title in [
                        "#",
                        "Func",
                        "Range",
                        "Setpoint",
                        "Pre (ppm)",
                        "Post (ppm)",
                        "1σ (ppm)",
                        "Spec (ppm)",
                        "% Spec",
                        "TUR",
                        "Grade",
                        "Flags / Notes",
                    ] {
                        header.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary));
                        });
                    }
                })
                .body(|body| {
                    body.rows(25.0, filtered_indices.len(), |mut row| {
                        let orig_idx = filtered_indices[row.index()];
                        let r = &app.completed_results[orig_idx];
                        let is_sel = app.selected_result_idx == Some(orig_idx);
                        let active = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
                        let grade = r.effective_grade();

                        let setpoint_desc = if !r.point_label.is_empty() {
                            r.point_label.replace("OHM", "Ω")
                        } else if r.freq_hz > 0.0 {
                            format!(
                                "{} @ {}",
                                format_setpoint(r.nominal, &r.unit),
                                format_frequency(r.freq_hz)
                            )
                        } else {
                            format_setpoint(r.nominal, &r.unit)
                        };

                        let mut clicked = false;
                        row.col(|ui| {
                            if ui
                                .selectable_label(is_sel, format!("{}", r.index + 1))
                                .clicked()
                            {
                                clicked = true;
                            }
                        });
                        row.col(|ui| {
                            if ui.selectable_label(is_sel, &r.function).clicked() {
                                clicked = true;
                            }
                        });
                        row.col(|ui| {
                            ui.monospace(&r.range_token);
                        });
                        row.col(|ui| {
                            if ui
                                .selectable_label(is_sel, RichText::new(setpoint_desc).strong())
                                .clicked()
                            {
                                clicked = true;
                            }
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.2}", r.pre_stats.mean_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                r.post_stats
                                    .as_ref()
                                    .map(|s| format!("{:+.2}", s.mean_ppm))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:.2}", active.stdev_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("±{:.2}", r.spec_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.1}%", r.effective_pct_of_spec()));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                r.tur
                                    .map(|t| format!("{t:.2}:1"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            draw_pill(
                                ui,
                                &format!("{grade:?}"),
                                Color32::WHITE,
                                pal.grade_color(grade),
                            );
                        });
                        row.col(|ui| {
                            let mut flg = String::new();
                            if active.is_trending {
                                flg.push_str("DRIFT ");
                            }
                            if !active.outlier_indices.is_empty() {
                                flg.push_str(&format!("OUTLIER({}) ", active.outlier_indices.len()));
                            }
                            if !r.notes.is_empty() {
                                flg.push_str(&r.notes);
                            }
                            if flg.is_empty() {
                                ui.label(RichText::new("Stable").size(12.0).color(pal.text_muted));
                            } else {
                                ui.label(RichText::new(flg).size(12.0).strong().color(pal.weak));
                            }
                        });

                        if clicked {
                            app.selected_result_idx = Some(orig_idx);
                            app.plot_tab = 0;
                        }
                    });
                });
        });
    }
}
