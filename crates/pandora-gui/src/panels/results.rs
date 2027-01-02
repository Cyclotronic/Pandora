//! Workspace 4 (Bottom Half): Color-Graded Metrological Results Matrix + Separate As-Found / As-Returned
//! Vector PDF Certificate, CSV/JSON Exporters, Native Explorer Save/Load Dataset (`.json`) with Append,
//! Explicit Clear All Data Results, Cal Range column, physical SI units on zero points, and shared grid integration.

use crate::app::Cal5700App;
use crate::file_dialog::{pick_open_dataset_json, pick_save_dataset_json, DialogOutcome};
use crate::grid::{sort_permutation, Cell, Grid};
use crate::panels::stage::{stage_label, stage_stats};
use crate::theme::{card_frame, draw_outlined_pill, draw_pill, Palette};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use pandora_core::report::CertificateStage;
use pandora_core::{EngineCommand, SpecGrade};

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

/// Non-color symbol + label for each conformance verdict so color is never the sole data cue.
pub fn verdict_accessible_label(short_label: &str) -> &'static str {
    match short_label {
        "PASS" => "✓ PASS",
        "PASS*" => "≈ PASS*",
        "INDET" => "? INDET",
        "FAIL*" => "! FAIL*",
        "FAIL" => "✕ FAIL",
        "N/T" => "— N/T",
        _ => "· NO DATA",
    }
}

pub fn verdict_description(short_label: &str) -> &'static str {
    match short_label {
        "PASS" => "PASS: Measured error is within tolerance with full guardband margin (ILAC-G8 / ASME B89.7.3.1).",
        "PASS*" => "PASS* (Conditional Pass): Measured error is within tolerance, but the expanded uncertainty band overlaps the tolerance boundary.",
        "INDET" => "INDET (Indeterminate): Test Uncertainty Ratio (TUR) is too low to establish pass/fail conformance reliably.",
        "FAIL*" => "FAIL* (Conditional Fail): Measured error exceeds tolerance, but the expanded uncertainty band still touches the tolerance boundary.",
        "FAIL" => "FAIL: Measured error exceeds tolerance beyond the expanded uncertainty guardband.",
        "N/T" => "N/T (Not Tested): Point was skipped or faulted before a valid reading was captured.",
        _ => "No measurement data recorded for this stage.",
    }
}

pub fn verdict_color(verdict: pandora_core::ConformanceVerdict, pal: &Palette) -> Color32 {
    use pandora_core::ConformanceVerdict as V;
    match verdict {
        V::Pass => pal.good,
        V::ConditionalPass => pal.pass,
        V::IndeterminateLowTur => pal.weak,
        V::ConditionalFail | V::Fail => pal.bad,
        V::NotTested => pal.text_muted,
    }
}

pub const RESULTS_COL_HEADERS: &[&str] = &[
    "#",
    "Function",
    "Applied Point",
    "Calibrator Output",
    "Calibrator Range",
    "Reference Range",
    "Standard Reading",
    "Error",
    "Reference Uncertainty",
    "UUT Specification",
    "% Total",
    "Total Uncertainty",
    "TUR",
    "Temperature [°C]",
    "Humidity [%]",
    "Pressure [hPa]",
    "Verdict",
    "Flags / Notes",
    "Annotation",
];

/// Column indices hidden from the Calibration Results table while `novice_mode` is active:
/// `Cal Range` (4), `DMM Range` (5), `TUR` (12), `Flags / Notes` (17), `Annotation` (18).
pub const NOVICE_HIDDEN_RESULTS_COLS: &[usize] = &[4, 5, 12, 17, 18];

/// Name of the results table's grid; the grid keeps its selection and sort under it.
const RESULTS_GRID_NAME: &str = "results_matrix_grid";

const RESULTS_COL_TIPS: &[&str] = &[
    "Click row to select; drag or Shift+Click to select range",
    "Calibrated electrical function",
    "Cardinal nominal test point",
    "Actual calibrator output readback (true resistance on OHM, programmed output on V/A)",
    "Active calibrator hardware range",
    "Active Reference DMM / Transfer Standard range",
    "Reference DMM / 5790A measured reading",
    "Deviation from calibrator output (physical SI units on zero points, % above 500 ppm, else ppm)",
    "Expanded (k=2, 95%) measurement uncertainty with explicit unit",
    "Calibrator (UUT) specification limit with explicit unit",
    "Error as % of Total Uncertainty",
    "RSS-combined uncertainty: sqrt(UUT Spec² + DMM Uncert.²)",
    "Test Uncertainty Ratio: UUT Spec / DMM Uncert.",
    "Lab ambient temperature",
    "Lab relative humidity",
    "Lab barometric pressure",
    "ILAC-G8 / ASME B89.7.3.1 guardbanded conformance verdict:\n• ✓ PASS — Within tolerance with full guardband margin\n• ≈ PASS* — Conditional Pass (in tolerance, uncertainty overlaps limit)\n• ? INDET — Indeterminate (TUR too low for reliable decision)\n• ! FAIL* — Conditional Fail (out of tolerance, uncertainty touches limit)\n• ✕ FAIL — Exceeds tolerance beyond guardband\n• — N/T — Not Tested / skipped",
    "Settling drift, outliers, rejected samples, and notes",
    "Inline operator point/row annotation (included in CSV/JSON exports, copy-paste, and PDF certificates)",
];

