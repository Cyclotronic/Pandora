//! Workspace 4 (Bottom Half): Color-Graded Metrological Results Matrix + Separate As-Found / As-Returned
//! Vector PDF Certificate, CSV/JSON Exporters, Native Explorer Save/Load Dataset (`.json`) with Append,
//! Explicit Clear All Data Results, Cal Range column, physical SI units on zero points, and selectable/copyable cells.

use crate::app::Cal5700App;
use crate::file_dialog::{pick_open_dataset_json, pick_save_dataset_json, DialogOutcome};
use crate::panels::stage::{stage_label, stage_stats};
use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::report::CertificateStage;
use cal5700_core::{EngineCommand, SpecGrade};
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
        "OHM" => "Resistance (4W)",
        "OHM2W" => "Resistance (2W)",
        "DCI" => "DC Current",
        "ACI" => "AC Current",
        _ => "All Functions",
    }
}

pub fn verdict_color(verdict: cal5700_core::ConformanceVerdict, pal: &Palette) -> Color32 {
    use cal5700_core::ConformanceVerdict as V;
    match verdict {
        V::Pass => pal.good,
        V::ConditionalPass => pal.pass,
        V::IndeterminateLowTur => pal.weak,
        V::ConditionalFail | V::Fail => pal.bad,
        V::NotTested => pal.text_muted,
    }
}

pub struct ResultsPanel;

