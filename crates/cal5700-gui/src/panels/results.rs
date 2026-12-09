//! Workspace 3 (Bottom Half): Color-Graded Metrological Results Matrix + Separate As-Found / As-Returned
//! Vector PDF Certificate & CSV/JSON Exporters.

use crate::app::Cal5700App;
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{model_display_str, EngineCommand, SpecGrade};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use std::path::Path;

fn open_path_in_os(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

fn func_filter_label(code: &str) -> &'static str {
    match code {
        "DCV" => "DC Voltage",
        "ACV" => "AC Voltage",
        "OHM" => "Resistance",
        "DCI" => "DC Current",
        "ACI" => "AC Current",
        _ => "All Functions",
    }
}

pub struct ResultsPanel;

impl ResultsPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            // Visual confirmation banner when PDF certificates or CSV/JSON files are saved
            let mut clear_banner = false;
            if let Some((ok, ref msg, ref paths)) = app.last_export_banner {
                let border_col = if ok { pal.good } else { pal.hv_danger };
                let fill_col = if ok {
                    pal.good.gamma_multiply(if pal.is_dark { 0.16 } else { 0.12 })
                } else {
                    pal.hv_danger
                        .gamma_multiply(if pal.is_dark { 0.18 } else { 0.12 })
                };
                Frame::NONE
                    .fill(fill_col)
                    .stroke(Stroke::new(1.2_f32, border_col))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            draw_pill(
                                ui,
                                if ok { "REPORT SAVED" } else { "EXPORT ERROR" },
                                Color32::WHITE,
                                border_col,
                            );
                            ui.label(
                                RichText::new(msg)
                                    .size(12.8)
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("Dismiss").clicked() {
                                        clear_banner = true;
                                    }
                                    if let Some(first) = paths.first() {
                                        if let Some(parent) = first.parent() {
                                            if ui.small_button("Open Folder").clicked() {
                                                open_path_in_os(parent);
                                            }
                                        }
                                        if first.exists() && ui.small_button("Open File").clicked() {
                                            open_path_in_os(first);
                                        }
                                    }
                                },
                            );
                        });
                    });
                ui.add_space(6.0);
            }
            if clear_banner {
                app.last_export_banner = None;
            }

            let any_post = app
                .completed_results
                .iter()
                .any(|r| r.post_stats.is_some());
            if !any_post {
                app.results_stage_as_returned = false;
            }
            let show_post = any_post && app.results_stage_as_returned;

            let mut c_good = 0usize;
            let mut c_pass = 0usize;
            let mut c_weak = 0usize;
            let mut c_fail_bad = 0usize;
            for r in &app.completed_results {
                let st = if show_post {
                    r.post_stats.as_ref().unwrap_or(&r.pre_stats)
                } else {
                    &r.pre_stats
                };
                match r.stage_grade_by_total_uncert(st) {
                    SpecGrade::Good => c_good += 1,
                    SpecGrade::Pass => c_pass += 1,
                    SpecGrade::Weak => c_weak += 1,
                    SpecGrade::Fail | SpecGrade::Bad => c_fail_bad += 1,
                }
            }

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Calibration Results").size(16.0).strong());
                if any_post {
                    ui.separator();
                    ui.selectable_value(&mut app.results_stage_as_returned, false, "As-Found");
                    ui.selectable_value(&mut app.results_stage_as_returned, true, "As-Returned");
                    ui.separator();
                }
                egui::ComboBox::from_id_salt("res_fn_filter")
                    .selected_text(func_filter_label(&app.results_func_filter))
                    .width(122.0)
                    .show_ui(ui, |ui| {
                        for f in ["ALL", "DCV", "ACV", "OHM", "DCI", "ACI"] {
                            ui.selectable_value(
                                &mut app.results_func_filter,
                                f.to_string(),
                                func_filter_label(f),
                            );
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
                    .width(110.0)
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
                if let Some(env) =
                    cal5700_core::LabEnvSummary::from_results(&app.completed_results)
                {
                    let thp_txt = format!(
                        "THP {:+.1}°C • {:.0}%RH",
                        env.mean_temp_c, env.mean_rh_pct
                    );
                    let font_id = egui::FontId::new(12.0, egui::FontFamily::Proportional);
                    let galley =
                        ui.painter()
                            .layout_no_wrap(thp_txt, font_id, pal.text_primary);
                    let pad = egui::vec2(8.0, 3.0);
                    let (rect, resp) =
                        ui.allocate_exact_size(galley.size() + pad * 2.0, egui::Sense::hover());
                    if ui.is_rect_visible(rect) {
                        ui.painter()
                            .rect_filled(rect, egui::CornerRadius::same(5), pal.card_alt_bg);
                        ui.painter()
                            .galley(rect.min + pad, galley, pal.text_primary);
                    }
                    let p_note = if env.mean_pressure_hpa > 0.0 {
                        format!(" • {:.1} hPa", env.mean_pressure_hpa)
                    } else {
                        String::new()
                    };
                    resp.on_hover_text(format!(
                        "Mean Ambient THP across {} points: {:+.2} °C • {:.1}% RH{p_note}",
                        app.completed_results.len(),
                        env.mean_temp_c,
                        env.mean_rh_pct,
                    ));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let pdf_lbl = if any_post {
                        "Save PDF Reports (2)"
                    } else {
                        "Save PDF Report"
                    };
                    let pdf_btn = egui::Button::new(
                        RichText::new(pdf_lbl).strong().color(Color32::WHITE),
                    )
                    .fill(pal.accent);
                    if ui
                        .add_enabled(!app.completed_results.is_empty(), pdf_btn)
                        .on_hover_text(if any_post {
                            "Writes two separate metrological PDF certificates: As-Found and As-Returned"
                        } else {
                            "Writes the As-Found metrological PDF certificate into your Reports directory"
                        })
                        .clicked()
                    {
                        app.sync_config_from_forms();
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let pdf_path = app
                            .config
                            .output_dir
                            .join(format!("cal5700_as_found_{ts}.pdf"));
                        app.last_export_banner = Some((
                            true,
                            format!(
                                "Generating PDF certificate in {}...",
                                app.config.output_dir.display()
                            ),
                            Vec::new(),
                        ));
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

                    if let Some(sel_pt) = app
                        .selected_result_idx
                        .and_then(|i| app.completed_results.get(i))
                        .or_else(|| app.completed_results.last())
                        .cloned()
                    {
                        let suncal_busy = app.suncal_running_point.is_some();
                        let run_lbl = format!("Run Suncal PDF (#{})", sel_pt.index + 1);
                        if ui
                            .add_enabled(!suncal_busy, egui::Button::new(run_lbl))
                            .on_hover_text(
                                "Saves a Sandia Suncal .yaml project file for the selected test point, runs host 'suncal', and links the generated PDF report (click or right-click any row below to pick any point)",
                            )
                            .clicked()
                        {
                            app.trigger_host_suncal_for_point(&sel_pt);
                        }
                        if suncal_busy {
                            draw_pill(ui, "Running Suncal…", Color32::WHITE, pal.accent);
                        }
                        if let Some((yaml_p, pdf_p)) = app.suncal_reports.get(&sel_pt.index).cloned()
                        {
                            if pdf_p.exists()
                                && ui
                                    .add(egui::Link::new(
                                        RichText::new(format!(
                                            "📄 Suncal PDF (#{})",
                                            sel_pt.index + 1
                                        ))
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
            });

            ui.add_space(6.0);

            if app.completed_results.is_empty() {
                ui.add_space(18.0);
                ui.label(
                    RichText::new(
                        "No test points completed yet. Start a run in '2. Calibrate & Verify' — click any completed row here to inspect its sample readings above.",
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
                    let st = if show_post {
                        r.post_stats.as_ref().unwrap_or(&r.pre_stats)
                    } else {
                        &r.pre_stats
                    };
                    let g = r.stage_grade_by_total_uncert(st);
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

            let mut deferred_open_pdf: Option<std::path::PathBuf> = None;
            let mut deferred_run_suncal_idx: Option<usize> = None;
            let mut deferred_export_yaml_idx: Option<usize> = None;

            TableBuilder::new(ui)
                .sense(egui::Sense::click())
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(30.0))
                .column(Column::initial(86.0))
                .column(Column::initial(98.0))
                .column(Column::initial(120.0))
                .column(Column::initial(124.0))
                .column(Column::initial(84.0))
                .column(Column::initial(86.0))
                .column(Column::initial(80.0))
                .column(Column::initial(104.0))
                .column(Column::initial(64.0))
                .column(Column::initial(58.0))
                .column(Column::initial(64.0))
                .column(Column::initial(60.0))
                .column(Column::initial(60.0))
                .column(Column::initial(70.0))
                .column(Column::remainder())
                .header(26.0, |mut header| {
                    for (title, tip) in [
                        ("#", "Point sequence number"),
                        ("Function", "Calibrated electrical function"),
                        ("Test Point", "Nominal verification / adjustment point"),
                        ("UUT Output", "Calibrator actual output readback (OUT?)"),
                        (
                            "Standard Reading",
                            "Reference DMM (3458A) measured reading in identical units",
                        ),
                        (
                            "Rel. Dev.",
                            "Relative deviation in ppm: (Standard - UUT) / UUT * 1e6",
                        ),
                        (
                            "DMM Uncert.",
                            "Expanded (k=2, 95%) measurement uncertainty from Reference DMM spec + Type A repeatability",
                        ),
                        ("UUT Spec", "Calibrator (UUT) specification limit in ppm"),
                        (
                            "Total Uncertainty",
                            "RSS-combined uncertainty: sqrt(UUT Spec² + DMM Uncert.²) used to judge Pass/Fail",
                        ),
                        (
                            "% Total",
                            "Relative deviation as % of Total Uncertainty (En * 100%; <=100% passes)",
                        ),
                        ("TUR", "Test Uncertainty Ratio: UUT Spec / DMM Uncert."),
                        (
                            "Verdict",
                            "ILAC-G8 / ASME B89.7.3.1 guardbanded conformance verdict (PASS, PASS*, INDET, FAIL*, FAIL, SKIP)",
                        ),
                        ("Temp (°C)", "Lab ambient temperature"),
                        ("RH (%)", "Lab relative humidity"),
                        ("Press (hPa)", "Lab barometric pressure"),
                        ("Flags / Notes", "Settling drift, outliers, rejected samples, and notes"),
                    ] {
                        header.col(|ui| {
                            ui.label(RichText::new(title).strong().color(pal.text_secondary))
                                .on_hover_text(tip);
                        });
                    }
                })
                .body(|body| {
                    body.rows(25.0, filtered_indices.len(), |mut row| {
                        let orig_idx = filtered_indices[row.index()];
                        let r = &app.completed_results[orig_idx];
                        let is_sel = app.selected_result_idx == Some(orig_idx);
                        let stage_stats = if show_post {
                            r.post_stats.as_ref().unwrap_or(&r.pre_stats)
                        } else {
                            &r.pre_stats
                        };
                        let grade = r.stage_grade_by_total_uncert(stage_stats);
                        let verdict = r.stage_verdict(stage_stats);
                        let pct_tot = r.stage_pct_of_total_uncert(stage_stats);
                        let (uut_str, std_str) = r.format_uut_and_standard(stage_stats, false);
                        let u_meas = r.measurement_uncert_ppm(stage_stats);
                        let tot_unc = r.total_uncertainty_ppm(stage_stats);
                        let tur = r.stage_tur(stage_stats);

                        row.set_selected(is_sel);
                        row.col(|ui| {
                            ui.label((r.index + 1).to_string());
                        });
                        row.col(|ui| {
                            ui.label(r.human_function_name());
                        });
                        row.col(|ui| {
                            ui.label(r.clean_test_point(false));
                        });
                        row.col(|ui| {
                            ui.monospace(uut_str);
                        });
                        row.col(|ui| {
                            ui.monospace(std_str);
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.2} ppm", stage_stats.mean_ppm));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                u_meas
                                    .map(|u| format!("±{u:.2} ppm"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(format!("±{:.2} ppm", r.spec_ppm));
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("±{tot_unc:.2} ppm"))
                                    .monospace()
                                    .strong()
                                    .color(pal.text_primary),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{pct_tot:+.1}%"));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                tur.map(|t| format!("{t:.2}:1"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            let pill_col = match verdict {
                                cal5700_core::ConformanceVerdict::Pass => pal.good,
                                cal5700_core::ConformanceVerdict::ConditionalPass => pal.pass,
                                cal5700_core::ConformanceVerdict::IndeterminateLowTur => pal.weak,
                                cal5700_core::ConformanceVerdict::ConditionalFail
                                | cal5700_core::ConformanceVerdict::Fail => pal.bad,
                                cal5700_core::ConformanceVerdict::NotTested => pal.text_muted,
                            };
                            let _ = grade;
                            draw_pill(ui, verdict.short_label(), Color32::WHITE, pill_col);
                        });
                        row.col(|ui| { ui.monospace(if let Some(v) = r.env_temp_c { format!("{:.1}", v) } else { "—".to_string() }); });
                        row.col(|ui| { ui.monospace(if let Some(v) = r.env_rh_pct { format!("{:.1}", v) } else { "—".to_string() }); });
                        row.col(|ui| { ui.monospace(if let Some(v) = r.env_pressure_hpa { format!("{:.1}", v) } else { "—".to_string() }); });
                        row.col(|ui| {
                            ui.horizontal(|ui| {
                                if let Some((yaml_p, pdf_p)) = app.suncal_reports.get(&r.index) {
                                    if pdf_p.exists()
                                        && ui
                                            .add(egui::Link::new(
                                                RichText::new("[📄 Suncal PDF]")
                                                    .size(11.8)
                                                    .strong()
                                                    .color(pal.accent_fg()),
                                            ))
                                            .on_hover_text(format!(
                                                "Open Sandia Suncal PDF report for Point #{}:\nPDF: {}\nYAML: {}",
                                                r.index + 1,
                                                pdf_p.display(),
                                                yaml_p.display()
                                            ))
                                            .clicked()
                                    {
                                        deferred_open_pdf = Some(pdf_p.clone());
                                    }
                                }
                                let mut flg = String::new();
                                if stage_stats.is_trending {
                                    flg.push_str("DRIFT ");
                                }
                                if !stage_stats.outlier_indices.is_empty() {
                                    flg.push_str(&format!(
                                        "OUTLIER({}) ",
                                        stage_stats.outlier_indices.len()
                                    ));
                                }
                                if stage_stats.effective_discarded_count() > 0 {
                                    flg.push_str(&format!(
                                        "Rej {} ",
                                        stage_stats.effective_discarded_count()
                                    ));
                                }
                                if !r.notes.is_empty() {
                                    flg.push_str(&r.notes.replace("DC22V", "22 V"));
                                }
                                if flg.is_empty() {
                                    if let Some(t) = tur.filter(|&t| t < 4.0) {
                                        ui.label(
                                            RichText::new(format!("Simple acc. (TUR {t:.2}:1 < 4:1)"))
                                                .size(12.0)
                                                .color(pal.text_secondary),
                                        );
                                    } else {
                                        ui.label(
                                            RichText::new("Stable").size(12.0).color(pal.text_muted),
                                        );
                                    }
                                } else {
                                    ui.label(
                                        RichText::new(flg.trim())
                                            .size(12.0)
                                            .color(if stage_stats.is_trending
                                                || !stage_stats.outlier_indices.is_empty()
                                            {
                                                pal.weak
                                            } else {
                                                pal.text_secondary
                                            }),
                                    );
                                }
                            });
                        });

                        let resp = row.response();
                        if resp.clicked() {
                            app.selected_result_idx = Some(orig_idx);
                        }
                        let row_pdf_opt = app.suncal_reports.get(&r.index).cloned();
                        let busy_suncal = app.suncal_running_point.is_some();
                        resp.context_menu(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "Point #{}: {} ({})",
                                    r.index + 1,
                                    r.clean_test_point(false),
                                    r.human_function_name()
                                ))
                                .strong(),
                            );
                            ui.separator();
                            if ui
                                .add_enabled(!busy_suncal, egui::Button::new("Run Host Suncal -> PDF"))
                                .clicked()
                            {
                                deferred_run_suncal_idx = Some(orig_idx);
                                ui.close_menu();
                            }
                            if ui.button("Export Suncal (.yaml)").clicked() {
                                deferred_export_yaml_idx = Some(orig_idx);
                                ui.close_menu();
                            }
                            if let Some((_, pdf_p)) = row_pdf_opt {
                                if pdf_p.exists() && ui.button("📄 Open Suncal PDF").clicked() {
                                    deferred_open_pdf = Some(pdf_p);
                                    ui.close_menu();
                                }
                            }
                        });
                    });
                });

            if let Some(pdf_p) = deferred_open_pdf {
                Cal5700App::open_file_with_os_default(&pdf_p);
            }
            if let Some(idx) = deferred_run_suncal_idx {
                app.selected_result_idx = Some(idx);
                if let Some(pt) = app.completed_results.get(idx).cloned() {
                    app.trigger_host_suncal_for_point(&pt);
                }
            }
            if let Some(idx) = deferred_export_yaml_idx {
                app.selected_result_idx = Some(idx);
                if let Some(pt) = app.completed_results.get(idx).cloned() {
                    app.export_suncal_yaml_only_for_point(&pt);
                }
            }
        });
    }
}