fn format_cal_and_std_for_row(
    r: &pandora_core::RangePointResult,
    stats: &pandora_core::SampleBurstStats,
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
    r: &pandora_core::RangePointResult,
    stats: Option<&pandora_core::SampleBurstStats>,
    tur: Option<f64>,
) -> String {
    if let Some(reason) = r.skip_reason_text() {
        let trimmed = reason.trim();
        if trimmed.starts_with("SKIPPED:") || trimmed.starts_with("FAULT") {
            return trimmed.to_string();
        }
        return format!("SKIPPED: {trimmed}");
    }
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
    if !r.superseded_post.is_empty() {
        if !flg.is_empty() && !flg.ends_with(' ') {
            flg.push(' ');
        }
        flg.push_str(&format!("RERUN({} earlier) ", r.superseded_post.len()));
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

pub fn result_cell(r: &pandora_core::RangePointResult, as_returned: bool, c: usize) -> Cell {
    let stats = stage_stats(r, as_returned);
    let measured_stats = if r.is_skipped() { None } else { stats };
    let limit = |text: String, s: &pandora_core::SampleBurstStats, ppm: f64| {
        if r.is_zero_point() {
            Cell::number(text, ppm.abs() * 1e-6 * r.zero_scale(s), &r.unit)
        } else {
            Cell::number(text, ppm.abs(), "ppm")
        }
    };
    match c {
        0 => Cell::number(format!("{}", r.index + 1), (r.index + 1) as f64, ""),
        1 => Cell::text(r.human_function_name()),
        2 => Cell::text(r.clean_test_point(false)),
        3 => match measured_stats {
            Some(s) => {
                let (uut_str, _) = format_cal_and_std_for_row(r, s);
                Cell::number(uut_str, r.nominal, &r.unit)
            }
            None => Cell::empty("—"),
        },
        4 => Cell::text(r.human_cal_range(false)),
        5 => Cell::text(r.human_dmm_range(false)),
        6 => match measured_stats {
            Some(s) => {
                let (_, std_str) = format_cal_and_std_for_row(r, s);
                Cell::number(std_str, s.mean, &r.unit)
            }
            None => Cell::empty("—"),
        },
        7 => match measured_stats {
            Some(s) => Cell::number(
                r.format_error_with_unit(s, false),
                if r.is_zero_point() {
                    s.mean
                } else {
                    s.mean_ppm
                },
                if r.is_zero_point() { &r.unit } else { "ppm" },
            ),
            None => Cell::empty("—"),
        },
        8 => match measured_stats {
            Some(s) => r
                .measurement_uncert_ppm(s)
                .map(|v| limit(r.format_dmm_unc_with_unit(s, false), s, v))
                .unwrap_or_else(|| Cell::empty("—")),
            None => Cell::empty("—"),
        },
        9 => limit(
            r.format_uut_spec_with_unit(stats.unwrap_or(&r.pre_stats), false),
            stats.unwrap_or(&r.pre_stats),
            r.spec_ppm,
        ),
        10 => match measured_stats {
            Some(s) => {
                let pct = r.stage_pct_of_total_uncert(s);
                Cell::number(format!("{:+.1}%", pct), pct, "%")
            }
            None => Cell::empty("—"),
        },
        11 => match measured_stats {
            Some(s) => limit(
                r.format_total_unc_with_unit(s, false),
                s,
                r.total_uncertainty_ppm(s),
            ),
            None => Cell::empty("—"),
        },
        12 => match measured_stats.and_then(|s| r.stage_tur(s)) {
            Some(tur) => Cell::number(format!("{tur:.2}:1"), tur, ":1"),
            None => Cell::empty("—"),
        },
        13 => match r.env_temp_c {
            Some(t) => Cell::number(format!("{t:.2}"), t, "°C"),
            None => Cell::empty("—"),
        },
        14 => match r.env_rh_pct {
            Some(rh) => Cell::number(format!("{rh:.1}"), rh, "%"),
            None => Cell::empty("—"),
        },
        15 => match r.env_pressure_hpa {
            Some(p) => Cell::number(format!("{p:.1}"), p, "hPa"),
            None => Cell::empty("—"),
        },
        16 => {
            if r.is_skipped() {
                Cell::text(pandora_core::ConformanceVerdict::NotTested.short_label())
            } else {
                match stats {
                    Some(s) => Cell::text(r.stage_verdict(s).short_label()),
                    None => Cell::text("NO DATA"),
                }
            }
        }
        17 => {
            let tur = measured_stats.and_then(|s| r.stage_tur(s));
            Cell::text(format_row_flags_text(r, measured_stats, tur))
        }
        18 => Cell::text(r.annotation.as_deref().unwrap_or("")),
        _ => Cell::empty(""),
    }
}

/// Builds a deterministic filename mode suffix (e.g. `DCV`, `DCV_OHMS`, `DCV_ACV_OHMS_DCI_ACI`)
/// from the measurement modes present in `results`.
pub fn report_modes_slug(results: &[pandora_core::RangePointResult]) -> String {
    let mut modes: Vec<&'static str> = Vec::new();
    let mut add = |m: &'static str| {
        if !modes.contains(&m) {
            modes.push(m);
        }
    };
    for r in results {
        let f = r.function.trim().to_ascii_uppercase();
        if f.contains("DCV") {
            add("DCV");
        } else if f.contains("ACV") {
            add("ACV");
        } else if f.contains("OHM") || f.contains("RES") {
            add("OHMS");
        } else if f.contains("DCI") {
            add("DCI");
        } else if f.contains("ACI") {
            add("ACI");
        } else if f.contains("WBV") {
            add("WBV");
        }
    }
    const ORDER: &[&str] = &["DCV", "ACV", "OHMS", "DCI", "ACI", "WBV"];
    let ordered: Vec<&str> = ORDER
        .iter()
        .copied()
        .filter(|m| modes.contains(m))
        .collect();
    if ordered.is_empty() {
        "ALL".to_string()
    } else {
        ordered.join("_")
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
            let mut c_skipped = 0usize;
            let mut c_missing = 0usize;
            for r in &app.completed_results {
                if r.is_skipped() {
                    c_skipped += 1;
                    continue;
                }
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
                        .strong()
                        .color(pal.table_chart_title),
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
                crate::theme::combo_box("res_fn_filter")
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
                crate::theme::combo_box("res_grade_filter")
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
                if c_skipped > 0 {
                    draw_pill(
                        ui,
                        &format!("Skipped: {c_skipped}"),
                        pal.text_primary,
                        pal.card_alt_bg,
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
                    pandora_core::LabEnvSummary::from_results(&app.completed_results)
                {
                    let has_rh = env.mean_rh_pct.is_finite() && env.mean_rh_pct > 0.0;
                    let thp_txt = if has_rh {
                        format!(
                            "THP {:+.1} °C • {:.0}% RH",
                            env.mean_temp_c, env.mean_rh_pct
                        )
                    } else {
                        format!("Temp {:+.2} °C", env.mean_temp_c)
                    };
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
                    let rh_note = if has_rh {
                        format!(" • {:.1}% RH", env.mean_rh_pct)
                    } else {
                        String::new()
                    };
                    let p_note = if env.mean_pressure_hpa.is_finite() && env.mean_pressure_hpa > 0.0
                    {
                        format!(" • {:.1} hPa", env.mean_pressure_hpa)
                    } else {
                        String::new()
                    };
                    resp.on_hover_text(format!(
                        "Mean Ambient across {} points: {:+.2} °C{rh_note}{p_note}",
                        app.completed_results.len(),
                        env.mean_temp_c,
                    ));
                }
            });

            // Collapsible Calibration Specifications limits & live recalculation block (#10)
            ui.add_space(4.0);
            egui::CollapsingHeader::new(
                RichText::new("Calibration Specifications & Live Recalculation")
                    .strong()
                    .size(12.5)
                    .color(pal.accent_fg()),
            )
            .id_salt("results_cal_specs_collapsible")
            .default_open(false)
            .show(ui, |ui| {
                crate::panels::cal_specs::CalibrationSpecsPanel::show(app, ui, pal);
            });

            // Poll any in-flight native file dialog running on a background thread so the UI
            // thread never freezes while the OS file dialog is open.
            let mut completed_dialog = None;
            if let Some(ref rx) = app.pending_dataset_dialog {
                match rx.try_recv() {
                    Ok(res) => completed_dialog = Some(res),
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        app.pending_dataset_dialog = None;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                }
            }
            if let Some((kind, fallback_path, outcome)) = completed_dialog {
                app.pending_dataset_dialog = None;
                match (kind, outcome) {
                    (crate::app::DatasetDialogKind::Save, DialogOutcome::Selected(chosen)) => {
                        if let Err(err) = app.save_results_dataset_to_path(&chosen) {
                            app.last_export_banner = Some((false, err, Vec::new()));
                        }
                    }
                    (
                        crate::app::DatasetDialogKind::Save,
                        DialogOutcome::FallbackModalNeeded,
                    ) => {
                        app.dataset_file_modal_is_save = true;
                        app.dataset_file_path_text = fallback_path.display().to_string();
                        app.dataset_file_modal_open = true;
                    }
                    (crate::app::DatasetDialogKind::Load, DialogOutcome::Selected(chosen)) => {
                        let append = app.append_loaded_results;
                        if let Err(err) = app.load_results_dataset_from_path(&chosen, append) {
                            app.last_export_banner = Some((false, err, Vec::new()));
                        }
                    }
                    (
                        crate::app::DatasetDialogKind::Load,
                        DialogOutcome::FallbackModalNeeded,
                    ) => {
                        app.dataset_file_modal_is_save = false;
                        if app.dataset_file_path_text.trim().is_empty() {
                            app.dataset_file_path_text = fallback_path.display().to_string();
                        }
                        app.dataset_file_modal_open = true;
                    }
                    (crate::app::DatasetDialogKind::Upgrade, DialogOutcome::Selected(chosen)) => {
                        let outcome = pandora_core::record_upgrade::upgrade_file(&chosen);
                        let text = outcome.describe();
                        let copies = match &outcome {
                            pandora_core::record_upgrade::UpgradeOutcome::Upgraded {
                                copy, ..
                            } => vec![copy.clone()],
                            _ => Vec::new(),
                        };
                        app.last_export_banner = Some((!outcome.is_failure(), text, copies));
                    }
                    (
                        crate::app::DatasetDialogKind::ExportRaw,
                        DialogOutcome::Selected(chosen),
                    ) => {
                        if let Err(err) = app.export_raw_results_to_path(&chosen) {
                            app.last_export_banner = Some((false, err, Vec::new()));
                        }
                    }
                    (
                        crate::app::DatasetDialogKind::ExportRaw,
                        DialogOutcome::FallbackModalNeeded,
                    ) => {
                        if let Err(err) = app.export_raw_results_to_path(&fallback_path) {
                            app.last_export_banner = Some((false, err, Vec::new()));
                        }
                    }
                    (
                        crate::app::DatasetDialogKind::ImportRaw,
                        DialogOutcome::Selected(chosen),
                    ) => {
                        let append = app.append_loaded_results;
                        if let Err(err) = app.import_raw_results_from_path(&chosen, append) {
                            app.last_export_banner = Some((false, err, Vec::new()));
                        }
                    }
                    _ => {}
                }
            }
            let dialog_busy = app.pending_dataset_dialog.is_some();

            // Grouped Export Data Module (always visible in both Standard and Novice modes)
            ui.add_space(4.0);
            let mut export_pdf_request: Option<Option<CertificateStage>> = None;
            let mut export_csv_json_clicked = false;
            let mut save_data_clicked = false;
            let mut export_raw_clicked = false;
            let mut suncal_run_pt: Option<pandora_core::RangePointResult> = None;
            let mut open_suncal_pdf: Option<std::path::PathBuf> = None;
            let stage_has_data = app
                .completed_results
                .iter()
                .any(|r| stage_stats(r, as_returned).is_some());
            let has_results = !app.completed_results.is_empty();
            let focused_pt = app
                .focused_result_idx()
                .map(|i| app.completed_results[i].clone());
            let suncal_busy = app.suncal_running_point.is_some();
            let suncal_existing = focused_pt.as_ref().and_then(|pt| {
                app.suncal_reports
                    .get(&(pt.index, as_returned))
                    .cloned()
            });
            let export_out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
            let novice_mode = app.novice_mode;

            crate::panels::export_data::show_export_data_module(
                ui,
                pal,
                "results",
                &mut app.results_export_filename,
                crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME,
                &export_out_dir,
                novice_mode,
                |ui| {
                    let pdf_btn = egui::Button::new(
                        RichText::new(format!("Save PDF: {}", stage_label(as_returned)))
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.accent);
                    if ui
                        .add_enabled(stage_has_data, pdf_btn)
                        .on_hover_text(
                            "Writes two PDF files into your Reports directory using the File Name above: a Simplified Summary PDF (*_summary.pdf) and a Full PDF (*_full.pdf)",
                        )
                        .on_disabled_hover_text("No readings for the stage shown here")
                        .clicked()
                    {
                        export_pdf_request = Some(Some(if as_returned {
                            CertificateStage::AsReturned
                        } else {
                            CertificateStage::AsFound
                        }));
                    }

                    if any_post
                        && ui
                            .button("Save Both PDFs")
                            .on_hover_text(
                                "Writes two separate PDF certificates (As-Found and As-Returned) using the File Name above",
                            )
                            .clicked()
                    {
                        export_pdf_request = Some(None);
                    }

                    if ui
                        .add_enabled(has_results, egui::Button::new("Export CSV + JSON"))
                        .on_hover_text(
                            "Exports one CSV and one JSON holding every point into your Reports directory using the File Name above",
                        )
                        .clicked()
                    {
                        export_csv_json_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_results && !dialog_busy,
                            egui::Button::new(RichText::new("Save Data...").strong()),
                        )
                        .on_hover_text(
                            "Choose a destination .json file (pre-filled with File Name above) to save all captured calibration points and user tags",
                        )
                        .clicked()
                    {
                        save_data_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_results && !dialog_busy,
                            egui::Button::new(RichText::new("Export RAW data").strong()),
                        )
                        .on_hover_text(
                            "Export ALL captured individual raw samples (kept + discarded settling readings + environmental samples) to a portable .raw.json file",
                        )
                        .clicked()
                    {
                        export_raw_clicked = true;
                    }

                    if let Some(ref sel_pt) = focused_pt {
                        let has_stage = stage_stats(sel_pt, as_returned).is_some();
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
                            suncal_run_pt = Some(sel_pt.clone());
                        }
                        if suncal_busy {
                            draw_pill(ui, "Running Suncal…", Color32::WHITE, pal.accent);
                        }
                        if let Some((ref yaml_p, ref pdf_p)) = suncal_existing {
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
                                open_suncal_pdf = Some(pdf_p.clone());
                            }
                        }
                    }
                },
            );

            if let Some(stage) = export_pdf_request {
                use std::hash::{Hash, Hasher};
                let custom_name = app.results_export_filename.trim();
                let fname = if !custom_name.is_empty() {
                    crate::panels::export_data::resolve_export_filename(
                        custom_name,
                        crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME,
                        "pdf",
                    )
                } else {
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let cal_slug = app.config.calibrator_family.filename_slug();
                    let modes_slug = report_modes_slug(&app.completed_results);
                    if stage == Some(CertificateStage::AsReturned) {
                        format!("{cal_slug}_as_returned_{modes_slug}_{ts}.pdf")
                    } else {
                        format!("{cal_slug}_as_found_{modes_slug}_{ts}.pdf")
                    }
                };
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                format!("{stage:?}").hash(&mut hasher);
                fname.hash(&mut hasher);
                app.completed_results.len().hash(&mut hasher);
                for r in &app.completed_results {
                    r.index.hash(&mut hasher);
                    r.nominal.to_bits().hash(&mut hasher);
                    r.pre_stats.mean.to_bits().hash(&mut hasher);
                    r.post_stats
                        .as_ref()
                        .map(|s| s.mean.to_bits())
                        .hash(&mut hasher);
                    r.annotation.hash(&mut hasher);
                }
                let fp = hasher.finish();
                let is_dup = app
                    .last_pdf_report_fingerprint
                    .as_ref()
                    .is_some_and(|(prev_fp, _)| *prev_fp == fp);
                if is_dup && app.duplicate_report_warn_fp != Some(fp) {
                    let prev_name = app
                        .last_pdf_report_fingerprint
                        .as_ref()
                        .map(|(_, n)| n.as_str())
                        .unwrap_or("previous report");
                    app.duplicate_report_warn_fp = Some(fp);
                    app.last_export_banner = Some((
                        false,
                        format!(
                            "Duplicate report detected: identical data was already exported as `{prev_name}`. Click Save PDF again to confirm creating another copy."
                        ),
                        Vec::new(),
                    ));
                } else {
                    app.duplicate_report_warn_fp = None;
                    app.sync_config_from_forms();
                    app.last_pdf_report_fingerprint = Some((fp, fname.clone()));
                    let pdf_path = app.config.output_dir.join(&fname);
                    app.last_export_banner = Some((
                        true,
                        format!(
                            "Generating PDF certificate `{fname}` in {}...",
                            app.config.output_dir.display()
                        ),
                        Vec::new(),
                    ));
                    app.sync_ial_context_to_config();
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
            }

            if export_csv_json_clicked {
                app.sync_config_from_forms();
                app.sync_ial_context_to_config();
                let custom_name = app.results_export_filename.trim();
                let (csv_path, json_path) = if !custom_name.is_empty() {
                    (
                        crate::panels::export_data::resolve_export_path(
                            &app.config.output_dir,
                            custom_name,
                            crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME,
                            "csv",
                        ),
                        crate::panels::export_data::resolve_export_path(
                            &app.config.output_dir,
                            custom_name,
                            crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME,
                            "json",
                        ),
                    )
                } else {
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let cal_slug = app.config.calibrator_family.filename_slug();
                    let modes_slug = report_modes_slug(&app.completed_results);
                    (
                        app.config
                            .output_dir
                            .join(format!("{cal_slug}_results_{modes_slug}_{ts}.csv")),
                        app.config
                            .output_dir
                            .join(format!("{cal_slug}_results_{modes_slug}_{ts}.json")),
                    )
                };
                let _ = app.channels.cmd_tx.send(EngineCommand::ExportCsvJson {
                    results: app.completed_results.clone(),
                    csv_path,
                    json_path,
                    config: Some(app.config.clone()),
                });
            }

            if save_data_clicked {
                app.sync_config_from_forms();
                let out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
                let def_name = crate::panels::export_data::resolve_export_filename(
                    &app.results_export_filename,
                    crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME,
                    "json",
                );
                let fallback = out_dir.join(&def_name);
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                app.pending_dataset_dialog = Some(rx);
                std::thread::spawn(move || {
                    let out = pick_save_dataset_json(Some(&out_dir), &def_name);
                    let _ = tx.send((crate::app::DatasetDialogKind::Save, fallback, out));
                    ctx.request_repaint();
                });
            }

            if export_raw_clicked {
                app.sync_config_from_forms();
                let out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
                let def_name = crate::panels::export_data::resolve_export_filename(
                    &app.results_export_filename,
                    crate::panels::export_data::DEFAULT_CALIBRATION_EXPORT_NAME,
                    "raw.json",
                );
                let fallback = out_dir.join(&def_name);
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                app.pending_dataset_dialog = Some(rx);
                std::thread::spawn(move || {
                    let out = pick_save_dataset_json(Some(&out_dir), &def_name);
                    let _ = tx.send((crate::app::DatasetDialogKind::ExportRaw, fallback, out));
                    ctx.request_repaint();
                });
            }

            if let Some(sel_pt) = suncal_run_pt {
                app.trigger_host_suncal_for_point(&sel_pt);
            }
            if let Some(pdf_p) = open_suncal_pdf {
                Cal5700App::open_file_with_os_default(&pdf_p);
            }

            // Table Display & Session Toolbar (Units, Verdict Legend, Load/Import Data, Clear All)
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                let unit_toggle_lbl = if app.results_show_abs_units {
                    "Table Units: SI"
                } else {
                    "Table Units: ppm"
                };
                if ui
                    .selectable_label(app.results_show_abs_units, unit_toggle_lbl)
                    .on_hover_text(
                        "Toggle all deviation, uncertainty, and specification columns between relative (ppm / %) and function-aware absolute SI units (V, A, Ω, etc.)",
                    )
                    .clicked()
                {
                    app.results_show_abs_units = !app.results_show_abs_units;
                    app.config.report_show_abs_units = app.results_show_abs_units;
                }

                if ui
                    .selectable_label(app.show_verdict_legend, "? Verdict Legend")
                    .on_hover_text(
                        "Show or hide definitions for PASS, PASS*, INDET, FAIL*, FAIL, and N/T conformance verdicts",
                    )
                    .clicked()
                {
                    app.show_verdict_legend = !app.show_verdict_legend;
                }

                ui.separator();

                // Load Data... + Append data?
                if ui
                    .add_enabled(
                        !is_running && !dialog_busy,
                        egui::Button::new(RichText::new("Load Data...").strong()),
                    )
                    .on_hover_text(
                        "Open a saved Pandora .json calibration dataset for inspection, plotting, or certificate export",
                    )
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
                    let fallback = out_dir.join("pandora_results.json");
                    let (tx, rx) = std::sync::mpsc::channel();
                    let ctx = ui.ctx().clone();
                    app.pending_dataset_dialog = Some(rx);
                    std::thread::spawn(move || {
                        let out = pick_open_dataset_json(Some(&out_dir));
                        let _ = tx.send((crate::app::DatasetDialogKind::Load, fallback, out));
                        ctx.request_repaint();
                    });
                }
                ui.checkbox(&mut app.append_loaded_results, "Append")
                    .on_hover_text(
                        "When checked, 'Load Data...' and 'Import RAW data' append loaded points to existing results instead of replacing them",
                    );

                if ui
                    .add_enabled(
                        !is_running && !dialog_busy,
                        egui::Button::new(RichText::new("Import RAW data").strong()),
                    )
                    .on_hover_text(
                        "Import a Pandora .raw.json file containing all captured per-point raw samples and results",
                    )
                    .clicked()
                {
                    app.sync_config_from_forms();
                    let out_dir = pandora_transport::resolve_app_path(&app.config.output_dir);
                    let fallback = out_dir.join("pandora_raw.raw.json");
                    let (tx, rx) = std::sync::mpsc::channel();
                    let ctx = ui.ctx().clone();
                    app.pending_dataset_dialog = Some(rx);
                    std::thread::spawn(move || {
                        let out = pick_open_dataset_json(Some(&out_dir));
                        let _ = tx.send((crate::app::DatasetDialogKind::ImportRaw, fallback, out));
                        ctx.request_repaint();
                    });
                }

                ui.separator();

                // Explicit Clear All Data Results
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
            });

            // Optional compact Verdict Legend (ILAC-G8 / ASME B89.7.3.1 context)
            if app.show_verdict_legend {
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.label(
                                RichText::new("Verdict Legend (ILAC-G8 / ASME B89.7.3.1):")
                                    .strong()
                                    .size(12.0)
                                    .color(pal.text_primary),
                            );
                            for code in ["PASS", "PASS*", "INDET", "FAIL*", "FAIL", "N/T"] {
                                let short_desc = match code {
                                    "PASS" => "Within guardband",
                                    "PASS*" => "In limit, U overlaps",
                                    "INDET" => "Low TUR",
                                    "FAIL*" => "Out of limit, U touches",
                                    "FAIL" => "Beyond guardband",
                                    _ => "Skipped / faulted",
                                };
                                ui.label(
                                    RichText::new(format!(
                                        "{} = {}",
                                        verdict_accessible_label(code),
                                        short_desc
                                    ))
                                    .size(11.8)
                                    .color(pal.text_secondary),
                                )
                                .on_hover_text(verdict_description(code));
                            }
                        });
                    });
                ui.add_space(6.0);
            }

            if let Some((ref src_label, ref diffs)) = app.imported_config_diff.clone() {
                let mut dismiss_diff = false;
                let mut restore_prev = false;
                Frame::NONE
                    .fill(if pal.is_dark {
                        Color32::from_rgb(35, 30, 18)
                    } else {
                        Color32::from_rgb(255, 251, 235)
                    })
                    .stroke(Stroke::new(1.2_f32, pal.weak))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            draw_pill(ui, "IMPORTED STATE", Color32::WHITE, pal.weak);
                            let summary = if diffs.is_empty() {
                                format!(
                                    "Loaded capture state from {src_label} — all settings & instrument configs match current app controls."
                                )
                            } else {
                                format!(
                                    "Loaded capture state from {src_label} into temporary app memory ({} setting/instrument difference(s) vs previous controls — PDF reports will match captured data):",
                                    diffs.len()
                                )
                            };
                            ui.label(RichText::new(summary).strong().size(12.5));
                            if app.pre_import_config_backup.is_some()
                                && ui.button("Restore Previous App Config").clicked()
                            {
                                restore_prev = true;
                            }
                            if ui.button("Keep Imported State (Dismiss)").clicked() {
                                dismiss_diff = true;
                            }
                        });
                        if !diffs.is_empty() {
                            ui.add_space(4.0);
                            egui::Grid::new("imported_config_diff_grid")
                                .striped(true)
                                .min_col_width(120.0)
                                .show(ui, |ui| {
                                    ui.label(RichText::new("Setting / Parameter").strong().size(11.8));
                                    ui.label(RichText::new("Previous App Value").strong().size(11.8));
                                    ui.label(RichText::new("Imported Capture Value").strong().size(11.8));
                                    ui.end_row();
                                    for d in diffs {
                                        ui.label(RichText::new(&d.field).strong().size(11.8));
                                        ui.label(
                                            RichText::new(&d.previous_value)
                                                .size(11.8)
                                                .color(pal.text_secondary),
                                        );
                                        ui.label(
                                            RichText::new(&d.imported_value)
                                                .size(11.8)
                                                .color(pal.accent_fg())
                                                .strong(),
                                        );
                                        ui.end_row();
                                    }
                                });
                        }
                    });
                ui.add_space(6.0);
                if restore_prev {
                    app.restore_pre_import_config();
                } else if dismiss_diff {
                    app.imported_config_diff = None;
                }
            }

            ui.add_space(4.0);

            if app.completed_results.is_empty() {
                ui.add_space(16.0);
                ui.label(
                    RichText::new(
                        "No test points recorded yet. Start a run in 'Calibration Settings' or 'Test Points Editor', or click 'Load Data...' above to open a saved calibration dataset.",
                    )
                    .color(pal.text_muted),
                );
                return;
            }

            let mut filtered_indices: Vec<usize> = app
                .completed_results
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    let fn_ok = app.results_func_filter == "ALL"
                        || r.function.eq_ignore_ascii_case(&app.results_func_filter);
                    let gr_ok = app.results_grade_filter == 0
                        || (!r.is_skipped()
                            && stage_stats(r, as_returned).is_some_and(|st| {
                                let g = r.stage_grade_by_total_uncert(st);
                                match app.results_grade_filter {
                                    1 => g == SpecGrade::Good,
                                    2 => g == SpecGrade::Pass,
                                    3 => g == SpecGrade::Weak,
                                    _ => matches!(g, SpecGrade::Fail | SpecGrade::Bad),
                                }
                            }));
                    fn_ok && gr_ok
                })
                .map(|(i, _)| i)
                .collect();

            let visible_cols: Vec<usize> = (0..RESULTS_COL_HEADERS.len())
                .filter(|c| !app.novice_mode || !NOVICE_HIDDEN_RESULTS_COLS.contains(c))
                .collect();
            let visible_headers: Vec<&'static str> = visible_cols
                .iter()
                .map(|&c| RESULTS_COL_HEADERS[c])
                .collect();
            let grid_name = if app.novice_mode {
                "results_matrix_grid_novice"
            } else {
                RESULTS_GRID_NAME
            };

            // View-only column sort: only the order of this local row list changes. The
            // recorded results, their ids and every export keep procedure order, and the
            // grid follows rows by id, so selection stays on the same records.
            if let Some(sort) =
                Grid::stored_sort(ui, grid_name, visible_headers.len())
            {
                let orig_col = visible_cols.get(sort.column).copied().unwrap_or(0);
                let order = sort_permutation(filtered_indices.len(), Some(sort), |r| {
                    result_cell(
                        &app.completed_results[filtered_indices[r]],
                        as_returned,
                        orig_col,
                    )
                });
                filtered_indices = order.into_iter().map(|p| filtered_indices[p]).collect();
            }

            let mut deferred_open_pdf: Option<std::path::PathBuf> = None;
            let mut pending_ann_edits: Vec<(usize, String)> = Vec::new();
            let focused = app.focused_result_idx();

            // Row identity follows the record, so a merge that changes a row's completion time
            // (or any renumbering) keeps the row in the grid's selection.
            let fresh_keys;
            let keys: &[pandora_datavisualization::RecordKey] =
                if app.result_keys.len() == app.completed_results.len() {
                    &app.result_keys
                } else {
                    fresh_keys = crate::app::result_record_keys(&app.completed_results);
                    &fresh_keys
                };
            let ids: Vec<u64> = filtered_indices
                .iter()
                .map(|&idx| keys[idx].digest())
                .collect();
            let results_ref = &app.completed_results;
            let filt_ref = &filtered_indices;
            let vis_ref = &visible_cols;

            let mut grid = Grid::new(
                ui,
                grid_name,
                &visible_headers,
                ids,
                |r, view_c| {
                    let orig_idx = filt_ref[r];
                    let res = &results_ref[orig_idx];
                    let orig_c = vis_ref.get(view_c).copied().unwrap_or(0);
                    result_cell(res, as_returned, orig_c)
                },
            );

            if let Some(target) = app.scroll_to_result.take() {
                if let Some(view_row) = filtered_indices.iter().position(|&v| v == target) {
                    grid.state.scroll_target = Some(view_row);
                }
            }
            grid.state.active_record=focused.and_then(|idx| filtered_indices.iter().position(|&v|v==idx));
            grid.toolbar(ui);

            let tbl_salt = if app.novice_mode {
                "results_matrix_tbl_novice"
            } else {
                "results_matrix_tbl"
            };
            let full_results_h = (filtered_indices.len() as f32 * 26.0 + 64.0).max(200.0);
            let scroll_out = crate::theme::show_bidirectional_table(
                ui,
                "results_matrix_hscroll",
                46.0,
                50.0,
                Some(full_results_h),
                |ui, tbl_max_h| {
                    let mut table = TableBuilder::new(ui)
                        .id_salt(tbl_salt)
                        .striped(true)
                        .resizable(true)
                        .vscroll(false)
                        .min_scrolled_height(50.0)
                        .max_scroll_height(tbl_max_h.max(full_results_h))
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center));

                    for &orig_c in &visible_cols {
                        table = match orig_c {
                            0 => table.column(Column::initial(42.0)),
                            1 => table.column(Column::initial(92.0)),
                            2 => table.column(Column::initial(102.0)),
                            3 => table.column(Column::initial(126.0)),
                            4 => table.column(Column::initial(84.0)),
                            5 => table.column(Column::initial(96.0)),
                            6 => table.column(Column::initial(126.0)),
                            7 => table.column(Column::initial(96.0)),
                            8 => table.column(Column::initial(94.0)),
                            9 => table.column(Column::initial(92.0)),
                            10 => table.column(Column::initial(66.0)),
                            11 => table.column(Column::initial(104.0)),
                            12 => table.column(Column::initial(60.0)),
                            13 => table.column(Column::initial(66.0)),
                            14 => table.column(Column::initial(60.0)),
                            15 => table.column(Column::initial(76.0)),
                            16 => table.column(Column::initial(70.0)),
                            // 17: Flags / Notes — allow resizing narrower than text width with clipping/truncation.
                            17 => table.column(Column::initial(220.0).at_least(40.0).clip(true)),
                            _ => table.column(Column::initial(180.0)),
                        };
                    }

                    if let Some(target) = grid.scroll_target() {
                        table = table.scroll_to_row(target, None);
                    }

                    table
                        .header(26.0, |mut header| {
                            for (view_c, &orig_c) in visible_cols.iter().enumerate() {
                                let title = format!(
                                    "{}{}",
                                    RESULTS_COL_HEADERS[orig_c],
                                    grid.sort_marker(view_c)
                                );
                                let tip = RESULTS_COL_TIPS[orig_c];
                                let resp = grid.column(&mut header, true, |ui| {
                                    ui.label(RichText::new(title).strong().color(pal.text_secondary))
                                        .on_hover_text(tip);
                                });
                                #[cfg(test)]
                                ui_record_test_header(&resp, view_c);
                                grid.sort_header(&resp, view_c);
                            }
                        })
                        .body(|body| {
                            body.rows(25.0, filt_ref.len(), |mut row| {
                                let r = row.index();
                                let orig_idx = filt_ref[r];
                                let res = &results_ref[orig_idx];
                                let stats = stage_stats(res, as_returned);
                                let is_focused = focused == Some(orig_idx);
                                row.set_selected(grid.selected_row(r) || grid.is_all_selected());
                                let measured_stats = if res.is_skipped() { None } else { stats };

                                for (view_c, &orig_c) in visible_cols.iter().enumerate() {
                                    match orig_c {
                                        0 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let idx_lbl = format!("{}", res.index + 1);
                                                if is_focused {
                                                    draw_pill(ui, &idx_lbl, Color32::WHITE, pal.accent);
                                                } else {
                                                    ui.label(
                                                        RichText::new(&idx_lbl)
                                                            .size(12.0)
                                                            .color(pal.text_secondary),
                                                    );
                                                }
                                                if let Some(detail) = res.superseded_detail() {
                                                    ui.label(
                                                        RichText::new(format!(
                                                            "R\u{d7}{}",
                                                            res.superseded_post.len()
                                                        ))
                                                        .size(12.0)
                                                        .color(pal.weak),
                                                    )
                                                    .on_hover_text(detail);
                                                }
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        1 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                ui.label(RichText::new(res.human_function_name()));
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        2 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                ui.label(RichText::new(res.clean_test_point(false)));
                                            });
                                            #[cfg(test)]
                                            ui_record_test_cell(&resp, r);
                                            grid.cell(&resp, r, view_c);
                                        }
                                        3 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let uut_str = measured_stats
                                                    .map(|s| format_cal_and_std_for_row(res, s).0)
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(uut_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        4 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                ui.label(
                                                    RichText::new(res.human_cal_range(false))
                                                        .monospace(),
                                                );
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        5 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                ui.label(
                                                    RichText::new(res.human_dmm_range(false))
                                                        .monospace(),
                                                );
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        6 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let std_str = measured_stats
                                                    .map(|s| format_cal_and_std_for_row(res, s).1)
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(std_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        7 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let err_str = measured_stats
                                                    .map(|s| {
                                                        if app.results_show_abs_units {
                                                            res.format_error_abs_unit(s, false)
                                                        } else {
                                                            res.format_error_with_unit(s, false)
                                                        }
                                                    })
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(err_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        8 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let dmm_u_str = measured_stats
                                                    .map(|s| {
                                                        if app.results_show_abs_units {
                                                            res.format_dmm_unc_abs_unit(s, false)
                                                        } else {
                                                            res.format_dmm_unc_with_unit(s, false)
                                                        }
                                                    })
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(dmm_u_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        9 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let st = stats.unwrap_or(&res.pre_stats);
                                                let spec_str = if app.results_show_abs_units {
                                                    res.format_uut_spec_abs_unit(st, false)
                                                } else {
                                                    res.format_uut_spec_with_unit(st, false)
                                                };
                                                ui.label(RichText::new(spec_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        10 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let pct_tot_str = measured_stats
                                                    .map(|s| {
                                                        format!(
                                                            "{:+.1}%",
                                                            res.stage_pct_of_total_uncert(s)
                                                        )
                                                    })
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(pct_tot_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        11 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let tot_u_str = measured_stats
                                                    .map(|s| {
                                                        if app.results_show_abs_units {
                                                            res.format_total_unc_abs_unit(s, false)
                                                        } else {
                                                            res.format_total_unc_with_unit(s, false)
                                                        }
                                                    })
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(tot_u_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        12 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let tur_str = measured_stats
                                                    .and_then(|s| res.stage_tur(s))
                                                    .map(|t| format!("{t:.2}:1"))
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(tur_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        13 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let temp_str = res
                                                    .env_temp_c
                                                    .map(|v| format!("{v:.2}"))
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(temp_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        14 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let rh_str = res
                                                    .env_rh_pct
                                                    .map(|v| format!("{v:.1}"))
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(rh_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        15 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let press_str = res
                                                    .env_pressure_hpa
                                                    .map(|v| format!("{v:.1}"))
                                                    .unwrap_or_else(|| "—".to_string());
                                                ui.label(RichText::new(press_str).monospace());
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        16 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let (v_lbl, v_fg, v_bg) = if res.is_skipped() {
                                                    let verdict =
                                                        pandora_core::ConformanceVerdict::NotTested;
                                                    (
                                                        verdict.short_label(),
                                                        Color32::WHITE,
                                                        verdict_color(verdict, pal),
                                                    )
                                                } else {
                                                    match stats {
                                                        Some(s) => {
                                                            let verdict = res.stage_verdict(s);
                                                            (
                                                                verdict.short_label(),
                                                                Color32::WHITE,
                                                                verdict_color(verdict, pal),
                                                            )
                                                        }
                                                        None => (
                                                            "NO DATA",
                                                            pal.text_primary,
                                                            pal.card_alt_bg,
                                                        ),
                                                    }
                                                };
                                                let v_tip = verdict_description(v_lbl);
                                                let acc_lbl = verdict_accessible_label(v_lbl);
                                                let pill_resp = if app.monochrome_verdicts {
                                                    draw_outlined_pill(
                                                        ui,
                                                        acc_lbl,
                                                        pal.text_primary,
                                                        pal.card_bg,
                                                        pal.text_secondary,
                                                    )
                                                } else {
                                                    draw_pill(ui, acc_lbl, v_fg, v_bg)
                                                };
                                                pill_resp.on_hover_text(v_tip);
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        17 => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                ui.horizontal(|ui| {
                                                    if let Some((yaml_p, pdf_p)) = app
                                                        .suncal_reports
                                                        .get(&(res.index, as_returned))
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
                                                                    res.index + 1,
                                                                    pdf_p.display(),
                                                                    yaml_p.display()
                                                                ))
                                                                .clicked()
                                                        {
                                                            deferred_open_pdf = Some(pdf_p.clone());
                                                        }
                                                    }
                                                    if res.is_skipped() {
                                                        let text =
                                                            format_row_flags_text(res, None, None);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(&text)
                                                                    .size(12.0)
                                                                    .color(pal.text_secondary),
                                                            )
                                                            .truncate(),
                                                        )
                                                        .on_hover_text(&text);
                                                        return;
                                                    }
                                                    let Some(st) = stats else {
                                                        let text = "No As-Returned reading";
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(text)
                                                                    .size(12.0)
                                                                    .color(pal.text_secondary),
                                                            )
                                                            .truncate(),
                                                        )
                                                        .on_hover_text(text);
                                                        return;
                                                    };
                                                    let tur = res.stage_tur(st);
                                                    let text =
                                                        format_row_flags_text(res, Some(st), tur);
                                                    let color = if st.is_trending
                                                        || !st.outlier_indices.is_empty()
                                                    {
                                                        pal.weak
                                                    } else if text.starts_with("Simple acc.")
                                                        || !res.notes.is_empty()
                                                    {
                                                        pal.text_secondary
                                                    } else {
                                                        pal.text_muted
                                                    };
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(&text)
                                                                .size(12.0)
                                                                .color(color),
                                                        )
                                                        .truncate(),
                                                    )
                                                    .on_hover_text(&text);
                                                });
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                        _ => {
                                            let resp = grid.column(&mut row, false, |ui| {
                                                let edit_id =
                                                    egui::Id::new(("res_ann_edit", orig_idx));
                                                let is_editing =
                                                    ui.memory(|m| m.has_focus(edit_id));
                                                let mut buf = if is_editing {
                                                    ui.ctx()
                                                        .data(|d| d.get_temp::<String>(edit_id))
                                                        .unwrap_or_else(|| {
                                                            res.annotation
                                                                .clone()
                                                                .unwrap_or_default()
                                                        })
                                                } else {
                                                    res.annotation.clone().unwrap_or_default()
                                                };
                                                let te = ui.add(
                                                    egui::TextEdit::singleline(&mut buf)
                                                        .id(edit_id)
                                                        .desired_width(f32::INFINITY)
                                                        .hint_text("Add note…"),
                                                );
                                                if te.has_focus() || te.changed() {
                                                    ui.ctx().data_mut(|d| {
                                                        d.insert_temp(edit_id, buf.clone())
                                                    });
                                                }
                                                if te.lost_focus()
                                                    || (te.has_focus()
                                                        && ui.input(|i| {
                                                            i.key_pressed(egui::Key::Enter)
                                                        }))
                                                {
                                                    pending_ann_edits.push((orig_idx, buf));
                                                    ui.ctx().data_mut(|d| {
                                                        d.remove::<String>(edit_id)
                                                    });
                                                }
                                            });
                                            grid.cell(&resp, r, view_c);
                                        }
                                    }
                                }
                            });
                        })
                });

            let newly_activated =
                crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
            #[cfg(test)]
            ui.ctx().data_mut(|d| {
                d.insert_temp(egui::Id::new("results-test-grid"), grid.state.clone())
            });
            let sel_rows = grid.selected_rows();
            let row_mode_active = grid.state.mode == Some(crate::grid::SelectionMode::Row);
            let all_selected = grid.is_all_selected();
            let grid_focused = grid.state.is_focused;
            drop(grid);

            for (orig_idx, raw_txt) in pending_ann_edits {
                if let Some(res) = app.completed_results.get_mut(orig_idx) {
                    let trimmed = raw_txt.trim();
                    res.annotation = (!trimmed.is_empty()).then(|| trimmed.to_string());
                }
            }

            if let Some(v_idx) = newly_activated {
                if let Some(&orig_idx) = filtered_indices.get(v_idx) {
                    app.pin_result(orig_idx);
                    app.result_selection_anchor = Some(orig_idx);
                }
            }
            if row_mode_active {
                app.selected_result_indices = sel_rows
                    .iter()
                    .filter_map(|&v| filtered_indices.get(v).copied())
                    .collect();
            } else if all_selected {
                app.selected_result_indices = filtered_indices.iter().copied().collect();
            } else if newly_activated.is_some() || grid_focused {
                app.selected_result_indices.clear();
            }

            if let Some(pdf_p) = deferred_open_pdf {
                Cal5700App::open_file_with_os_default(&pdf_p);
            }
        });
    }
}