impl ResultsPanel {
    pub fn show(app: &mut Cal5700App, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            let any_post = app
                .completed_results
                .iter()
                .any(|r| r.post_stats.is_some());
            let as_returned = app.results_stage_as_returned;
            let is_running = app.phase_status.3;

            let mut c_good = 0usize;
            let mut c_pass = 0usize;
            let mut c_weak = 0usize;
            let mut c_fail_bad = 0usize;
            let mut c_missing = 0usize;
            for r in &app.completed_results {
                let Some(st) = stage_stats(r, as_returned) else {
                    c_missing += 1;
                    continue;
                };
                match r.stage_grade_by_total_uncert(st) {
                    SpecGrade::Good => c_good += 1,
                    SpecGrade::Pass => c_pass += 1,
                    SpecGrade::Weak => c_weak += 1,
                    SpecGrade::Fail | SpecGrade::Bad => c_fail_bad += 1,
                }
            }

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Calibration Results — {}", stage_label(as_returned)))
                        .size(16.0)
                        .strong(),
                );
                ui.separator();
                egui::ComboBox::from_id_salt("res_fn_filter")
                    .selected_text(func_filter_label(&app.results_func_filter))
                    .width(134.0)
                    .show_ui(ui, |ui| {
                        for f in ["ALL", "DCV", "ACV", "OHM", "OHM2W", "DCI", "ACI"] {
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
                if c_missing > 0 {
                    draw_pill(
                        ui,
                        &format!("No reading: {c_missing}"),
                        pal.text_primary,
                        pal.card_alt_bg,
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
            });

            // Action & Dataset Toolbar (Save PDF, Export CSV+JSON, Save Data, Load Data + Append, Clear All)
            ui.horizontal_wrapped(|ui| {
                let stage_has_data = app
                    .completed_results
                    .iter()
                    .any(|r| stage_stats(r, as_returned).is_some());
                let mut pdf_request = None;
                let pdf_btn = egui::Button::new(
                    RichText::new(format!("Save PDF: {}", stage_label(as_returned)))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.accent);
                if ui
                    .add_enabled(stage_has_data, pdf_btn)
                    .on_hover_text(
                        "Writes one PDF certificate for the stage shown here into your Reports directory",
                    )
                    .on_disabled_hover_text("No readings for the stage shown here")
                    .clicked()
                {
                    pdf_request = Some(Some(if as_returned {
                        CertificateStage::AsReturned
                    } else {
                        CertificateStage::AsFound
                    }));
                }
                if any_post
                    && ui
                        .button("Save PDFs: As-Found + As-Returned")
                        .on_hover_text(
                            "Writes two separate PDF certificates, one titled As-Found and one titled As-Returned",
                        )
                        .clicked()
                {
                    pdf_request = Some(None);
                }
                if let Some(stage) = pdf_request {
                    app.sync_config_from_forms();
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let pdf_path = app
                        .config
                        .output_dir
                        .join(if stage == Some(CertificateStage::AsReturned) {
                            format!("cal5700_as_returned_{ts}.pdf")
                        } else {
                            format!("cal5700_as_found_{ts}.pdf")
                        });
                    app.last_export_banner = Some((
                        true,
                        format!(
                            "Generating PDF certificate in {}...",
                            app.config.output_dir.display()
                        ),
                        Vec::new(),
                    ));
                    let cal_id = app.formatted_calibrator_id();
                    let meter_id = app.formatted_meter_id(false);
                    let _ = app.channels.cmd_tx.send(EngineCommand::GeneratePdfReport {
                        results: app.completed_results.clone(),
                        config: app.config.clone(),
                        calibrator_id: cal_id,
                        meter_id,
                        output_path: pdf_path,
                        stage,
                    });
                }

                if ui
                    .add_enabled(
                        !app.completed_results.is_empty(),
                        egui::Button::new("Export CSV + JSON"),
                    )
                    .on_hover_text(
                        "Exports one CSV and one JSON holding every point into your Reports directory",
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

                ui.separator();

                // Save Data... (#21)
                if ui
                    .add_enabled(
                        !app.completed_results.is_empty(),
                        egui::Button::new(RichText::new("Save Data...").strong()),
                    )
                    .on_hover_text(
                        "Choose a destination .json file in Explorer to save all captured calibration points and user tags",
                    )
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let out_dir = cal5700_transport::resolve_app_path(&app.config.output_dir);
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let def_name = format!("{}_data_{ts}.json", app.flavor.bin_name());
                    match pick_save_dataset_json(Some(&out_dir), &def_name) {
                        DialogOutcome::Selected(chosen) => {
                            if let Err(err) = app.save_results_dataset_to_path(&chosen) {
                                app.last_export_banner = Some((false, err, Vec::new()));
                            }
                        }
                        DialogOutcome::FallbackModalNeeded => {
                            app.dataset_file_modal_is_save = true;
                            app.dataset_file_path_text = out_dir.join(def_name).display().to_string();
                            app.dataset_file_modal_open = true;
                        }
                        DialogOutcome::Cancelled => {}
                    }
                }

                // Load Data... + Append data? (#21)
                if ui
                    .add_enabled(
                        !is_running,
                        egui::Button::new(RichText::new("Load Data...").strong()),
                    )
                    .on_hover_text(
                        "Open a saved Pandora .json calibration dataset for inspection, plotting, or certificate export",
                    )
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let out_dir = cal5700_transport::resolve_app_path(&app.config.output_dir);
                    match pick_open_dataset_json(Some(&out_dir)) {
                        DialogOutcome::Selected(chosen) => {
                            let append = app.append_loaded_results;
                            if let Err(err) = app.load_results_dataset_from_path(&chosen, append) {
                                app.last_export_banner = Some((false, err, Vec::new()));
                            }
                        }
                        DialogOutcome::FallbackModalNeeded => {
                            app.dataset_file_modal_is_save = false;
                            if app.dataset_file_path_text.trim().is_empty() {
                                app.dataset_file_path_text = out_dir
                                    .join("pandora_results.json")
                                    .display()
                                    .to_string();
                            }
                            app.dataset_file_modal_open = true;
                        }
                        DialogOutcome::Cancelled => {}
                    }
                }
                ui.checkbox(&mut app.append_loaded_results, "Append data?")
                    .on_hover_text(
                        "When checked, 'Load Data...' appends loaded points to existing results instead of replacing them",
                    );

                ui.separator();

                // Explicit Clear All Data Results (#28)
                let can_clear = !is_running && !app.completed_results.is_empty();
                if !app.confirm_clear_results_armed {
                    if ui
                        .add_enabled(
                            can_clear,
                            egui::Button::new(
                                RichText::new("Clear All Data Results").color(if can_clear {
                                    pal.bad
                                } else {
                                    pal.text_muted
                                }),
                            ),
                        )
                        .on_hover_text(
                            "Clears all recorded results from the table and plots (disabled while a measurement run is active)",
                        )
                        .clicked()
                    {
                        app.confirm_clear_results_armed = true;
                    }
                } else {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Confirm Clear All")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.hv_danger),
                        )
                        .clicked()
                    {
                        app.clear_all_data_results();
                    }
                    if ui.button("Cancel").clicked() {
                        app.confirm_clear_results_armed = false;
                    }
                }

                if let Some(sel_pt) = app
                    .focused_result_idx()
                    .map(|i| app.completed_results[i].clone())
                {
                    let suncal_busy = app.suncal_running_point.is_some();
                    let has_stage = stage_stats(&sel_pt, as_returned).is_some();
                    let run_lbl = format!(
                        "Suncal PDF: #{} {}",
                        sel_pt.index + 1,
                        stage_label(as_returned)
                    );
                    if ui
                        .add_enabled(!suncal_busy && has_stage, egui::Button::new(run_lbl))
                        .on_hover_text(
                            "Saves a Sandia Suncal .yaml project for the selected point and stage, runs host 'suncal', and links the generated PDF report",
                        )
                        .on_disabled_hover_text(
                            "No readings for this point and stage, or Suncal is already running",
                        )
                        .clicked()
                    {
                        app.trigger_host_suncal_for_point(&sel_pt);
                    }
                    if suncal_busy {
                        draw_pill(ui, "Running Suncal…", Color32::WHITE, pal.accent);
                    }
                    if let Some((yaml_p, pdf_p)) = app
                        .suncal_reports
                        .get(&(sel_pt.index, as_returned))
                        .cloned()
                    {
                        if pdf_p.exists()
                            && ui
                                .add(egui::Link::new(
                                    RichText::new("📄 Open Suncal PDF")
                                        .strong()
                                        .color(pal.accent_fg()),
                                ))
                                .on_hover_text(format!(
                                    "PDF: {}\nYAML: {}",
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

            // Visual confirmation banner when PDF certificates or CSV/JSON/Dataset files are saved/loaded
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
                                if ok { "DATA / REPORT" } else { "ERROR" },
                                Color32::WHITE,
                                border_col,
                            );
                            ui.label(
                                RichText::new(msg)
                                    .size(12.8)
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            if let Some(first) = paths.first() {
                                if first.exists() && ui.small_button("Open File").clicked() {
                                    open_path_in_os(first);
                                }
                                if let Some(parent) = first.parent() {
                                    if ui.small_button("Open Folder").clicked() {
                                        open_path_in_os(parent);
                                    }
                                }
                            }
                            if ui.small_button("Dismiss").clicked() {
                                clear_banner = true;
                            }
                        });
                    });
                ui.add_space(6.0);
            }
            if clear_banner {
                app.last_export_banner = None;
            }

            ui.add_space(4.0);

            if app.completed_results.is_empty() {
                ui.add_space(16.0);
                ui.label(
                    RichText::new(
                        "No test points recorded yet. Start a run in '2. Calibration Settings' or '3. Test Point Protocol', or click 'Load Data...' above to open a saved calibration dataset.",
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
                    let gr_ok = app.results_grade_filter == 0
                        || stage_stats(r, as_returned).is_some_and(|st| {
                            let g = r.stage_grade_by_total_uncert(st);
                            match app.results_grade_filter {
                                1 => g == SpecGrade::Good,
                                2 => g == SpecGrade::Pass,
                                3 => g == SpecGrade::Weak,
                                _ => matches!(g, SpecGrade::Fail | SpecGrade::Bad),
                            }
                        });
                    fn_ok && gr_ok
                })
                .map(|(i, _)| i)
                .collect();

            let mut deferred_open_pdf: Option<std::path::PathBuf> = None;
            let mut deferred_run_suncal_idx: Option<usize> = None;
            let mut deferred_export_yaml_idx: Option<usize> = None;
            let mut deferred_select_idx: Option<usize> = None;

            let focused = app.focused_result_idx();

            // Enable native text drag-selection & Ctrl+C inside table cells (#16) without row-sense stealing mouse drags!
            egui::ScrollArea::horizontal()
                .id_salt("results_matrix_hscroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.style_mut().interaction.selectable_labels = true;
                    TableBuilder::new(ui)
                        .id_salt("results_matrix_tbl")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(50.0)
                        .max_scroll_height(f32::INFINITY)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(Column::initial(42.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(102.0))
                        .column(Column::initial(84.0))
                        .column(Column::initial(96.0))
                        .column(Column::initial(94.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(70.0))
                        .column(Column::initial(66.0))
                        .column(Column::initial(104.0))
                        .column(Column::initial(60.0))
                        .column(Column::initial(122.0))
                        .column(Column::initial(126.0))
                        .column(Column::initial(66.0))
                        .column(Column::initial(60.0))
                        .column(Column::initial(76.0))
                        .column(Column::initial(240.0))
                        .header(26.0, |mut header| {
                            for (title, tip) in [
                                ("#", "Click # button to focus this point in the plot above"),
                                ("Function", "Calibrated electrical function"),
                                ("Test Point", "Nominal calibration point"),
                                ("Cal Range", "Active DUT calibrator hardware range"),
                                ("Error", "Deviation from nominal (physical SI units on zero points, % above 500 ppm, else ppm)"),
                                ("DMM Uncert.", "Expanded (k=2, 95%) measurement uncertainty with explicit unit"),
                                ("UUT Spec", "Calibrator (UUT) specification limit with explicit unit"),
                                ("Verdict", "ILAC-G8 / ASME B89.7.3.1 guardbanded conformance verdict (click to focus plot)"),
                                ("% Total", "Error as % of Total Uncertainty"),
                                ("Total Uncertainty", "RSS-combined uncertainty: sqrt(UUT Spec² + DMM Uncert.²)"),
                                ("TUR", "Test Uncertainty Ratio: UUT Spec / DMM Uncert."),
                                ("UUT Output", "Calibrator actual output readback (drag-select or right-click to copy)"),
                                ("Standard Reading", "Reference DMM / 5790A measured reading (drag-select or right-click to copy)"),
                                ("Temp (°C)", "Lab ambient temperature"),
                                ("RH (%)", "Lab relative humidity"),
                                ("Press (hPa)", "Lab barometric pressure"),
                                ("Flags / Notes", "Settling drift, outliers, rejected samples, and notes"),
                            ] {
                                header.col(|ui| {
                                    ui.label(
                                        RichText::new(title).strong().color(pal.text_secondary),
                                    )
                                    .on_hover_text(tip);
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(25.0, filtered_indices.len(), |mut row| {
                                let orig_idx = filtered_indices[row.index()];
                                let r = &app.completed_results[orig_idx];
                                let stats = stage_stats(r, as_returned);
                                let dash = || "—".to_string();
                                let cal_rng_str = r.human_cal_range(false);
                                let (uut_str, std_str) = stats
                                    .map(|s| r.format_uut_and_standard(s, false))
                                    .unwrap_or_else(|| (dash(), dash()));
                                let err_str = stats
                                    .map(|s| r.format_error_with_unit(s, false))
                                    .unwrap_or_else(dash);
                                let dmm_u_str = stats
                                    .map(|s| r.format_dmm_unc_with_unit(s, false))
                                    .unwrap_or_else(dash);
                                let spec_str = r.format_uut_spec_with_unit(
                                    stats.unwrap_or(&r.pre_stats),
                                    false,
                                );
                                let tot_u_str = stats
                                    .map(|s| r.format_total_unc_with_unit(s, false))
                                    .unwrap_or_else(dash);
                                let pct_tot_str = stats
                                    .map(|s| format!("{:+.1}%", r.stage_pct_of_total_uncert(s)))
                                    .unwrap_or_else(dash);
                                let tur = stats.and_then(|s| r.stage_tur(s));
                                let tur_str =
                                    tur.map(|t| format!("{t:.2}:1")).unwrap_or_else(dash);
                                let temp_str = r
                                    .env_temp_c
                                    .map(|v| format!("{v:.2}"))
                                    .unwrap_or_else(dash);
                                let rh_str = r
                                    .env_rh_pct
                                    .map(|v| format!("{v:.1}"))
                                    .unwrap_or_else(dash);
                                let press_str = r
                                    .env_pressure_hpa
                                    .map(|v| format!("{v:.1}"))
                                    .unwrap_or_else(dash);

                                let is_sel = focused == Some(orig_idx);
                                row.set_selected(is_sel);

                                let row_pdf_opt =
                                    app.suncal_reports.get(&(r.index, as_returned)).cloned();
                                let can_suncal = stats.is_some();
                                let busy_suncal = app.suncal_running_point.is_some();
                                let pt_hdr = format!(
                                    "Point #{}: {} [{}] ({}) {}",
                                    r.index + 1,
                                    r.clean_test_point(false),
                                    cal_rng_str,
                                    r.human_function_name(),
                                    stage_label(as_returned)
                                );
                                let copy_tsv = format!(
                                    "#{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                                    r.index + 1,
                                    r.human_function_name(),
                                    r.clean_test_point(false),
                                    cal_rng_str,
                                    err_str,
                                    dmm_u_str,
                                    spec_str,
                                    tot_u_str,
                                    uut_str,
                                    std_str
                                );

                                let attach_menu = |resp: egui::Response,
                                                   cell_val: &str,
                                                   sel_out: &mut Option<usize>,
                                                   sun_out: &mut Option<usize>,
                                                   yml_out: &mut Option<usize>,
                                                   pdf_out: &mut Option<std::path::PathBuf>| {
                                    let cell_owned = cell_val.to_string();
                                    let std_owned = std_str.clone();
                                    let tsv_owned = copy_tsv.clone();
                                    let hdr_owned = pt_hdr.clone();
                                    let pdf_clone = row_pdf_opt.clone();
                                    resp.context_menu(move |ui| {
                                        ui.label(RichText::new(&hdr_owned).strong());
                                        ui.separator();
                                        if ui.button("Select Point for Plot").clicked() {
                                            *sel_out = Some(orig_idx);
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(format!("Copy Value ({cell_owned})"))
                                            .clicked()
                                        {
                                            ui.ctx().copy_text(cell_owned.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("Copy Standard Reading").clicked() {
                                            ui.ctx().copy_text(std_owned.clone());
                                            ui.close_menu();
                                        }
                                        if ui.button("Copy Row (TSV)").clicked() {
                                            ui.ctx().copy_text(tsv_owned.clone());
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .add_enabled(
                                                !busy_suncal && can_suncal,
                                                egui::Button::new("Run Host Suncal -> PDF"),
                                            )
                                            .clicked()
                                        {
                                            *sun_out = Some(orig_idx);
                                            ui.close_menu();
                                        }
                                        if ui
                                            .add_enabled(
                                                can_suncal,
                                                egui::Button::new("Export Suncal (.yaml)"),
                                            )
                                            .clicked()
                                        {
                                            *yml_out = Some(orig_idx);
                                            ui.close_menu();
                                        }
                                        if let Some((_, pdf_p)) = pdf_clone {
                                            if pdf_p.exists()
                                                && ui.button("📄 Open Suncal PDF").clicked()
                                            {
                                                *pdf_out = Some(pdf_p);
                                                ui.close_menu();
                                            }
                                        }
                                    });
                                };

                                // 1. `#` Index selector button (click to focus plot!)
                                row.col(|ui| {
                                    let idx_lbl = format!("{}", r.index + 1);
                                    let btn = egui::Button::new(
                                        RichText::new(&idx_lbl)
                                            .size(12.0)
                                            .strong()
                                            .color(if is_sel {
                                                Color32::WHITE
                                            } else {
                                                pal.accent_fg()
                                            }),
                                    )
                                    .fill(if is_sel {
                                        pal.accent
                                    } else {
                                        pal.card_alt_bg
                                    });
                                    let resp = ui
                                        .add(btn)
                                        .on_hover_text("Click to focus this test point in the plot above");
                                    if resp.clicked() {
                                        deferred_select_idx = Some(orig_idx);
                                    }
                                    attach_menu(
                                        resp,
                                        &idx_lbl,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 2. Function (clickable link-style or selectable text)
                                row.col(|ui| {
                                    let fn_s = r.human_function_name();
                                    let resp = ui.label(fn_s);
                                    if resp.clicked() {
                                        deferred_select_idx = Some(orig_idx);
                                    }
                                    attach_menu(
                                        resp,
                                        fn_s,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 3. Test Point
                                row.col(|ui| {
                                    let tp_s = r.clean_test_point(false);
                                    let resp = ui.label(&tp_s);
                                    attach_menu(
                                        resp,
                                        &tp_s,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 4. Cal Range (#19)
                                row.col(|ui| {
                                    let resp = ui.monospace(&cal_rng_str);
                                    attach_menu(
                                        resp,
                                        &cal_rng_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 5. Error (#12)
                                row.col(|ui| {
                                    let resp = ui.monospace(&err_str);
                                    attach_menu(
                                        resp,
                                        &err_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 6. DMM Uncert. (#12)
                                row.col(|ui| {
                                    let resp = ui.monospace(&dmm_u_str);
                                    attach_menu(
                                        resp,
                                        &dmm_u_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 7. UUT Spec (#12)
                                row.col(|ui| {
                                    let resp = ui.monospace(&spec_str);
                                    attach_menu(
                                        resp,
                                        &spec_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 8. Verdict pill (clickable to select point for plot)
                                row.col(|ui| {
                                    let (v_lbl, v_fg, v_bg) = match stats {
                                        Some(s) => {
                                            let verdict = r.stage_verdict(s);
                                            (
                                                verdict.short_label(),
                                                Color32::WHITE,
                                                verdict_color(verdict, pal),
                                            )
                                        }
                                        None => ("NO DATA", pal.text_primary, pal.card_alt_bg),
                                    };
                                    let btn = egui::Button::new(
                                        RichText::new(v_lbl).size(12.0).strong().color(v_fg),
                                    )
                                    .fill(v_bg)
                                    .corner_radius(CornerRadius::same(5));
                                    let resp = ui
                                        .add(btn)
                                        .on_hover_text("Click to focus this point in the plot above");
                                    if resp.clicked() {
                                        deferred_select_idx = Some(orig_idx);
                                    }
                                    attach_menu(
                                        resp,
                                        v_lbl,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 9. % Total
                                row.col(|ui| {
                                    let resp = ui.monospace(&pct_tot_str);
                                    attach_menu(
                                        resp,
                                        &pct_tot_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 10. Total Uncertainty (#12)
                                row.col(|ui| {
                                    let resp = ui.monospace(&tot_u_str);
                                    attach_menu(
                                        resp,
                                        &tot_u_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 11. TUR
                                row.col(|ui| {
                                    let resp = ui.monospace(&tur_str);
                                    attach_menu(
                                        resp,
                                        &tur_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 12. UUT Output
                                row.col(|ui| {
                                    let resp = ui.monospace(&uut_str);
                                    attach_menu(
                                        resp,
                                        &uut_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 13. Standard Reading
                                row.col(|ui| {
                                    let resp = ui.monospace(&std_str);
                                    attach_menu(
                                        resp,
                                        &std_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 14..16. THP
                                row.col(|ui| {
                                    let resp = ui.monospace(&temp_str);
                                    attach_menu(
                                        resp,
                                        &temp_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });
                                row.col(|ui| {
                                    let resp = ui.monospace(&rh_str);
                                    attach_menu(
                                        resp,
                                        &rh_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });
                                row.col(|ui| {
                                    let resp = ui.monospace(&press_str);
                                    attach_menu(
                                        resp,
                                        &press_str,
                                        &mut deferred_select_idx,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                });

                                // 17. Flags / Notes
                                row.col(|ui| {
                                    ui.horizontal(|ui| {
                                        if let Some((yaml_p, pdf_p)) =
                                            app.suncal_reports.get(&(r.index, as_returned))
                                        {
                                            if pdf_p.exists()
                                                && ui
                                                    .add(egui::Link::new(
                                                        RichText::new("[📄 Suncal PDF]")
                                                            .size(12.0)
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
                                        let Some(st) = stats else {
                                            ui.label(
                                                RichText::new("No As-Returned reading")
                                                    .size(12.0)
                                                    .color(pal.text_secondary),
                                            );
                                            return;
                                        };
                                        let mut flg = String::new();
                                        if st.is_trending {
                                            flg.push_str("DRIFT ");
                                        }
                                        if !st.outlier_indices.is_empty() {
                                            flg.push_str(&format!(
                                                "OUTLIER({}) ",
                                                st.outlier_indices.len()
                                            ));
                                        }
                                        if let Some(mf) = r.measured_freq_hz.filter(|&f| f > 0.0) {
                                            flg.push_str(&format!(
                                                "f_meas={} ",
                                                crate::formatting::format_frequency(mf)
                                            ));
                                        }
                                        if !r.notes.is_empty() {
                                            flg.push_str(&r.notes.replace("DC22V", "22 V"));
                                        }
                                        let (text, color) = if flg.is_empty() {
                                            match tur.filter(|&t| t < 4.0) {
                                                Some(t) => (
                                                    format!("Simple acc. (TUR {t:.2}:1 < 4:1)"),
                                                    pal.text_secondary,
                                                ),
                                                None => ("Stable".to_string(), pal.text_muted),
                                            }
                                        } else if st.is_trending || !st.outlier_indices.is_empty() {
                                            (flg.trim().to_string(), pal.weak)
                                        } else {
                                            (flg.trim().to_string(), pal.text_secondary)
                                        };
                                        let resp =
                                            ui.label(RichText::new(&text).size(12.0).color(color));
                                        attach_menu(
                                            resp,
                                            &text,
                                            &mut deferred_select_idx,
                                            &mut deferred_run_suncal_idx,
                                            &mut deferred_export_yaml_idx,
                                            &mut deferred_open_pdf,
                                        );
                                    });
                                });
                            });
                        });
                });

            if let Some(idx) = deferred_select_idx {
                app.selected_result_idx = Some(idx);
            }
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
