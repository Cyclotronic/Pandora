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

const RESULTS_TSV_HEADER: &str = "#\tFunction\tTest Point\tCal Range\tError\tDMM Uncert.\tUUT Spec\tVerdict\t% Total\tTotal Uncertainty\tTUR\tCalibrator Output\tStandard Reading\tTemp (°C)\tRH (%)\tPress (hPa)\tFlags / Notes";

fn format_cal_and_std_for_row(
    r: &cal5700_core::RangePointResult,
    stats: &cal5700_core::SampleBurstStats,
) -> (String, String) {
    if (stats.nominal - r.nominal).abs() > 0.0 {
        let mut s_adj = stats.clone();
        s_adj.nominal = r.nominal;
        r.format_uut_and_standard(&s_adj, false)
    } else {
        r.format_uut_and_standard(stats, false)
    }
}

fn format_row_flags_text(
    r: &cal5700_core::RangePointResult,
    stats: Option<&cal5700_core::SampleBurstStats>,
    tur: Option<f64>,
) -> String {
    let Some(st) = stats else {
        return "No As-Returned reading".to_string();
    };
    let mut flg = String::new();
    if st.is_trending {
        flg.push_str("DRIFT ");
    }
    if !st.outlier_indices.is_empty() {
        flg.push_str(&format!("OUTLIER({}) ", st.outlier_indices.len()));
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
    if flg.is_empty() {
        match tur.filter(|&t| t < 4.0) {
            Some(t) => format!("Simple acc. (TUR {t:.2}:1 < 4:1)"),
            None => "Stable".to_string(),
        }
    } else {
        flg.trim().to_string()
    }
}

fn format_result_row_tsv(r: &cal5700_core::RangePointResult, as_returned: bool) -> String {
    let stats = stage_stats(r, as_returned);
    let dash = || "—".to_string();
    let cal_rng_str = r.human_cal_range(false);
    let (uut_str, std_str) = stats
        .map(|s| format_cal_and_std_for_row(r, s))
        .unwrap_or_else(|| (dash(), dash()));
    let err_str = stats
        .map(|s| r.format_error_with_unit(s, false))
        .unwrap_or_else(dash);
    let dmm_u_str = stats
        .map(|s| r.format_dmm_unc_with_unit(s, false))
        .unwrap_or_else(dash);
    let spec_str = r.format_uut_spec_with_unit(stats.unwrap_or(&r.pre_stats), false);
    let verdict_str = match stats {
        Some(s) => r.stage_verdict(s).short_label(),
        None => "NO DATA",
    };
    let pct_tot_str = stats
        .map(|s| format!("{:+.1}%", r.stage_pct_of_total_uncert(s)))
        .unwrap_or_else(dash);
    let tot_u_str = stats
        .map(|s| r.format_total_unc_with_unit(s, false))
        .unwrap_or_else(dash);
    let tur = stats.and_then(|s| r.stage_tur(s));
    let tur_str = tur.map(|t| format!("{t:.2}:1")).unwrap_or_else(dash);
    let temp_str = r.env_temp_c.map(|v| format!("{v:.2}")).unwrap_or_else(dash);
    let rh_str = r.env_rh_pct.map(|v| format!("{v:.1}")).unwrap_or_else(dash);
    let press_str = r
        .env_pressure_hpa
        .map(|v| format!("{v:.1}"))
        .unwrap_or_else(dash);
    let flags_str = format_row_flags_text(r, stats, tur);

    format!(
        "#{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        r.index + 1,
        r.human_function_name(),
        r.clean_test_point(false),
        cal_rng_str,
        err_str,
        dmm_u_str,
        spec_str,
        verdict_str,
        pct_tot_str,
        tot_u_str,
        tur_str,
        uut_str,
        std_str,
        temp_str,
        rh_str,
        press_str,
        flags_str
    )
}

fn build_rows_tsv(
    results: &[cal5700_core::RangePointResult],
    indices: &[usize],
    as_returned: bool,
) -> String {
    let valid: Vec<&cal5700_core::RangePointResult> =
        indices.iter().filter_map(|&i| results.get(i)).collect();
    if valid.is_empty() {
        return String::new();
    }
    if valid.len() == 1 {
        format_result_row_tsv(valid[0], as_returned)
    } else {
        let mut out = String::from(RESULTS_TSV_HEADER);
        for r in valid {
            out.push('\n');
            out.push_str(&format_result_row_tsv(r, as_returned));
        }
        out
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
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(
                    RichText::new("Calibration Results")
                        .size(15.5)
                        .strong(),
                );
                ui.separator();
                ui.label(RichText::new("Stage:").size(12.0).strong());
                if ui
                    .selectable_value(&mut app.results_stage_as_returned, false, "As-Found")
                    .clicked()
                {
                    app.sync_capture_stage_from_view(false);
                }
                if ui
                    .selectable_value(&mut app.results_stage_as_returned, true, "As-Returned")
                    .clicked()
                {
                    app.sync_capture_stage_from_view(true);
                }
                ui.separator();
                egui::ComboBox::from_id_salt("res_fn_filter")
                    .selected_text(func_filter_label(&app.results_func_filter))
                    .width(114.0)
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
                    .width(96.0)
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
                ui.spacing_mut().item_spacing.x = 6.0;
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
                        .button("Save Both PDFs")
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

                // Multi-Row Clipboard Copy & Select All right next to Export CSV + JSON
                let mut copy_indices: Vec<usize> = app
                    .selected_result_indices
                    .iter()
                    .copied()
                    .filter(|&i| i < app.completed_results.len())
                    .collect();
                if copy_indices.is_empty() {
                    if let Some(f_idx) = app.focused_result_idx() {
                        copy_indices.push(f_idx);
                    }
                }
                let copy_btn_lbl = if copy_indices.len() > 1 {
                    format!("Copy Selected ({})", copy_indices.len())
                } else {
                    "Copy Row".to_string()
                };
                if ui
                    .add_enabled(
                        !copy_indices.is_empty(),
                        egui::Button::new(&copy_btn_lbl),
                    )
                    .on_hover_text(
                        "Copies all selected calibration result rows as tab-separated values (TSV, with header when multiple rows are selected) to the clipboard (Ctrl+C)",
                    )
                    .clicked()
                {
                    let tsv = build_rows_tsv(&app.completed_results, &copy_indices, as_returned);
                    if !tsv.is_empty() {
                        ui.ctx().copy_text(tsv);
                        app.push_log(
                            cal5700_core::LogLevel::Success,
                            format!(
                                "Copied {} calibration row(s) as TSV to clipboard.",
                                copy_indices.len()
                            ),
                        );
                    }
                }

                if ui
                    .add_enabled(
                        !app.completed_results.is_empty(),
                        egui::Button::new("Select All"),
                    )
                    .on_hover_text(
                        "Selects all visible rows in the Calibration Results table (Ctrl+Click to toggle individual rows, Shift+Click to select a range)",
                    )
                    .clicked()
                {
                    let vis_indices: Vec<usize> = app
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
                    app.selected_result_indices = vis_indices.iter().copied().collect();
                    if let Some(&first) = vis_indices.first() {
                        app.result_selection_anchor = Some(first);
                    }
                    if let Some(&last) = vis_indices.last() {
                        app.selected_result_idx = Some(last);
                    }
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
                ui.checkbox(&mut app.append_loaded_results, "Append")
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
                                RichText::new("Clear All").color(if can_clear {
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
                    let run_lbl = format!("Suncal PDF: #{}", sel_pt.index + 1);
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

            #[derive(Clone, Copy)]
            enum RowClickAction {
                Single(usize),
                Toggle(usize),
                RangeTo(usize),
                SelectAll,
            }
            #[derive(Clone)]
            enum ClipboardCopyAction {
                RowsTsv(Vec<usize>),
                StandardReadings(Vec<usize>),
                CalibratorOutputs(Vec<usize>),
                SingleValue(String),
            }

            let mut deferred_open_pdf: Option<std::path::PathBuf> = None;
            let mut deferred_run_suncal_idx: Option<usize> = None;
            let mut deferred_export_yaml_idx: Option<usize> = None;
            let mut deferred_click_action: Option<RowClickAction> = None;
            let mut deferred_copy_action: Option<ClipboardCopyAction> = None;

            let focused = app.focused_result_idx();
            let active_selected_vec: Vec<usize> = app
                .selected_result_indices
                .iter()
                .copied()
                .filter(|&i| i < app.completed_results.len())
                .collect();

            // Click anywhere on any row to select (Click / Ctrl+Click / Shift+Click); right-click or Ctrl+C to copy!
            egui::ScrollArea::horizontal()
                .id_salt("results_matrix_hscroll")
                .drag_to_scroll(false)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let (ctrl_or_cmd, shift) = ui.input(|i| {
                        (i.modifiers.command || i.modifiers.ctrl, i.modifiers.shift)
                    });
                    TableBuilder::new(ui)
                        .id_salt("results_matrix_tbl")
                        .striped(true)
                        .resizable(true)
                        .sense(egui::Sense::click())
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
                        .column(Column::initial(126.0))
                        .column(Column::initial(126.0))
                        .column(Column::initial(66.0))
                        .column(Column::initial(60.0))
                        .column(Column::initial(76.0))
                        .column(Column::initial(240.0))
                        .header(26.0, |mut header| {
                            for (title, tip) in [
                                ("#", "Click row to select; Ctrl+Click to toggle; Shift+Click to select range"),
                                ("Function", "Calibrated electrical function (click anywhere on row to select)"),
                                ("Test Point", "Cardinal nominal test point (click anywhere on row to select)"),
                                ("Cal Range", "Active calibrator hardware range"),
                                ("Error", "Deviation from calibrator output (physical SI units on zero points, % above 500 ppm, else ppm)"),
                                ("DMM Uncert.", "Expanded (k=2, 95%) measurement uncertainty with explicit unit"),
                                ("UUT Spec", "Calibrator (UUT) specification limit with explicit unit"),
                                ("Verdict", "ILAC-G8 / ASME B89.7.3.1 guardbanded conformance verdict"),
                                ("% Total", "Error as % of Total Uncertainty"),
                                ("Total Uncertainty", "RSS-combined uncertainty: sqrt(UUT Spec² + DMM Uncert.²)"),
                                ("TUR", "Test Uncertainty Ratio: UUT Spec / DMM Uncert."),
                                ("Calibrator Output", "Actual calibrator output readback (true resistance on OHM, programmed output on V/A)"),
                                ("Standard Reading", "Reference DMM / 5790A measured reading (right-click or Ctrl+C to copy)"),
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
                                    .map(|s| format_cal_and_std_for_row(r, s))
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

                                let is_row_selected = if app.selected_result_indices.is_empty() {
                                    focused == Some(orig_idx)
                                } else {
                                    app.selected_result_indices.contains(&orig_idx)
                                };
                                let is_focused = focused == Some(orig_idx);
                                row.set_selected(is_row_selected);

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
                                let ctx_target_indices: Vec<usize> =
                                    if active_selected_vec.contains(&orig_idx)
                                        && !active_selected_vec.is_empty()
                                    {
                                        active_selected_vec.clone()
                                    } else {
                                        vec![orig_idx]
                                    };

                                let mut inner_btn_clicked = false;
                                let mut inner_btn_resps: Vec<(egui::Response, Option<String>)> =
                                    Vec::new();

                                // 1. `#` Index selector button
                                row.col(|ui| {
                                    let idx_lbl = format!("{}", r.index + 1);
                                    let btn = egui::Button::new(
                                        RichText::new(&idx_lbl)
                                            .size(12.0)
                                            .strong()
                                            .color(if is_row_selected {
                                                Color32::WHITE
                                            } else {
                                                pal.accent_fg()
                                            }),
                                    )
                                    .fill(if is_focused {
                                        pal.accent
                                    } else if is_row_selected {
                                        pal.accent.gamma_multiply(0.75)
                                    } else {
                                        pal.card_alt_bg
                                    });
                                    let resp = ui.add(btn).on_hover_text(
                                        "Click to select row (Ctrl+Click to toggle, Shift+Click for range)",
                                    );
                                    if resp.clicked() {
                                        inner_btn_clicked = true;
                                    }
                                    inner_btn_resps.push((resp, Some(idx_lbl)));
                                });

                                // 2. Function
                                row.col(|ui| {
                                    let cell_rect = ui.max_rect();
                                    let fn_s = r.human_function_name();
                                    let txt = if is_row_selected {
                                        RichText::new(fn_s).strong().color(pal.accent_fg())
                                    } else {
                                        RichText::new(fn_s)
                                    };
                                    let resp = ui
                                        .add(egui::Label::new(txt).sense(egui::Sense::click()))
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let bg_resp = ui
                                        .interact(
                                            cell_rect,
                                            ui.id().with(("res_col_fn", orig_idx)),
                                            egui::Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if resp.clicked() || bg_resp.clicked() {
                                        inner_btn_clicked = true;
                                    }
                                    inner_btn_resps.push((resp.union(bg_resp), Some(fn_s.to_string())));
                                });

                                // 3. Test Point (Cardinal Nominal: `nominal_setpoint.unwrap_or(nominal)`)
                                row.col(|ui| {
                                    let cell_rect = ui.max_rect();
                                    let tp_s = r.clean_test_point(false);
                                    let txt = if is_row_selected {
                                        RichText::new(&tp_s).strong().color(pal.accent_fg())
                                    } else {
                                        RichText::new(&tp_s)
                                    };
                                    let resp = ui
                                        .add(egui::Label::new(txt).sense(egui::Sense::click()))
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    let bg_resp = ui
                                        .interact(
                                            cell_rect,
                                            ui.id().with(("res_col_tp", orig_idx)),
                                            egui::Sense::click(),
                                        )
                                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                                    if resp.clicked() || bg_resp.clicked() {
                                        inner_btn_clicked = true;
                                    }
                                    inner_btn_resps.push((resp.union(bg_resp), Some(tp_s)));
                                });

                                // 4..7. Cal Range, Error, DMM Uncert., UUT Spec
                                for (c_idx, cell_txt) in
                                    [&cal_rng_str, &err_str, &dmm_u_str, &spec_str]
                                        .into_iter()
                                        .enumerate()
                                {
                                    row.col(|ui| {
                                        let cell_rect = ui.max_rect();
                                        let resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(cell_txt).monospace(),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        let bg_resp = ui
                                            .interact(
                                                cell_rect,
                                                ui.id().with(("res_col_a", orig_idx, c_idx)),
                                                egui::Sense::click(),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if resp.clicked() || bg_resp.clicked() {
                                            inner_btn_clicked = true;
                                        }
                                        inner_btn_resps.push((
                                            resp.union(bg_resp),
                                            Some((*cell_txt).clone()),
                                        ));
                                    });
                                }

                                // 8. Verdict pill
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
                                        .on_hover_text("Click to select row and focus plot");
                                    if resp.clicked() {
                                        inner_btn_clicked = true;
                                    }
                                    inner_btn_resps.push((resp, Some(v_lbl.to_string())));
                                });

                                // 9..16. % Total, Total Uncert., TUR, Calibrator Output, Standard Reading, THP
                                for (c_idx, cell_txt) in [
                                    &pct_tot_str,
                                    &tot_u_str,
                                    &tur_str,
                                    &uut_str,
                                    &std_str,
                                    &temp_str,
                                    &rh_str,
                                    &press_str,
                                ]
                                .into_iter()
                                .enumerate()
                                {
                                    row.col(|ui| {
                                        let cell_rect = ui.max_rect();
                                        let resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(cell_txt).monospace(),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        let bg_resp = ui
                                            .interact(
                                                cell_rect,
                                                ui.id().with(("res_col_b", orig_idx, c_idx)),
                                                egui::Sense::click(),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if resp.clicked() || bg_resp.clicked() {
                                            inner_btn_clicked = true;
                                        }
                                        inner_btn_resps.push((
                                            resp.union(bg_resp),
                                            Some((*cell_txt).clone()),
                                        ));
                                    });
                                }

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
                                            let resp = ui
                                                .add(
                                                    egui::Label::new(
                                                        RichText::new("No As-Returned reading")
                                                            .size(12.0)
                                                            .color(pal.text_secondary),
                                                    )
                                                    .sense(egui::Sense::click()),
                                                )
                                                .on_hover_cursor(egui::CursorIcon::PointingHand);
                                            if resp.clicked() {
                                                inner_btn_clicked = true;
                                            }
                                            inner_btn_resps.push((
                                                resp,
                                                Some("No As-Returned reading".to_string()),
                                            ));
                                            return;
                                        };
                                        let text = format_row_flags_text(r, Some(st), tur);
                                        let color = if st.is_trending
                                            || !st.outlier_indices.is_empty()
                                        {
                                            pal.weak
                                        } else if text.starts_with("Simple acc.")
                                            || !r.notes.is_empty()
                                        {
                                            pal.text_secondary
                                        } else {
                                            pal.text_muted
                                        };
                                        let resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(&text).size(12.0).color(color),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if resp.clicked() {
                                            inner_btn_clicked = true;
                                        }
                                        inner_btn_resps.push((resp, Some(text)));
                                    });
                                });

                                let row_resp = row
                                    .response()
                                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                                if row_resp.clicked() || inner_btn_clicked {
                                    deferred_click_action = Some(if shift {
                                        RowClickAction::RangeTo(orig_idx)
                                    } else if ctrl_or_cmd {
                                        RowClickAction::Toggle(orig_idx)
                                    } else {
                                        RowClickAction::Single(orig_idx)
                                    });
                                }

                                let attach_ctx_menu =
                                    |resp: egui::Response,
                                     cell_opt: Option<String>,
                                     hdr_owned: String,
                                     targets: Vec<usize>,
                                     single_std: String,
                                     single_uut: String,
                                     pdf_clone: Option<(std::path::PathBuf, std::path::PathBuf)>,
                                     click_out: &mut Option<RowClickAction>,
                                     copy_out: &mut Option<ClipboardCopyAction>,
                                     sun_out: &mut Option<usize>,
                                     yml_out: &mut Option<usize>,
                                     pdf_out: &mut Option<std::path::PathBuf>| {
                                        resp.context_menu(|ui| {
                                            ui.label(RichText::new(&hdr_owned).strong());
                                            ui.separator();
                                            if let Some(cell_val) = cell_opt {
                                                if ui
                                                    .button(format!("Copy Cell Value ({cell_val})"))
                                                    .clicked()
                                                {
                                                    *copy_out = Some(
                                                        ClipboardCopyAction::SingleValue(cell_val),
                                                    );
                                                    ui.close_menu();
                                                }
                                            }
                                            let n_sel = targets.len();
                                            let copy_rows_lbl = if n_sel > 1 {
                                                format!("Copy Selected Rows ({n_sel}) as TSV")
                                            } else {
                                                "Copy Selected Rows (1) as TSV".to_string()
                                            };
                                            if ui.button(copy_rows_lbl).clicked() {
                                                *copy_out = Some(ClipboardCopyAction::RowsTsv(
                                                    targets.clone(),
                                                ));
                                                ui.close_menu();
                                            }
                                            if ui
                                                .button(if n_sel > 1 {
                                                    format!("Copy Standard Reading ({n_sel} rows)")
                                                } else {
                                                    format!("Copy Standard Reading ({single_std})")
                                                })
                                                .clicked()
                                            {
                                                if n_sel > 1 {
                                                    *copy_out = Some(
                                                        ClipboardCopyAction::StandardReadings(
                                                            targets.clone(),
                                                        ),
                                                    );
                                                } else {
                                                    *copy_out = Some(
                                                        ClipboardCopyAction::SingleValue(
                                                            single_std.clone(),
                                                        ),
                                                    );
                                                }
                                                ui.close_menu();
                                            }
                                            if ui
                                                .button(if n_sel > 1 {
                                                    format!("Copy Calibrator Output ({n_sel} rows)")
                                                } else {
                                                    format!("Copy Calibrator Output ({single_uut})")
                                                })
                                                .clicked()
                                            {
                                                if n_sel > 1 {
                                                    *copy_out = Some(
                                                        ClipboardCopyAction::CalibratorOutputs(
                                                            targets.clone(),
                                                        ),
                                                    );
                                                } else {
                                                    *copy_out = Some(
                                                        ClipboardCopyAction::SingleValue(
                                                            single_uut.clone(),
                                                        ),
                                                    );
                                                }
                                                ui.close_menu();
                                            }
                                            if ui.button("Select All Rows").clicked() {
                                                *click_out = Some(RowClickAction::SelectAll);
                                                ui.close_menu();
                                            }
                                            ui.separator();
                                            if ui.button("Focus Point in Plot").clicked() {
                                                *click_out = Some(RowClickAction::Single(orig_idx));
                                                ui.close_menu();
                                            }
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

                                attach_ctx_menu(
                                    row_resp,
                                    None,
                                    pt_hdr.clone(),
                                    ctx_target_indices.clone(),
                                    std_str.clone(),
                                    uut_str.clone(),
                                    row_pdf_opt.clone(),
                                    &mut deferred_click_action,
                                    &mut deferred_copy_action,
                                    &mut deferred_run_suncal_idx,
                                    &mut deferred_export_yaml_idx,
                                    &mut deferred_open_pdf,
                                );
                                for (b_resp, cell_opt) in inner_btn_resps {
                                    attach_ctx_menu(
                                        b_resp,
                                        cell_opt,
                                        pt_hdr.clone(),
                                        ctx_target_indices.clone(),
                                        std_str.clone(),
                                        uut_str.clone(),
                                        row_pdf_opt.clone(),
                                        &mut deferred_click_action,
                                        &mut deferred_copy_action,
                                        &mut deferred_run_suncal_idx,
                                        &mut deferred_export_yaml_idx,
                                        &mut deferred_open_pdf,
                                    );
                                }
                            });
                        });
                });

            // Keyboard Up/Down row selection, Ctrl+A Select All, & Ctrl+C copy of ALL selected rows:
            if !ui.ctx().wants_keyboard_input() && !filtered_indices.is_empty() {
                let (go_up, go_down, shift_held, select_all_req, copy_req) = ui.input(|i| {
                    let up = i.key_pressed(egui::Key::ArrowUp);
                    let down = i.key_pressed(egui::Key::ArrowDown);
                    let shift = i.modifiers.shift;
                    let sel_all =
                        (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::A);
                    let copy = i.events.iter().any(|ev| matches!(ev, egui::Event::Copy))
                        || ((i.modifiers.command || i.modifiers.ctrl)
                            && i.key_pressed(egui::Key::C));
                    (up, down, shift, sel_all, copy)
                });
                if select_all_req {
                    deferred_click_action = Some(RowClickAction::SelectAll);
                } else if go_up || go_down {
                    let cur_pos = focused
                        .and_then(|sel| filtered_indices.iter().position(|&idx| idx == sel))
                        .unwrap_or(0);
                    let next_pos = if go_up {
                        cur_pos.saturating_sub(1)
                    } else {
                        (cur_pos + 1).min(filtered_indices.len() - 1)
                    };
                    let target_idx = filtered_indices[next_pos];
                    deferred_click_action = Some(if shift_held {
                        RowClickAction::RangeTo(target_idx)
                    } else {
                        RowClickAction::Single(target_idx)
                    });
                }
                if copy_req {
                    let mut rows_to_copy: Vec<usize> = app
                        .selected_result_indices
                        .iter()
                        .copied()
                        .filter(|&i| i < app.completed_results.len())
                        .collect();
                    if rows_to_copy.is_empty() {
                        if let Some(sel) = focused {
                            rows_to_copy.push(sel);
                        }
                    }
                    if !rows_to_copy.is_empty() {
                        deferred_copy_action = Some(ClipboardCopyAction::RowsTsv(rows_to_copy));
                    }
                }
            }

            if let Some(action) = deferred_click_action {
                match action {
                    RowClickAction::Single(idx) => {
                        app.selected_result_idx = Some(idx);
                        app.selected_result_indices.clear();
                        app.selected_result_indices.insert(idx);
                        app.result_selection_anchor = Some(idx);
                    }
                    RowClickAction::Toggle(idx) => {
                        if app.selected_result_indices.is_empty() {
                            if let Some(prev) = focused {
                                app.selected_result_indices.insert(prev);
                            }
                        }
                        if !app.selected_result_indices.remove(&idx) {
                            app.selected_result_indices.insert(idx);
                        }
                        app.selected_result_idx = Some(idx);
                        app.result_selection_anchor = Some(idx);
                    }
                    RowClickAction::RangeTo(idx) => {
                        let anchor = app.result_selection_anchor.or(focused).unwrap_or(idx);
                        app.selected_result_indices.clear();
                        if let (Some(p0), Some(p1)) = (
                            filtered_indices.iter().position(|&i| i == anchor),
                            filtered_indices.iter().position(|&i| i == idx),
                        ) {
                            let lo = p0.min(p1);
                            let hi = p0.max(p1);
                            for &r_idx in &filtered_indices[lo..=hi] {
                                app.selected_result_indices.insert(r_idx);
                            }
                        } else {
                            let lo = anchor.min(idx);
                            let hi = anchor.max(idx);
                            for r_idx in lo..=hi {
                                if r_idx < app.completed_results.len() {
                                    app.selected_result_indices.insert(r_idx);
                                }
                            }
                        }
                        app.selected_result_idx = Some(idx);
                        if app.result_selection_anchor.is_none() {
                            app.result_selection_anchor = Some(anchor);
                        }
                    }
                    RowClickAction::SelectAll => {
                        app.selected_result_indices = filtered_indices.iter().copied().collect();
                        if let Some(&first) = filtered_indices.first() {
                            app.result_selection_anchor = Some(first);
                        }
                        if let Some(&last) = filtered_indices.last() {
                            app.selected_result_idx = Some(last);
                        }
                    }
                }
            }

            if let Some(copy_act) = deferred_copy_action {
                match copy_act {
                    ClipboardCopyAction::RowsTsv(indices) => {
                        let tsv = build_rows_tsv(&app.completed_results, &indices, as_returned);
                        if !tsv.is_empty() {
                            ui.ctx().copy_text(tsv);
                            app.push_log(
                                cal5700_core::LogLevel::Success,
                                format!(
                                    "Copied {} calibration row(s) as TSV to clipboard.",
                                    indices.len()
                                ),
                            );
                        }
                    }
                    ClipboardCopyAction::StandardReadings(indices) => {
                        let lines: Vec<String> = indices
                            .iter()
                            .filter_map(|&i| app.completed_results.get(i))
                            .map(|r| {
                                stage_stats(r, as_returned)
                                    .map(|s| format_cal_and_std_for_row(r, s).1)
                                    .unwrap_or_else(|| "—".to_string())
                            })
                            .collect();
                        if !lines.is_empty() {
                            ui.ctx().copy_text(lines.join("\n"));
                            app.push_log(
                                cal5700_core::LogLevel::Success,
                                format!(
                                    "Copied {} Standard Reading value(s) to clipboard.",
                                    lines.len()
                                ),
                            );
                        }
                    }
                    ClipboardCopyAction::CalibratorOutputs(indices) => {
                        let lines: Vec<String> = indices
                            .iter()
                            .filter_map(|&i| app.completed_results.get(i))
                            .map(|r| {
                                stage_stats(r, as_returned)
                                    .map(|s| format_cal_and_std_for_row(r, s).0)
                                    .unwrap_or_else(|| "—".to_string())
                            })
                            .collect();
                        if !lines.is_empty() {
                            ui.ctx().copy_text(lines.join("\n"));
                            app.push_log(
                                cal5700_core::LogLevel::Success,
                                format!(
                                    "Copied {} Calibrator Output value(s) to clipboard.",
                                    lines.len()
                                ),
                            );
                        }
                    }
                    ClipboardCopyAction::SingleValue(val) => {
                        ui.ctx().copy_text(val.clone());
                        app.push_log(
                            cal5700_core::LogLevel::Success,
                            format!("Copied \"{val}\" to clipboard."),
                        );
                    }
                }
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