#[cfg(test)]
fn ui_record_test_header(resp: &egui::Response, col: usize) {
    resp.ctx
        .data_mut(|d| d.insert_temp(egui::Id::new(("results-test-header", col)), resp.rect));
}

#[cfg(test)]
fn ui_record_test_cell(resp: &egui::Response, row: usize) {
    resp.ctx.data_mut(|d| {
        d.insert_temp(
            egui::Id::new(("results-test-point", row)),
            resp.interact_rect,
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_results_grid_columns() {
        assert_eq!(RESULTS_COL_HEADERS.len(), 19);
        assert_eq!(RESULTS_COL_TIPS.len(), 19);
        assert_eq!(RESULTS_COL_HEADERS[0], "#");
        assert_eq!(RESULTS_COL_HEADERS[1], "Function");
        assert_eq!(RESULTS_COL_HEADERS[2], "Applied Point");
        assert_eq!(RESULTS_COL_HEADERS[3], "Calibrator Output");
        assert_eq!(RESULTS_COL_HEADERS[4], "Calibrator Range");
        assert_eq!(RESULTS_COL_HEADERS[5], "Reference Range");
        assert_eq!(RESULTS_COL_HEADERS[6], "Standard Reading");
        assert_eq!(RESULTS_COL_HEADERS[7], "Error");
        assert_eq!(RESULTS_COL_HEADERS[8], "Reference Uncertainty");
        assert_eq!(RESULTS_COL_HEADERS[9], "UUT Specification");
        assert_eq!(RESULTS_COL_HEADERS[10], "% Total");
        assert_eq!(RESULTS_COL_HEADERS[11], "Total Uncertainty");
        assert_eq!(RESULTS_COL_HEADERS[12], "TUR");
        assert_eq!(RESULTS_COL_HEADERS[13], "Temperature [°C]");
        assert_eq!(RESULTS_COL_HEADERS[14], "Humidity [%]");
        assert_eq!(RESULTS_COL_HEADERS[15], "Pressure [hPa]");
        assert_eq!(RESULTS_COL_HEADERS[16], "Verdict");
        assert_eq!(RESULTS_COL_HEADERS[17], "Flags / Notes");
        assert_eq!(RESULTS_COL_HEADERS[18], "Annotation");
    }

    #[test]
    fn test_func_filter_label() {
        assert_eq!(func_filter_label("DCV"), "DC Voltage");
        assert_eq!(func_filter_label("ACV"), "AC Voltage");
        assert_eq!(func_filter_label("OHM"), "Resistance (4W)");
        assert_eq!(func_filter_label("OHM2W"), "Resistance (2W)");
        assert_eq!(func_filter_label("DCI"), "DC Current");
        assert_eq!(func_filter_label("ACI"), "AC Current");
        assert_eq!(func_filter_label("UNKNOWN"), "All Functions");
    }

    #[test]
    fn test_verdict_colors() {
        let pal = Palette::for_mode(crate::theme::ThemeMode::Light);
        use pandora_core::ConformanceVerdict as V;
        assert_eq!(verdict_color(V::Pass, &pal), pal.good);
        assert_eq!(verdict_color(V::ConditionalPass, &pal), pal.pass);
        assert_eq!(verdict_color(V::IndeterminateLowTur, &pal), pal.weak);
        assert_eq!(verdict_color(V::ConditionalFail, &pal), pal.bad);
        assert_eq!(verdict_color(V::Fail, &pal), pal.bad);
        assert_eq!(verdict_color(V::NotTested, &pal), pal.text_muted);
    }

    #[test]
    fn skipped_point_result_cells_have_no_readings_deviations_or_grades() {
        let r = pandora_core::RangePointResult {
            index: 13,
            completed_at: chrono::Utc::now(),
            phase: pandora_core::CalibrationPhase::PerformanceVerification,
            function: "DCV".to_string(),
            range_token: "DC1000V".to_string(),
            point_label: "1000 V".to_string(),
            nominal_setpoint: Some(1000.0),
            nominal: 0.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            spec_ppm: 10.0,
            ref_uncert_ppm: None,
            tur: None,
            pre_stats: pandora_core::SampleBurstStats::compute_with_discard(
                1000.0,
                Vec::new(),
                0,
                None,
            ),
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Weak,
            post_grade: None,
            pct_of_spec_pre: 0.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: "Protocol table (skipped)".to_string(),
            skipped_reason: Some("HV >100 V safety lock is active".to_string()),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: None,
            run_id: None,
            attempt: None,
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            point_id: String::new(),
            readback_at: None,
            failed_attempts: Vec::new(),
            env_age_secs: None,
            capture_context: None,
            disciplined_audit: None,
            zero_null_offset: None,
        };

        assert_eq!(result_cell(&r, false, 3).display, "—"); // Calibrator Output
        assert_eq!(result_cell(&r, false, 6).display, "—"); // Standard Reading
        assert_eq!(result_cell(&r, false, 7).display, "—"); // Error
        assert_eq!(result_cell(&r, false, 8).display, "—"); // DMM Uncert
        assert_eq!(result_cell(&r, false, 10).display, "—"); // % Total
        assert_eq!(result_cell(&r, false, 11).display, "—"); // Total Uncert
        assert_eq!(result_cell(&r, false, 12).display, "—"); // TUR
        assert_eq!(result_cell(&r, false, 16).display, "SKIP"); // Verdict
        assert!(result_cell(&r, false, 17)
            .display
            .contains("HV >100 V safety lock is active"));
    }

    #[test]
    fn verdict_accessible_labels_and_descriptions_are_unambiguous() {
        for code in ["PASS", "PASS*", "INDET", "FAIL*", "FAIL", "N/T", "NO DATA"] {
            let acc = verdict_accessible_label(code);
            assert!(acc.contains(code), "{acc} should include {code}");
            assert!(
                acc.len() > code.len(),
                "{acc} should carry a non-color symbol prefix"
            );
            let desc = verdict_description(code);
            assert!(!desc.is_empty());
        }
    }

    #[test]
    fn calibrator_filename_slugs_never_leak_5700_for_other_models() {
        assert_eq!(
            pandora_core::CalibratorFamily::Datron4708.filename_slug(),
            "datron4708"
        );
        assert_eq!(
            pandora_core::CalibratorFamily::Datron4808.filename_slug(),
            "datron4808"
        );
        assert_eq!(
            pandora_core::CalibratorFamily::Datron4200A.filename_slug(),
            "datron4200a"
        );
        assert_eq!(
            pandora_core::CalibratorFamily::Fluke5440B.filename_slug(),
            "fluke5440b"
        );
        assert_eq!(
            pandora_core::CalibratorFamily::Fluke5450A.filename_slug(),
            "fluke5450a"
        );
        assert_eq!(
            pandora_core::CalibratorFamily::Fluke5720A.filename_slug(),
            "fluke5720a"
        );
    }
}
