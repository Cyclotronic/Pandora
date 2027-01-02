//! Calibrator Service Diagnostics (`CAL_CHK`, `*TST?`, Historical Drift Trends, Fault Queue)
//! and Automated DAC Linearity / AC Flatness Sweep Panels (`57xxCal` & `DatronCal`).

use crate::app::EndpointFormState;
use crate::theme::{card_frame, draw_pill, Palette};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, HLine, Line, LineStyle, MarkerShape, Points};
use pandora_core::{
    append_cal_shifts_csv, append_calcheck_csv, build_calcheck_execution_from_text,
    compute_best_fit_inl_ppm_fs, export_linearity_records, load_calcheck_csv, model_display_str,
    parse_fluke_cal_report, protocol::Meter5790AInputChoice, truncate_to_source_digits,
    CalCheckHistoryRow, CalCheckSummary, EngineChannels, EngineCommand, FlukeCalReportKind,
    LinearityAuxMeter, LinearityPointRecord, LinearityPreAcal, LinearityRefMeter,
    LinearitySweepConfig, ParsedFlukeCalReport, RangePointResult, RunConfiguration,
};
use pandora_datavisualization::{row_key, separate_repeated_keys, RecordKey, RowLink};
use pandora_instruments::{
    format_3458a_range_label, format_5790a_range_label, CalFunction, CalibratorLiveState,
    Fluke5790ALiveState, Meter3458ALiveState, FLUKE_5790A_RANGE_LABELS,
};
use pandora_reporting::{write_calcheck_pdf_report, write_linearity_pdf_report};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn open_file_in_os(path: &Path) {
    crate::app::Cal5700App::open_file_with_os_default(path);
}

/// Functional group used to split CalCheck / Calibration Shift trend charts into per-function plots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CalShiftFunctionGroup {
    Ref,
    Dcv,
    Dci,
    Acv,
    Aci,
    Ohm,
    Wbv,
    Other,
}

impl CalShiftFunctionGroup {
    pub const ALL: [Self; 8] = [
        Self::Ref,
        Self::Dcv,
        Self::Dci,
        Self::Acv,
        Self::Aci,
        Self::Ohm,
        Self::Wbv,
        Self::Other,
    ];

    pub const fn short_code(self) -> &'static str {
        match self {
            Self::Ref => "REF",
            Self::Dcv => "DCV",
            Self::Dci => "DCI",
            Self::Acv => "ACV",
            Self::Aci => "ACI",
            Self::Ohm => "OHM",
            Self::Wbv => "WBV",
            Self::Other => "OTHER",
        }
    }

    pub const fn title(self) -> &'static str {
        match self {
            Self::Ref => "REF — Internal Reference Shifts",
            Self::Dcv => "DCV — DC Voltage Shifts",
            Self::Dci => "DCI — DC Current Shifts",
            Self::Acv => "ACV — AC Voltage Shifts",
            Self::Aci => "ACI — AC Current Shifts",
            Self::Ohm => "OHM — Resistance Shifts",
            Self::Wbv => "WBV — Wideband AC Voltage Shifts",
            Self::Other => "Other Constant / Range Shifts",
        }
    }

    pub const fn plot_id(self) -> &'static str {
        match self {
            Self::Ref => "service_calcheck_drift_plot_ref",
            Self::Dcv => "service_calcheck_drift_plot_dcv",
            Self::Dci => "service_calcheck_drift_plot_dci",
            Self::Acv => "service_calcheck_drift_plot_acv",
            Self::Aci => "service_calcheck_drift_plot_aci",
            Self::Ohm => "service_calcheck_drift_plot_ohm",
            Self::Wbv => "service_calcheck_drift_plot_wbv",
            Self::Other => "service_calcheck_drift_plot_other",
        }
    }

    /// Strips the redundant leading function prefix (`"DCV "`, `"OHM "`, etc.) for compact X-axis labels.
    pub fn strip_prefix(self, label: &str) -> &str {
        let trimmed = label.trim();
        let prefix = match self {
            Self::Ref => "REF_",
            Self::Dcv => "DCV ",
            Self::Dci => "DCI ",
            Self::Acv => "ACV ",
            Self::Aci => "ACI ",
            Self::Ohm => "OHM ",
            Self::Wbv => "WBV ",
            Self::Other => return trimmed,
        };
        trimmed.strip_prefix(prefix).unwrap_or(trimmed)
    }
}

/// Classifies a CalCheck / Calibration Shift constant or range token into its functional chart group.
pub fn classify_calcheck_function(constant_or_range: &str) -> CalShiftFunctionGroup {
    let up = constant_or_range.trim().to_ascii_uppercase();
    if up.is_empty() {
        return CalShiftFunctionGroup::Other;
    }
    if up.starts_with("REF") {
        return CalShiftFunctionGroup::Ref;
    }
    if up.starts_with("WBV")
        || up.starts_with("WB ")
        || up.starts_with("WB_")
        || up.contains("WIDEBAND")
    {
        return CalShiftFunctionGroup::Wbv;
    }
    if up.starts_with("DCV") {
        return CalShiftFunctionGroup::Dcv;
    }
    if up.starts_with("DCI") {
        return CalShiftFunctionGroup::Dci;
    }
    if up.starts_with("ACV") {
        return CalShiftFunctionGroup::Acv;
    }
    if up.starts_with("ACI") {
        return CalShiftFunctionGroup::Aci;
    }
    if up.starts_with("OHM") || up.contains('Ω') {
        return CalShiftFunctionGroup::Ohm;
    }
    if up.starts_with("DC") {
        if up.ends_with('A') {
            return CalShiftFunctionGroup::Dci;
        }
        if up.ends_with('V') {
            return CalShiftFunctionGroup::Dcv;
        }
    }
    if up.starts_with("AC") {
        if up.ends_with('A') {
            return CalShiftFunctionGroup::Aci;
        }
        if up.ends_with('V') {
            return CalShiftFunctionGroup::Acv;
        }
    }
    CalShiftFunctionGroup::Other
}

/// Self-contained UI panel for internal `CAL_CHK` (`CalCheck`), `CAL_RPT? CAL` (Calibration Shifts),
/// `*TST?` self-diagnostics, drift visualization split by function, PDF export, and Fault Queue inspection.
#[derive(Debug, Clone)]
pub struct ServiceFunctionsPanel {
    pub active_report_kind: FlukeCalReportKind,
    pub last_calcheck: Option<CalCheckSummary>,
    pub last_parsed_check: Option<ParsedFlukeCalReport>,
    pub history_rows: Vec<CalCheckHistoryRow>,
    pub history_csv_path: Option<PathBuf>,
    pub last_cal_report: Option<CalCheckSummary>,
    pub last_parsed_cal: Option<ParsedFlukeCalReport>,
    pub cal_history_rows: Vec<CalCheckHistoryRow>,
    pub cal_history_csv_path: Option<PathBuf>,
    pub plot_pct_of_spec: bool,
    pub show_tolerance_gauges: bool,
    pub last_self_test: Option<(i32, Vec<(u16, String)>)>,
    pub fault_queue_log: Vec<(String, u16, String)>,
    pub constant_filter: String,
    pub attach_verification_results: bool,
    pub status_banner: Option<(bool, String, Option<PathBuf>)>,
    pub last_5790_self_test: Option<pandora_instruments::Fluke5790ASelfTestResult>,
    pub last_5790_cal_report: Option<pandora_instruments::Fluke5790ACalReport>,
    pub last_5790_dc_zero: Option<pandora_instruments::Fluke5790ADcZeroResult>,
    pub schedule_config: pandora_core::ServiceScheduleConfig,
    pub schedule_status: pandora_core::ServiceScheduleStatus,
}

impl Default for ServiceFunctionsPanel {
    fn default() -> Self {
        Self {
            active_report_kind: FlukeCalReportKind::CalCheck,
            last_calcheck: None,
            last_parsed_check: None,
            history_rows: Vec::new(),
            history_csv_path: None,
            last_cal_report: None,
            last_parsed_cal: None,
            cal_history_rows: Vec::new(),
            cal_history_csv_path: None,
            plot_pct_of_spec: false,
            show_tolerance_gauges: false,
            last_self_test: None,
            fault_queue_log: Vec::new(),
            constant_filter: String::new(),
            attach_verification_results: true,
            status_banner: None,
            last_5790_self_test: None,
            last_5790_cal_report: None,
            last_5790_dc_zero: None,
            schedule_config: pandora_core::ServiceScheduleConfig::default(),
            schedule_status: pandora_core::ServiceScheduleStatus::default(),
        }
    }
}

/// Filters out legacy corrupted CalCheck CSV rows (such as 7-digit serial numbers accidentally
/// parsed into `shift_ppm_or_val` in older CSV files) where `|shift| > 100_000.0` (#26).
pub(crate) fn sanitize_calcheck_history_rows(
    rows: Vec<CalCheckHistoryRow>,
) -> Vec<CalCheckHistoryRow> {
    rows.into_iter()
        .filter(|r| r.shift_ppm_or_val.is_finite() && r.shift_ppm_or_val.abs() <= 100_000.0)
        .collect()
}

impl ServiceFunctionsPanel {
    /// Updates live status from `EngineEvent::ServiceScheduleStatus`.
    pub fn on_service_schedule_status(&mut self, status: pandora_core::ServiceScheduleStatus) {
        self.schedule_status = status;
    }

    /// Renders the Auto-Scheduled `CAL_CHK` & Self-Diagnostics card (modeled on `Pandora-3458A`
    /// stability scheduling), strictly gated to active Fluke 57xx calibrators and/or Fluke 5790A/B voltmeters.
    fn show_auto_schedule_card(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &RunConfiguration,
        channels: &EngineChannels,
        is_busy: bool,
    ) {
        let has_57xx = config.calibrator_family.is_fluke();
        let has_5790 = config.meter_5790a_endpoint.is_some();
        if !has_57xx && !has_5790 {
            return;
        }
        if self.schedule_status.active {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }

        ui.add_space(8.0);
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let active = self.schedule_status.active;
            let in_progress = self.schedule_status.cycle_in_progress;

            // Header & live status pills
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Auto-Scheduled CAL_CHK & Self-Diagnostics")
                        .size(15.0)
                        .strong(),
                );
                if in_progress {
                    draw_pill(ui, "CYCLE RUNNING", Color32::WHITE, pal.accent);
                } else if active {
                    draw_pill(ui, "SCHEDULE ACTIVE", Color32::WHITE, pal.good);
                } else {
                    draw_pill(ui, "IDLE", pal.text_secondary, pal.card_alt_bg);
                }
                if self.schedule_status.cycles_completed > 0 {
                    draw_pill(
                        ui,
                        &format!("Cycles: {}", self.schedule_status.cycles_completed),
                        pal.accent_fg(),
                        pal.accent_soft_bg,
                    );
                }
                if let Some(passed) = self.schedule_status.last_cycle_passed {
                    draw_pill(
                        ui,
                        if passed { "Last: PASS" } else { "Last: FAULT" },
                        Color32::WHITE,
                        if passed { pal.good } else { pal.hv_danger },
                    );
                }
                if active {
                    if let Some(next_due) = self.schedule_status.next_due_utc {
                        let rem = (next_due - Utc::now()).num_seconds().max(0);
                        let h = rem / 3600;
                        let m = (rem % 3600) / 60;
                        let s = rem % 60;
                        draw_pill(
                            ui,
                            &format!("Next run in {h:02}:{m:02}:{s:02}"),
                            pal.text_primary,
                            pal.card_alt_bg,
                        );
                    }
                }
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Periodically runs selected non-invasive STBY checks and archives results to CAL_CHK / service_schedule_history.csv.",
                )
                .size(12.0)
                .color(pal.text_secondary),
            );
            ui.add_space(6.0);

            // Task selection (strictly gated by active IAL instrument presence)
            let mut schedule_changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Scheduled Tasks:").strong());
                if has_57xx {
                    let cal_lbl = config.calibrator_family.short_label();
                    if ui
                        .checkbox(
                            &mut self.schedule_config.run_57xx_cal_chk,
                            format!("{cal_lbl} CAL_CHK"),
                        )
                        .on_hover_text(
                            "Run internal CAL_CHK in STBY and append shift history CSV on each scheduled cycle",
                        )
                        .changed()
                    {
                        schedule_changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.schedule_config.run_57xx_diag,
                            format!("{cal_lbl} Full Diagnostics (*TST? + DIAG)"),
                        )
                        .on_hover_text(
                            "Run digital *TST? and analog DIAG (DIAGFLT CONT) in STBY on each scheduled cycle",
                        )
                        .changed()
                    {
                        schedule_changed = true;
                    }
                }
                if has_5790 {
                    let m5790_lbl = config.fluke_5790_model.display_name();
                    if ui
                        .checkbox(
                            &mut self.schedule_config.run_5790a_self_test,
                            format!("{m5790_lbl} Self-Test (*TST?)"),
                        )
                        .on_hover_text("Run *TST? and drain ERR? on Fluke 5790A/5790B")
                        .changed()
                    {
                        schedule_changed = true;
                    }
                    if ui
                        .checkbox(
                            &mut self.schedule_config.run_5790a_full_diag,
                            format!("{m5790_lbl} Full Diagnostics (DIAG ALL)"),
                        )
                        .on_hover_text(
                            "Run *TST? + DIAGFLT CONT + DIAG ALL on Fluke 5790A/5790B (subsumes standalone *TST?)",
                        )
                        .changed()
                    {
                        schedule_changed = true;
                    }
                }
            });

            ui.add_space(4.0);
            // Interval presets & custom DragValue (matching Pandora-3458A stability scheduling)
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Interval:").strong());
                for &(mins, lbl) in &[
                    (60u32, "1h"),
                    (240, "4h"),
                    (360, "6h"),
                    (720, "12h"),
                    (1440, "24h"),
                    (10080, "7d"),
                ] {
                    let is_sel = self.schedule_config.interval_minutes == mins;
                    if ui.selectable_label(is_sel, lbl).clicked()
                        && self.schedule_config.interval_minutes != mins
                    {
                        self.schedule_config.interval_minutes = mins;
                        schedule_changed = true;
                    }
                }
                if ui
                    .add(
                        egui::DragValue::new(&mut self.schedule_config.interval_minutes)
                            .range(1..=43_200)
                            .suffix(" min"),
                    )
                    .changed()
                {
                    schedule_changed = true;
                }

                if self.schedule_config.all_selected_are_simulated(config) {
                    ui.separator();
                    ui.label("Sim Tick:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.schedule_config.sim_accelerated_secs)
                                .range(0..=3600)
                                .suffix(" s"),
                        )
                        .on_hover_text(
                            "Accelerated wall-clock cycle interval when all selected targets are Simulated (0 = use real minutes interval)",
                        )
                        .changed()
                    {
                        schedule_changed = true;
                    }
                }

                ui.separator();
                ui.checkbox(
                    &mut self.schedule_config.run_immediately,
                    "Run immediately on Start",
                );
            });

            if schedule_changed && active {
                let _ = channels.cmd_tx.send(EngineCommand::UpdateServiceSchedule {
                    schedule: self.schedule_config.clone(),
                });
            }

            ui.add_space(6.0);
            let can_run = self.schedule_config.any_effective_task_for(config);
            ui.horizontal_wrapped(|ui| {
                let start_btn = egui::Button::new(
                    RichText::new("Start Schedule")
                        .size(13.2)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.good)
                .min_size(egui::vec2(140.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!active && !is_busy && can_run, start_btn)
                    .on_disabled_hover_text(if active {
                        "Auto-schedule is already running"
                    } else if !can_run {
                        "Select at least one applicable task above"
                    } else {
                        "Wait for the active operation to complete"
                    })
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::StartServiceSchedule {
                        config: config.clone(),
                        schedule: self.schedule_config.clone(),
                    });
                }

                let stop_btn = egui::Button::new(
                    RichText::new("Stop Schedule")
                        .size(13.2)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.hv_danger)
                .min_size(egui::vec2(135.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add_enabled(active, stop_btn).clicked() {
                    let _ = channels.cmd_tx.send(EngineCommand::StopServiceSchedule);
                }

                let now_btn = egui::Button::new(
                    RichText::new("Run Cycle Now").size(13.0).strong(),
                )
                .min_size(egui::vec2(135.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy && !in_progress && can_run, now_btn)
                    .on_hover_text(
                        "Execute one scheduled diagnostic cycle immediately without waiting for the next timer tick",
                    )
                    .clicked()
                {
                    let _ = channels
                        .cmd_tx
                        .send(EngineCommand::TriggerServiceScheduleNow {
                            config: config.clone(),
                            schedule: self.schedule_config.clone(),
                        });
                }

                if let Some(ref csv_path) = self.schedule_status.history_csv_path {
                    if ui
                        .button("Open Schedule CSV")
                        .on_hover_text(csv_path.display().to_string())
                        .clicked()
                    {
                        open_file_in_os(csv_path);
                    }
                }
            });

            if !self.schedule_status.status_text.is_empty() {
                ui.add_space(4.0);
                ui.label(
                    RichText::new(&self.schedule_status.status_text)
                        .size(12.0)
                        .color(pal.text_secondary),
                );
            }

            if !self.schedule_status.recent_cycles.is_empty() {
                ui.add_space(6.0);
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "Scheduled Run History ({} cycle(s))",
                        self.schedule_status.recent_cycles.len()
                    ))
                    .strong(),
                )
                .id_salt("svc_auto_schedule_history")
                .default_open(false)
                .show(ui, |ui| {
                    for rec in self.schedule_status.recent_cycles.iter().rev().take(15) {
                        let col = if rec.passed { pal.good } else { pal.hv_danger };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "#{} [{}] {}",
                                    rec.cycle_number,
                                    rec.completed_at_utc.format("%Y-%m-%d %H:%M:%S UTC"),
                                    if rec.passed { "PASS" } else { "FAULT" }
                                ))
                                .monospace()
                                .size(11.8)
                                .strong()
                                .color(col),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{} ({:.1}s) — {}",
                                    rec.tasks_run.join(" + "),
                                    rec.elapsed_secs,
                                    rec.summary
                                ))
                                .size(11.8)
                                .color(pal.text_primary),
                            );
                        });
                    }
                });
            }
        });
    }

    /// Ingests an `EngineEvent::CalCheckCompleted` event (`CAL_CHK`, `CAL_RPT? CHECK`, or `CAL_RPT? CAL`)
    /// and refreshes the corresponding CSV drift history and structured parsed report.
    pub fn on_calcheck_completed(&mut self, mut summary: CalCheckSummary, output_dir: &Path) {
        summary
            .shifts
            .retain(|s| s.shift_ppm_or_val.is_finite() && s.shift_ppm_or_val.abs() <= 100_000.0);
        let ts = summary.captured_at_utc.clone();
        for (code, expl) in &summary.faults {
            self.fault_queue_log.push((ts.clone(), *code, expl.clone()));
        }
        let parsed = if !summary.raw_report.trim().is_empty() {
            Some(parse_fluke_cal_report(&summary.raw_report))
        } else {
            None
        };
        let is_cal = summary.is_cal_report
            || parsed
                .as_ref()
                .is_some_and(|p| p.kind == FlukeCalReportKind::OutputCalibration)
            || summary
                .report_title
                .to_ascii_uppercase()
                .contains("CAL_RPT? CAL");
        summary.is_cal_report = is_cal;

        if is_cal {
            self.active_report_kind = FlukeCalReportKind::OutputCalibration;
            if let Some(ref csv_path) = summary.history_csv_path {
                if let Ok(rows) = load_calcheck_csv(csv_path) {
                    self.cal_history_rows = sanitize_calcheck_history_rows(rows);
                    self.cal_history_csv_path = Some(csv_path.clone());
                }
            } else {
                self.load_history_from_dir_for_kind(
                    output_dir,
                    Some(&summary.serial),
                    FlukeCalReportKind::OutputCalibration,
                );
            }
        } else {
            self.active_report_kind = FlukeCalReportKind::CalCheck;
            if let Some(ref csv_path) = summary.history_csv_path {
                if let Ok(rows) = load_calcheck_csv(csv_path) {
                    self.history_rows = sanitize_calcheck_history_rows(rows);
                    self.history_csv_path = Some(csv_path.clone());
                }
            } else {
                self.load_history_from_dir_for_kind(
                    output_dir,
                    Some(&summary.serial),
                    FlukeCalReportKind::CalCheck,
                );
            }
        }
        let real_faults = summary
            .faults
            .iter()
            .filter(|(c, e)| {
                pandora_instruments::classify_instrument_diagnostic(*c, e, None)
                    .severity
                    .is_fault()
            })
            .count();
        let info_notices = summary.faults.len().saturating_sub(real_faults);
        let ok = real_faults == 0;
        let label = if summary.report_title.trim().is_empty() {
            if is_cal {
                "CAL_RPT? CAL"
            } else {
                "CAL_CHK"
            }
        } else {
            summary.report_title.trim()
        };
        let info_suffix = if info_notices > 0 {
            format!(", {info_notices} INFO")
        } else {
            String::new()
        };
        let msg = format!(
            "{label} completed for {} SN {} ({} entries, {real_faults} faults{info_suffix})",
            summary.model,
            summary.serial,
            summary.shifts.len(),
        );
        let link_p = summary.report_txt_path.clone().or_else(|| {
            if is_cal {
                self.cal_history_csv_path.clone()
            } else {
                self.history_csv_path.clone()
            }
        });
        if is_cal {
            self.last_cal_report = Some(summary);
            self.last_parsed_cal = parsed;
        } else {
            self.last_calcheck = Some(summary);
            self.last_parsed_check = parsed;
        }
        self.status_banner = Some((ok, msg, link_p));
    }

    /// Loads and parses a saved Fluke `CAL_RPT? CAL` or `CAL_RPT? CHECK` `.txt` file from disk,
    /// auto-detects its report kind, appends its history CSV, and populates the active view.
    pub fn load_report_from_file(&mut self, path: &Path, output_dir: &Path) {
        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                self.status_banner = Some((
                    false,
                    format!("Failed to read report file {}: {e}", path.display()),
                    None,
                ));
                return;
            }
        };
        let (exec, kind) = build_calcheck_execution_from_text(&raw);
        let is_cal = kind.is_cal_report();
        let csv_opt = if is_cal {
            append_cal_shifts_csv(output_dir, &exec).ok()
        } else {
            append_calcheck_csv(output_dir, &exec).ok()
        };
        let mut summary = CalCheckSummary::from(exec);
        summary.is_cal_report = is_cal;
        summary.report_title = kind.title().to_string();
        summary.report_txt_path = Some(path.to_path_buf());
        summary.history_csv_path = csv_opt;
        self.on_calcheck_completed(summary, output_dir);
    }

    /// Ingests an `EngineEvent::SelfTestCompleted` event and appends any faults/findings to the viewer.
    pub fn on_self_test_completed(&mut self, status_code: i32, faults: Vec<(u16, String)>) {
        let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
        for (code, expl) in &faults {
            self.fault_queue_log.push((ts.clone(), *code, expl.clone()));
        }
        let real_faults = faults
            .iter()
            .filter(|(c, e)| {
                pandora_instruments::classify_instrument_diagnostic(*c, e, None)
                    .severity
                    .is_fault()
            })
            .count();
        let info_notices = faults.len().saturating_sub(real_faults);
        let ok = real_faults == 0 && (status_code == 0 || info_notices > 0);
        let msg = if status_code == 0 && faults.is_empty() {
            "Self-Diagnostics PASSED (code 0, 0 faults queued).".to_string()
        } else if ok {
            format!(
                "Self-Diagnostics PASSED (code {status_code}, 0 faults, {info_notices} INFO notice(s) recorded)."
            )
        } else {
            let info_suffix = if info_notices > 0 {
                format!(", {info_notices} INFO")
            } else {
                String::new()
            };
            format!(
                "Self-Diagnostics reported status {status_code} ({real_faults} fault(s){info_suffix})."
            )
        };
        self.last_self_test = Some((status_code, faults));
        self.status_banner = Some((ok, msg, None));
    }

    /// Scans `dir` for `<model>_<serial>_calcheck_history.csv` and `<model>_<serial>_cal_shifts_history.csv`
    /// and loads all valid rows for both CalCheck and Calibration Shifts views.
    pub fn load_history_from_dir(&mut self, dir: &Path, serial_hint: Option<&str>) {
        self.load_history_from_dir_for_kind(dir, serial_hint, FlukeCalReportKind::CalCheck);
        self.load_history_from_dir_for_kind(
            dir,
            serial_hint,
            FlukeCalReportKind::OutputCalibration,
        );
    }

    fn load_history_from_dir_for_kind(
        &mut self,
        dir: &Path,
        serial_hint: Option<&str>,
        kind: FlukeCalReportKind,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let suffix = match kind {
            FlukeCalReportKind::CalCheck => "_calcheck_history.csv",
            FlukeCalReportKind::OutputCalibration => "_cal_shifts_history.csv",
        };
        let mut candidates: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|de| de.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(suffix))
            })
            .collect();
        candidates.sort();
        let chosen = if let Some(sn) = serial_hint.filter(|s| !s.trim().is_empty()) {
            candidates
                .iter()
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.contains(sn.trim()))
                })
                .cloned()
                .or_else(|| candidates.last().cloned())
        } else {
            candidates.last().cloned()
        };
        if let Some(path) = chosen {
            if let Ok(rows) = load_calcheck_csv(&path) {
                let clean = sanitize_calcheck_history_rows(rows);
                match kind {
                    FlukeCalReportKind::CalCheck => {
                        self.history_rows = clean;
                        self.history_csv_path = Some(path);
                    }
                    FlukeCalReportKind::OutputCalibration => {
                        self.cal_history_rows = clean;
                        self.cal_history_csv_path = Some(path);
                    }
                }
            }
        }
    }

    /// Renders horizontal tolerance gauge bars relative to ±100% specification limit
    /// (`-100%` .. `0%` .. `+100%`, clamped visually at ±125% with over-spec indicator).
    fn render_tolerance_gauges_list(
        ui: &mut egui::Ui,
        pal: &Palette,
        items: &[(String, f64, String, String)],
    ) {
        if items.is_empty() {
            ui.label(
                RichText::new("No specification-referenced points in this group.")
                    .size(11.8)
                    .color(pal.text_muted),
            );
            return;
        }
        let avail_w = ui.available_width().max(320.0);
        let lbl_w = 148.0_f32;
        let readout_w = 210.0_f32;
        let bar_w = (avail_w - lbl_w - readout_w - 28.0).max(120.0);
        let row_h = 20.0_f32;
        let rail_span = 125.0_f64;

        Frame::NONE
            .fill(pal.card_alt_bg)
            .stroke(Stroke::new(1.0_f32, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width((avail_w - 18.0).max(280.0));
                // Scale header
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [lbl_w, 16.0],
                        egui::Label::new(
                            RichText::new("Range / Point")
                                .size(11.0)
                                .strong()
                                .color(pal.text_secondary),
                        ),
                    );
                    let (hdr_rect, _) =
                        ui.allocate_exact_size(egui::vec2(bar_w, 16.0), egui::Sense::hover());
                    let p = ui.painter();
                    let map_x = |pct: f64| -> f32 {
                        let t = ((pct + rail_span) / (2.0 * rail_span)).clamp(0.0, 1.0) as f32;
                        hdr_rect.left() + t * hdr_rect.width()
                    };
                    for &(tick, txt) in &[(-100.0, "-100%"), (0.0, "0%"), (100.0, "+100%")] {
                        p.text(
                            egui::pos2(map_x(tick), hdr_rect.center().y),
                            egui::Align2::CENTER_CENTER,
                            txt,
                            egui::FontId::monospace(10.0),
                            if tick == 0.0 {
                                pal.text_secondary
                            } else {
                                pal.bad
                            },
                        );
                    }
                    ui.add_sized(
                        [readout_w, 16.0],
                        egui::Label::new(
                            RichText::new("% Spec  |  Shift / Limit")
                                .size(11.0)
                                .strong()
                                .color(pal.text_secondary),
                        ),
                    );
                });
                ui.separator();

                let max_h = (items.len() as f32 * (row_h + 3.0) + 8.0).min(360.0);
                egui::ScrollArea::vertical()
                    .auto_shrink([false, true])
                    .max_height(max_h)
                    .show(ui, |ui| {
                        for (label, pct, shift_disp, spec_disp) in items {
                            let col = if pct.abs() >= 100.0 {
                                pal.bad
                            } else if pct.abs() >= 75.0 {
                                pal.weak
                            } else {
                                pal.good
                            };
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [lbl_w, row_h],
                                    egui::Label::new(
                                        RichText::new(label)
                                            .monospace()
                                            .size(11.4)
                                            .color(pal.text_primary),
                                    )
                                    .truncate(),
                                );
                                let (rect, _) = ui.allocate_exact_size(
                                    egui::vec2(bar_w, row_h),
                                    egui::Sense::hover(),
                                );
                                let p = ui.painter();
                                let track = egui::Rect::from_min_max(
                                    egui::pos2(rect.left(), rect.center().y - 5.5),
                                    egui::pos2(rect.right(), rect.center().y + 5.5),
                                );
                                p.rect_filled(track, 3.0, pal.readout_bg);
                                p.rect_stroke(
                                    track,
                                    3.0,
                                    Stroke::new(0.8_f32, pal.border),
                                    egui::StrokeKind::Inside,
                                );
                                let map_x = |v: f64| -> f32 {
                                    let t = ((v + rail_span) / (2.0 * rail_span)).clamp(0.0, 1.0)
                                        as f32;
                                    track.left() + t * track.width()
                                };
                                // ±100% spec limit ticks
                                for &lim in &[-100.0, 100.0] {
                                    let lx = map_x(lim);
                                    p.line_segment(
                                        [
                                            egui::pos2(lx, rect.top() + 2.0),
                                            egui::pos2(lx, rect.bottom() - 2.0),
                                        ],
                                        Stroke::new(1.2_f32, pal.bad),
                                    );
                                }
                                // 0% center line
                                let x0 = map_x(0.0);
                                p.line_segment(
                                    [
                                        egui::pos2(x0, rect.top() + 1.0),
                                        egui::pos2(x0, rect.bottom() - 1.0),
                                    ],
                                    Stroke::new(1.0_f32, pal.border_strong),
                                );
                                // Gauge bar from 0% to pct
                                let xv = map_x(*pct);
                                let fill = egui::Rect::from_min_max(
                                    egui::pos2(x0.min(xv), track.top() + 1.0),
                                    egui::pos2(x0.max(xv), track.bottom() - 1.0),
                                );
                                p.rect_filled(fill, 2.0, col);
                                // Readout text
                                let detail = if !shift_disp.is_empty() && !spec_disp.is_empty() {
                                    format!("{pct:+.1}%  ({shift_disp} / {spec_disp})")
                                } else if !shift_disp.is_empty() {
                                    format!("{pct:+.1}%  ({shift_disp})")
                                } else {
                                    format!("{pct:+.1}%")
                                };
                                ui.add_sized(
                                    [readout_w, row_h],
                                    egui::Label::new(
                                        RichText::new(detail).monospace().size(11.0).color(
                                            if pct.abs() >= 100.0 {
                                                pal.bad
                                            } else {
                                                pal.text_primary
                                            },
                                        ),
                                    )
                                    .truncate(),
                                );
                            });
                        }
                    });
            });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        completed_results: &[RangePointResult],
        is_busy: bool,
    ) {
        let mut dismiss_banner = false;
        if let Some((ok, ref msg, ref opt_path)) = self.status_banner {
            let border = if ok { pal.good } else { pal.hv_danger };
            Frame::NONE
                .fill(border.gamma_multiply(if pal.is_dark { 0.16 } else { 0.11 }))
                .stroke(Stroke::new(1.2_f32, border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(
                            ui,
                            if ok { "SERVICE OK" } else { "FAULT / ALERT" },
                            Color32::WHITE,
                            border,
                        );
                        ui.label(RichText::new(msg).strong().color(pal.text_primary));
                        if let Some(ref p) = opt_path {
                            if p.exists() && ui.button("Open File").clicked() {
                                open_file_in_os(p);
                            }
                        }
                        if ui.button("Dismiss").clicked() {
                            dismiss_banner = true;
                        }
                    });
                });
            ui.add_space(8.0);
        }
        if dismiss_banner {
            self.status_banner = None;
        }

        // Dedicated Datron 4708 / 4808 Diagnostics & Self-Test Card (Datron calibrators only)
        if config.calibrator_family.is_datron() {
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Datron 4708 / 4808 Diagnostics & Self-Test")
                            .size(16.5)
                            .strong(),
                    );
                    draw_pill(
                        ui,
                        config.calibrator_family.short_label(),
                        pal.accent_fg(),
                        pal.accent_soft_bg,
                    );
                    if let Some((code, ref items)) = self.last_self_test {
                        let ok = code == 0 && items.iter().all(|(c, _)| *c == 0);
                        draw_pill(
                            ui,
                            &format!(
                                "Last Remote Check: {} (status {code})",
                                if ok { "PASS" } else { "FAULT" }
                            ),
                            Color32::WHITE,
                            if ok { pal.good } else { pal.hv_danger },
                        );
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Maintenance Handbook §2.3 Note: Datron Stage 1 Watchdog / High-Voltage Trip / Cal-RAM Self-Test (front-panel TEST key -> SAFEtY -> Reset -> PASS) is hardware-inhibited while IEEE-488 REM is asserted. Run Remote Standby & Option Diagnostics over GPIB below, or release to Local first to execute front-panel TEST.",
                    )
                    .size(12.2)
                    .color(pal.text_secondary),
                );
                ui.add_space(8.0);

                ui.horizontal_wrapped(|ui| {
                    let diag_btn = egui::Button::new(
                        RichText::new("Run Remote Standby & Option Diagnostics")
                            .size(13.8)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.good)
                    .min_size(egui::vec2(290.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui
                        .add_enabled(!is_busy, diag_btn)
                        .on_hover_text(
                            "Commands O0= Standby, queries V3= firmware identity, V2= status word, STB error bits, and X0..X8 option/RAM store readability without modifying NVM",
                        )
                        .clicked()
                    {
                        let _ = channels.cmd_tx.send(EngineCommand::RunSelfTest {
                            config: config.clone(),
                        });
                    }

                    let local_btn = egui::Button::new(
                        RichText::new("Release to Local for Front-Panel TEST (Sec. 2.3)")
                            .size(13.4)
                            .strong(),
                    )
                    .min_size(egui::vec2(310.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui
                        .add_enabled(!is_busy, local_btn)
                        .on_hover_text(
                            "Places the Datron in O0= Standby and sends IEEE-488 GTL (Go-To-Local) so REM is cleared and the front-panel TEST key (SAFEtY -> Reset -> PASS) is unlocked",
                        )
                        .clicked()
                    {
                        let _ = channels.cmd_tx.send(EngineCommand::DisconnectBench {
                            config: config.clone(),
                        });
                    }
                });

                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Configured Options:").size(12.2).strong());
                    for opt in config.effective_datron_options() {
                        draw_pill(ui, opt.label(), pal.text_primary, pal.card_alt_bg);
                    }
                    if let Some(cs) = calibrator_state {
                        draw_pill(
                            ui,
                            &format!("FW: {}", cs.firmware),
                            pal.accent_fg(),
                            pal.accent_soft_bg,
                        );
                    }
                });

                if let Some((status_code, ref findings)) = self.last_self_test {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!(
                            "Diagnostic & Option/RAM Findings (Status Code: {status_code})"
                        ))
                        .size(13.2)
                        .strong(),
                    );
                    if findings.is_empty() {
                        ui.label(
                            RichText::new(
                                "O0= Standby verified, V3=/V2= status word clean, STB syntax/error bits clear (0x00), and Cal-RAM readback nominal.",
                            )
                            .size(12.2)
                            .color(pal.good),
                        );
                    } else {
                        for (code, msg) in findings {
                            let col = if *code == 0 { pal.good } else { pal.hv_danger };
                            ui.label(
                                RichText::new(format!("• [#{code}] {msg}"))
                                    .monospace()
                                    .size(12.0)
                                    .color(col),
                            );
                        }
                    }
                }
            });
            self.show_auto_schedule_card(ui, pal, config, channels, is_busy);
            return;
        }

        // Dedicated Fluke 5450A / 5440A/B Diagnostics & Self-Test Card (never show 57xx CAL_CHK or Datron controls)
        if matches!(
            config.calibrator_family,
            pandora_core::CalibratorFamily::Fluke5450A | pandora_core::CalibratorFamily::Fluke5440B
        ) {
            let is_5450 = config.calibrator_family == pandora_core::CalibratorFamily::Fluke5450A;
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(if is_5450 {
                            "Fluke 5450A Resistance Calibrator Diagnostics & Self-Test"
                        } else {
                            "Fluke 5440A/B Direct Volts Calibrator Diagnostics & Self-Test"
                        })
                        .size(16.5)
                        .strong(),
                    );
                    draw_pill(
                        ui,
                        config.calibrator_family.short_label(),
                        pal.accent_fg(),
                        pal.accent_soft_bg,
                    );
                    if let Some((code, ref items)) = self.last_self_test {
                        let ok = code == 0 && items.iter().all(|(c, _)| *c == 0);
                        draw_pill(
                            ui,
                            &format!(
                                "Last Self-Test: {} (status {code})",
                                if ok { "PASS" } else { "FAULT" }
                            ),
                            Color32::WHITE,
                            if ok { pal.good } else { pal.hv_danger },
                        );
                    }
                });
                ui.add_space(4.0);
                ui.label(
                    RichText::new(if is_5450 {
                        "Run safe non-destructive Fluke 5450A status & EAROM diagnostics (OPEN; standby, STAT; live status word, and PERSONALITY readout). No EAROM calibration constants are modified."
                    } else {
                        "Run safe non-destructive Fluke 5440A/B standby & self-test diagnostics (STBY, IDENT;, and status/error queue poll). No calibration constants are modified."
                    })
                    .size(12.2)
                    .color(pal.text_secondary),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    let diag_btn = egui::Button::new(
                        RichText::new(if is_5450 {
                            "Run Fluke 5450A Self-Test & Status Check"
                        } else {
                            "Run Fluke 5440A/B Self-Test & Status Check"
                        })
                        .size(13.8)
                        .strong()
                        .color(Color32::WHITE),
                    )
                    .fill(pal.good)
                    .min_size(egui::vec2(290.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui.add_enabled(!is_busy, diag_btn).clicked() {
                        let _ = channels.cmd_tx.send(EngineCommand::RunSelfTest {
                            config: config.clone(),
                        });
                    }
                    if is_5450 {
                        let pers_btn = egui::Button::new(
                            RichText::new("Poll Live 5450A Status (STAT;)")
                                .size(13.4)
                                .strong(),
                        )
                        .min_size(egui::vec2(250.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                        if ui.add_enabled(!is_busy, pers_btn).clicked() {
                            let _ = channels.cmd_tx.send(EngineCommand::ConnectAndPoll {
                                config: config.clone(),
                            });
                        }
                    }
                });

                if let Some((status_code, ref findings)) = self.last_self_test {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Diagnostic Findings (Status Code: {status_code})"))
                            .size(13.2)
                            .strong(),
                    );
                    if findings.is_empty() {
                        ui.label(
                            RichText::new("Status poll clean — no faults reported.")
                                .size(12.2)
                                .color(pal.good),
                        );
                    } else {
                        for (code, msg) in findings {
                            let col = if *code == 0 { pal.good } else { pal.hv_danger };
                            ui.label(
                                RichText::new(format!("• [#{code}] {msg}"))
                                    .monospace()
                                    .size(12.0)
                                    .color(col),
                            );
                        }
                    }
                }
            });
            self.show_auto_schedule_card(ui, pal, config, channels, is_busy);
            return;
        }

        // 1. Service Action Controls & KPI Strip
        self.show_auto_schedule_card(ui, pal, config, channels, is_busy);
        ui.add_space(8.0);
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let chk_btn = egui::Button::new(
                    RichText::new("Run CAL_CHK (CalCheck)")
                        .size(14.5)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.accent)
                .min_size(egui::vec2(205.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy, chk_btn)
                    .on_hover_text(
                        "Places calibrator in STBY, runs internal CAL_CHK (~3-4 min on hardware), drains FAULT?/EXPLAIN?, and appends <model>_<serial>_calcheck_history.csv",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::RunCalCheck {
                        config: config.clone(),
                    });
                }

                let tst_btn = egui::Button::new(
                    RichText::new("Run Full Self-Diagnostics (*TST? + DIAG)")
                        .size(13.8)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.good)
                .min_size(egui::vec2(280.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy, tst_btn)
                    .on_hover_text(
                        "Places calibrator in STBY, sets DIAGFLT CONT so all faults are captured, runs digital *TST? plus analog DIAG (~12 min without 5725A, ~20 min with 5725A), and logs faults per calibrator",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::RunSelfTest {
                        config: config.clone(),
                    });
                }

                let has_5725a = calibrator_state.is_some_and(|c| c.boost_5725a);
                let dv5725_btn = egui::Button::new(
                    RichText::new("5725A Voltage Diag (DV5725)")
                        .size(12.8)
                        .strong(),
                )
                .min_size(egui::vec2(210.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy && has_5725a, dv5725_btn)
                    .on_hover_text(
                        "Runs Fluke 5725A High-Voltage Amplifier diagnostics (`DIAGFLT CONT` + `DIAG DV5725`, ~7 min) in STBY and logs any faults",
                    )
                    .on_disabled_hover_text(if is_busy {
                        "Wait for the active operation to complete"
                    } else {
                        "Disabled: no active Fluke 5725A amplifier detected in calibrator *IDN? / *OPT?"
                    })
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::RunFlukeDiagnostics {
                        config: config.clone(),
                        scope: pandora_instruments::FlukeDiagScope::Amp5725Voltage,
                    });
                }

                let di5725_btn = egui::Button::new(
                    RichText::new("5725A Current Diag (DI5725)")
                        .size(12.8)
                        .strong(),
                )
                .min_size(egui::vec2(205.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy && has_5725a, di5725_btn)
                    .on_hover_text(
                        "Runs Fluke 5725A High-Current Amplifier diagnostics (`DIAGFLT CONT` + `DIAG DI5725`, ~7 min) in STBY and logs any faults",
                    )
                    .on_disabled_hover_text(if is_busy {
                        "Wait for the active operation to complete"
                    } else {
                        "Disabled: no active Fluke 5725A amplifier detected in calibrator *IDN? / *OPT?"
                    })
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::RunFlukeDiagnostics {
                        config: config.clone(),
                        scope: pandora_instruments::FlukeDiagScope::Amp5725Current,
                    });
                }

                let rpt_chk_btn = egui::Button::new(
                    RichText::new("Read CAL_RPT? CHECK")
                        .size(13.2)
                        .strong(),
                )
                .min_size(egui::vec2(162.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy, rpt_chk_btn)
                    .on_hover_text(
                        "Reads the stored last CalCheck report from calibrator NVM (`CAL_RPT? CHECK`) without running a 4-minute check, and saves `.txt` + `.csv`",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::ReadCalReport {
                        config: config.clone(),
                        check_set: true,
                    });
                }

                let rpt_cal_btn = egui::Button::new(
                    RichText::new("Read CAL_RPT? CAL")
                        .size(13.2)
                        .strong(),
                )
                .min_size(egui::vec2(150.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy, rpt_cal_btn)
                    .on_hover_text(
                        "Reads the stored Output Calibration shifts report (`CAL_RPT? CAL`) from calibrator NVM, parses all sections (REF/DCV/DCI/ACV/ACI/OHM/WBV + Standards Used), saves `.txt` + `_cal_shifts_history.csv`, and populates charts & PDF export",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::ReadCalReport {
                        config: config.clone(),
                        check_set: false,
                    });
                }

                let load_rpt_btn = egui::Button::new(
                    RichText::new("Load Report .txt").size(13.0).strong(),
                )
                .min_size(egui::vec2(142.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy, load_rpt_btn)
                    .on_hover_text(
                        "Import and parse a saved `CAL_RPT? CAL` or `CAL_RPT? CHECK` `.txt` report file from disk into the split shift charts, history table, raw viewer, and PDF exporter",
                    )
                    .clicked()
                {
                    let out_dir = pandora_transport::resolve_app_path(&config.output_dir);
                    if let crate::file_dialog::DialogOutcome::Selected(path) =
                        crate::file_dialog::pick_open_cal_report_txt(Some(&out_dir))
                    {
                        self.load_report_from_file(&path, &out_dir);
                    }
                }

                let zero_btn = egui::Button::new(
                    RichText::new("Run CAL_ZERO (Zero Adjust)")
                        .size(13.4)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.weak)
                .min_size(egui::vec2(198.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy, zero_btn)
                    .on_hover_text(
                        "Runs routine internal zero calibration (`CAL_ZERO; *OPC`, ~4-5 min on hardware). Per Fluke Operators Manual p. 5-25, CAL_ZERO does not require the rear CALIBRATION switch or unlock password.",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::RunZeroAdjustment {
                        config: config.clone(),
                    });
                }

                if ui
                    .add_sized([145.0, 38.0], egui::Button::new("Load History CSV"))
                    .on_hover_text(
                        "Scans the output directory for `<model>_<serial>_calcheck_history.csv` and `<model>_<serial>_cal_shifts_history.csv`",
                    )
                    .clicked()
                {
                    let sn_hint = calibrator_state
                        .map(|s| s.serial.as_str())
                        .or(config.serial_override.as_deref());
                    self.load_history_from_dir(&config.output_dir, sn_hint);
                }

                ui.checkbox(
                    &mut self.attach_verification_results,
                    format!("Attach Verify Pts ({})", completed_results.len()),
                );

                let is_cal_mode = self.active_report_kind.is_cal_report();
                let can_pdf = if is_cal_mode {
                    self.last_cal_report.is_some() || !self.cal_history_rows.is_empty()
                } else {
                    self.last_calcheck.is_some() || !self.history_rows.is_empty()
                };
                let pdf_label = if is_cal_mode {
                    "Export Cal Shifts PDF"
                } else {
                    "Export CalCheck PDF"
                };
                let pdf_btn = egui::Button::new(
                    RichText::new(pdf_label)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.pass)
                .min_size(egui::vec2(170.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add_enabled(can_pdf, pdf_btn).clicked() {
                    let (active_sum_opt, active_hist_slice, active_csv_opt) = if is_cal_mode {
                        (
                            self.last_cal_report.as_ref(),
                            self.cal_history_rows.as_slice(),
                            self.cal_history_csv_path.as_ref(),
                        )
                    } else {
                        (
                            self.last_calcheck.as_ref(),
                            self.history_rows.as_slice(),
                            self.history_csv_path.as_ref(),
                        )
                    };
                    let mut summary = active_sum_opt.cloned().unwrap_or_else(|| {
                        let last = active_hist_slice.last().unwrap();
                        CalCheckSummary {
                            captured_at_utc: last.captured_at_utc.clone(),
                            model: last.model.clone(),
                            serial: last.serial.clone(),
                            firmware: last.firmware.clone(),
                            cal_date: last.cal_date.clone(),
                            zero_date: last.zero_date.clone(),
                            cal_days: last.cal_days,
                            cal_temp_c: last.cal_temp_c,
                            raw_report: String::new(),
                            shifts: Vec::new(),
                            faults: Vec::new(),
                            history_csv_path: active_csv_opt.cloned(),
                            report_title: if is_cal_mode {
                                FlukeCalReportKind::OutputCalibration.title().to_string()
                            } else {
                                String::new()
                            },
                            report_txt_path: None,
                            is_cal_report: is_cal_mode,
                        }
                    });
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let file_tag = if is_cal_mode { "cal_shifts" } else { "calcheck" };
                    let out_path = config.output_dir.join(format!(
                        "{}_{}_{file_tag}_{ts}.pdf",
                        summary.model, summary.serial
                    ));
                    let cal_tag = config.user_tags.calibrator.trim();
                    if !cal_tag.is_empty() && !summary.model.contains(cal_tag) {
                        summary.model = format!("{} [{cal_tag}]", summary.model);
                    }
                    let attached = if self.attach_verification_results && !completed_results.is_empty()
                    {
                        Some(completed_results)
                    } else {
                        None
                    };
                    let clean_hist = sanitize_calcheck_history_rows(active_hist_slice.to_vec());
                    match write_calcheck_pdf_report(&summary, &clean_hist, attached, &out_path)
                    {
                        Ok(p) => {
                            self.status_banner = Some((
                                true,
                                format!("Saved PDF report to {}", p.display()),
                                Some(p),
                            ));
                        }
                        Err(e) => {
                            self.status_banner = Some((
                                false,
                                format!("PDF export failed: {e}"),
                                None,
                            ));
                        }
                    }
                }

                let stby_btn = egui::Button::new(
                    RichText::new("ABORT (STBY)").strong().color(Color32::WHITE),
                )
                .fill(pal.hv_danger)
                .min_size(egui::vec2(125.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui.add(stby_btn).clicked() {
                    channels.trigger_emergency_standby();
                }
            });

            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Note: Analog DIAG self-diagnostics run non-invasively in STBY, stream live step progress via STATE?, and prompt Continue / Abort if any diagnostic step halts on a fault.",
                )
                .size(12.0)
                .color(pal.text_muted),
            );

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            let m5790_label = config.fluke_5790_model.display_name();
            let has_5790_ep = config.meter_5790a_endpoint.is_some();
            ui.label(
                RichText::new(format!(
                    "{m5790_label} Maintenance — Self-Test, Calibration Report & DC Zero"
                ))
                .size(14.0)
                .strong(),
            );
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
                let st_btn = egui::Button::new(
                    RichText::new(format!("{m5790_label} Self-Test (*TST?)"))
                        .size(12.6)
                        .strong(),
                )
                .min_size(egui::vec2(195.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy && has_5790_ep, st_btn)
                    .on_hover_text(
                        "Runs IEEE-488.2 built-in self-test (*TST?) and drains ERR? on the configured Fluke 5790A/5790B",
                    )
                    .on_disabled_hover_text("Enable and configure Fluke 5790A/5790B in 1. Bench Connection first")
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::Run5790ASelfTest {
                        config: config.clone(),
                        include_full_diag: false,
                    });
                }

                let diag_btn = egui::Button::new(
                    RichText::new(format!("{m5790_label} Full Diagnostics (DIAG)"))
                        .size(12.6)
                        .strong(),
                )
                .min_size(egui::vec2(220.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy && has_5790_ep, diag_btn)
                    .on_hover_text(
                        "Runs *TST? plus full internal diagnostics (`DIAGFLT CONT` + `DIAG ALL`) on Fluke 5790A/5790B so all faults are captured in ERR? and logged without halting",
                    )
                    .on_disabled_hover_text("Enable and configure Fluke 5790A/5790B in 1. Bench Connection first")
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::Run5790ASelfTest {
                        config: config.clone(),
                        include_full_diag: true,
                    });
                }

                for (kind, btn_lbl, tip) in [
                    (
                        pandora_instruments::Fluke5790ACalReportKind::Active,
                        format!("Read {m5790_label} CAL_RPT? ACTIVE"),
                        "Reads ACTIVE vs. STORED calibration shifts (`CAL_RPT? ACTIVE`, ~2–3 min on real hardware) and saves a .txt report",
                    ),
                    (
                        pandora_instruments::Fluke5790ACalReportKind::Stored,
                        format!("Read {m5790_label} CAL_RPT? STORED"),
                        "Reads STORED vs. OLD calibration shifts (`CAL_RPT? STORED`, ~2–3 min on real hardware) and saves a .txt report",
                    ),
                    (
                        pandora_instruments::Fluke5790ACalReportKind::Consts,
                        format!("Read {m5790_label} CAL_RPT? CONSTS"),
                        "Reads ACTIVE / STORED / OLD calibration constants (`CAL_RPT? CONSTS`, ~20 s on real hardware) and saves a .txt report",
                    ),
                ] {
                    let rpt_btn = egui::Button::new(RichText::new(btn_lbl).size(12.4).strong())
                        .min_size(egui::vec2(205.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                    if ui
                        .add_enabled(!is_busy && has_5790_ep, rpt_btn)
                        .on_hover_text(tip)
                        .on_disabled_hover_text(
                            "Enable and configure Fluke 5790A/5790B in 1. Bench Connection first",
                        )
                        .clicked()
                    {
                        let _ = channels.cmd_tx.send(EngineCommand::Read5790ACalReport {
                            config: config.clone(),
                            kind,
                        });
                    }
                }

                let zero_btn = egui::Button::new(
                    RichText::new(format!("{m5790_label} DC Zero (CAL_ZERO)"))
                        .size(12.6)
                        .strong(),
                )
                .min_size(egui::vec2(195.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                if ui
                    .add_enabled(!is_busy && has_5790_ep, zero_btn)
                    .on_hover_text(
                        "Runs the internal DC Zero calibration routine (CAL_ZERO) on the Fluke 5790A/5790B",
                    )
                    .on_disabled_hover_text("Enable and configure Fluke 5790A/5790B in 1. Bench Connection first")
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::Run5790ADcZero {
                        config: config.clone(),
                    });
                }
            });
            if let Some(ref st) = self.last_5790_self_test {
                ui.add_space(4.0);
                let col = if st.passed { pal.good } else { pal.bad };
                let mode_tag = if st.diag_ran {
                    "Full Diagnostics (*TST? + DIAG ALL, DIAGFLT CONT)"
                } else {
                    "Self-Test (*TST?)"
                };
                ui.label(
                    RichText::new(format!(
                        "{} {} {}: *TST?={}, {} fault(s) ({:.1}s)",
                        st.model,
                        mode_tag,
                        if st.passed { "PASS" } else { "FAIL" },
                        st.tst_code,
                        st.faults.len(),
                        st.elapsed_secs
                    ))
                    .size(12.2)
                    .strong()
                    .color(col),
                );
                for (code, msg) in &st.faults {
                    ui.label(
                        RichText::new(format!("  • Fault {code}: {msg}"))
                            .monospace()
                            .size(11.5)
                            .color(pal.bad),
                    );
                }
            }
            if let Some(ref dz) = self.last_5790_dc_zero {
                ui.add_space(2.0);
                let col = if dz.passed { pal.good } else { pal.bad };
                ui.label(
                    RichText::new(format!(
                        "{} DC Zero (CAL_ZERO) {}: {} fault(s) ({:.1}s)",
                        dz.model,
                        if dz.passed { "PASS" } else { "FAIL" },
                        dz.faults.len(),
                        dz.elapsed_secs
                    ))
                    .size(12.2)
                    .strong()
                    .color(col),
                );
            }
            if let Some(ref rpt) = self.last_5790_cal_report {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(
                        ui,
                        &format!(
                            "Fluke {} SN {} • {}",
                            rpt.model,
                            if rpt.serial.is_empty() {
                                "N/A"
                            } else {
                                rpt.serial.as_str()
                            },
                            rpt.kind.scpi_arg()
                        ),
                        Color32::WHITE,
                        pal.accent,
                    );
                    draw_pill(
                        ui,
                        &format!("Cal Date: {}", rpt.cal_date),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
                    if !rpt.parsed.shifts.is_empty() {
                        draw_pill(
                            ui,
                            &format!(
                                "{} shifts • Max {:.1}% spec",
                                rpt.parsed.shifts.len(),
                                rpt.parsed.max_abs_pct_of_spec.unwrap_or(0.0)
                            ),
                            if rpt.parsed.over_spec_count == 0 {
                                pal.good
                            } else {
                                pal.bad
                            },
                            pal.card_alt_bg,
                        );
                    } else if !rpt.parsed.constants.is_empty() {
                        draw_pill(
                            ui,
                            &format!("{} constants", rpt.parsed.constants.len()),
                            pal.text_primary,
                            pal.card_alt_bg,
                        );
                    }
                    if ui
                        .button(RichText::new("Export 5790A PDF Report").strong())
                        .on_hover_text(
                            "Generates a structured multi-page PDF from the parsed Fluke 5790A calibration report",
                        )
                        .clicked()
                    {
                        let out_dir = pandora_transport::resolve_app_path(&config.output_dir);
                        let ts = chrono::Utc::now().format("%Y%m%d_%H%M%S");
                        let pdf_path = out_dir.join(format!(
                            "Fluke{}_{}_cal_rpt_{}_{ts}.pdf",
                            rpt.model.replace(' ', ""),
                            if rpt.serial.is_empty() {
                                "unknown"
                            } else {
                                rpt.serial.as_str()
                            },
                            rpt.kind.file_tag(),
                        ));
                        match pandora_reporting::write_5790a_cal_pdf_report(
                            rpt,
                            &config.user_tags.meter_5790a,
                            &pdf_path,
                        ) {
                            Ok(saved) => {
                                self.status_banner = Some((
                                    true,
                                    format!("Saved 5790A PDF -> {}", saved.display()),
                                    Some(saved),
                                ));
                            }
                            Err(e) => {
                                self.status_banner = Some((
                                    false,
                                    format!("5790A PDF export failed: {e}"),
                                    None,
                                ));
                            }
                        }
                    }
                });
                egui::CollapsingHeader::new(
                    RichText::new(format!(
                        "{} Calibration Report ({} • {:.1}s)",
                        rpt.model,
                        rpt.kind.label(),
                        rpt.elapsed_secs
                    ))
                    .strong(),
                )
                .id_salt("svc_5790_cal_rpt_viewer")
                .default_open(false)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let rpt_5790_h = crate::theme::resizable_chart_height(
                        ui,
                        "service_5790_cal_rpt_view",
                        220.0,
                        100.0,
                        900.0,
                    );
                    let avail_w = ui.available_width().max(200.0);
                    Frame::NONE
                        .fill(pal.readout_bg)
                        .stroke(Stroke::new(1.0_f32, pal.border))
                        .corner_radius(CornerRadius::same(4))
                        .inner_margin(Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.set_width(avail_w - 18.0);
                            egui::ScrollArea::both()
                                .id_salt("svc_5790_cal_rpt_scroll")
                                .auto_shrink([false, false])
                                .min_scrolled_height(rpt_5790_h)
                                .max_height(rpt_5790_h)
                                .show(ui, |ui| {
                                    ui.set_min_width((avail_w - 28.0).max(180.0));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&rpt.report_text)
                                                .monospace()
                                                .size(11.5),
                                        )
                                        .extend()
                                        .selectable(true),
                                    );
                                });
                        });
                    crate::theme::resizable_chart_handle(
                        ui,
                        "service_5790_cal_rpt_view",
                        220.0,
                        100.0,
                        900.0,
                        pal,
                    );
                });

                if !rpt.parsed.shifts.is_empty() {
                    ui.add_space(6.0);
                    egui::CollapsingHeader::new(
                        RichText::new(format!(
                            "{} Calibration Shift Charts ({} points)",
                            rpt.model,
                            rpt.parsed.shifts.len()
                        ))
                        .strong()
                        .color(pal.table_chart_title),
                    )
                    .id_salt("svc_5790_cal_shifts_charts")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Chart Mode:").size(12.0).color(pal.text_secondary));
                            ui.selectable_value(
                                &mut self.show_tolerance_gauges,
                                false,
                                RichText::new("Histogram Bars").size(12.0),
                            );
                            ui.selectable_value(
                                &mut self.show_tolerance_gauges,
                                true,
                                RichText::new("Tolerance Gauges [% of Spec]").size(12.0),
                            );
                        });
                        ui.add_space(4.0);
                        let mut by_range: BTreeMap<String, Vec<&pandora_instruments::Fluke5790ACalShiftRow>> =
                            BTreeMap::new();
                        for row in &rpt.parsed.shifts {
                            by_range.entry(row.range.clone()).or_default().push(row);
                        }
                        for (range_name, rows) in by_range {
                            let max_pct = rows
                                .iter()
                                .filter_map(|r| r.pct_of_spec.map(f64::abs))
                                .fold(0.0_f64, f64::max);
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!("{range_name} ({} pts)", rows.len()))
                                        .size(13.0)
                                        .strong()
                                        .color(pal.table_chart_title),
                                );
                                draw_pill(
                                    ui,
                                    &format!("Max |% spec|: {max_pct:.1}%"),
                                    if max_pct >= 100.0 {
                                        pal.bad
                                    } else if max_pct >= 75.0 {
                                        pal.weak
                                    } else {
                                        pal.good
                                    },
                                    pal.card_alt_bg,
                                );
                            });
                            if self.show_tolerance_gauges {
                                let gauge_items: Vec<(String, f64, String, String)> = rows
                                    .iter()
                                    .filter_map(|r| {
                                        let pct = r.pct_of_spec?;
                                        Some((
                                            r.frequency.clone(),
                                            pct,
                                            r.shift_display.clone(),
                                            r.spec_display.clone(),
                                        ))
                                    })
                                    .collect();
                                Self::render_tolerance_gauges_list(ui, pal, &gauge_items);
                            } else {
                                let plot_id = format!("svc_5790_plot_{range_name}");
                                let bar_labels: Vec<String> =
                                    rows.iter().map(|r| r.frequency.clone()).collect();
                                let bars: Vec<Bar> = rows
                                    .iter()
                                    .enumerate()
                                    .map(|(i, r)| {
                                        let val = r.pct_of_spec.unwrap_or(0.0);
                                        let col = if val.abs() >= 100.0 {
                                            pal.bad
                                        } else if val.abs() >= 75.0 {
                                            pal.weak
                                        } else {
                                            pal.accent
                                        };
                                        Bar::new((i + 1) as f64, val)
                                            .width(0.62)
                                            .name(r.frequency.clone())
                                            .fill(col)
                                    })
                                    .collect();
                                let x_max = (bars.len().max(4) as f64) + 1.0;
                                let y_lim = pandora_core::RangePointResult::nice_standard_symmetric_bound(
                                    max_pct.max(100.0),
                                );
                                crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                                    egui_plot::Plot::new(&plot_id)
                                        .height(160.0)
                                        .include_x(0.0)
                                        .include_x(x_max)
                                        .include_y(-y_lim)
                                        .include_y(y_lim)
                                        .x_axis_label("Frequency / Test Point [Hz]")
                                        .y_axis_label("Shift [% of Spec]")
                                        .x_axis_formatter(move |mark, _| {
                                            let idx = mark.value.round() as isize - 1;
                                            if (mark.value - mark.value.round()).abs() < 0.05
                                                && idx >= 0
                                                && (idx as usize) < bar_labels.len()
                                            {
                                                bar_labels[idx as usize].clone()
                                            } else {
                                                String::new()
                                            }
                                        })
                                        .show(ui, |plot_ui| {
                                            crate::theme::apply_standalone_axis_locks(
                                                plot_ui, &plot_id,
                                            );
                                            plot_ui.hline(
                                                HLine::new(0.0)
                                                    .color(pal.border_strong)
                                                    .style(LineStyle::Dashed { length: 5.0 }),
                                            );
                                            plot_ui.hline(
                                                HLine::new(100.0)
                                                    .color(pal.bad)
                                                    .width(1.4_f32)
                                                    .style(LineStyle::Dashed { length: 6.0 }),
                                            );
                                            plot_ui.hline(
                                                HLine::new(-100.0)
                                                    .color(pal.bad)
                                                    .width(1.4_f32)
                                                    .style(LineStyle::Dashed { length: 6.0 }),
                                            );
                                            plot_ui.bar_chart(
                                                BarChart::new(bars).name(range_name.clone()),
                                            );
                                        });
                                });
                            }
                        }
                    });
                }
            }

            let active_summary_for_pills = if self.active_report_kind.is_cal_report() {
                self.last_cal_report.as_ref()
            } else {
                self.last_calcheck.as_ref()
            };
            let active_parsed_for_pills = if self.active_report_kind.is_cal_report() {
                self.last_parsed_cal.as_ref()
            } else {
                self.last_parsed_check.as_ref()
            };
            if let Some(cc) = active_summary_for_pills {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(
                        ui,
                        if cc.is_cal_report {
                            "CAL_RPT? CAL"
                        } else {
                            "CAL_RPT? CHECK"
                        },
                        Color32::WHITE,
                        if cc.is_cal_report {
                            pal.pass
                        } else {
                            pal.accent
                        },
                    );
                    draw_pill(
                        ui,
                        &format!("{} SN {} (FW {})", cc.model, cc.serial, cc.firmware),
                        Color32::WHITE,
                        pal.accent,
                    );
                    if !config.user_tags.calibrator.trim().is_empty() {
                        draw_pill(
                            ui,
                            config.user_tags.calibrator.trim(),
                            pal.accent_fg(),
                            pal.accent_soft_bg,
                        );
                    }
                    if !cc.cal_date.is_empty() {
                        draw_pill(
                            ui,
                            &format!("CAL_DATE: {}", cc.cal_date),
                            pal.text_primary,
                            pal.card_alt_bg,
                        );
                    }
                    if !cc.zero_date.is_empty() {
                        draw_pill(
                            ui,
                            &format!("ZERO_DATE: {}", cc.zero_date),
                            pal.text_primary,
                            pal.card_alt_bg,
                        );
                    }
                    draw_pill(
                        ui,
                        &format!("CAL_DAYS: {} d", cc.cal_days),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
                    if cc.cal_temp_c.is_finite() {
                        draw_pill(
                            ui,
                            &format!("CAL_TEMP: {:.2} °C", cc.cal_temp_c),
                            pal.text_primary,
                            pal.card_alt_bg,
                        );
                    }
                    if let Some(parsed) = active_parsed_for_pills {
                        if !parsed.spec_interval.is_empty() {
                            let conf = if parsed.confidence.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", parsed.confidence)
                            };
                            draw_pill(
                                ui,
                                &format!("Spec: {}{conf}", parsed.spec_interval),
                                pal.text_primary,
                                pal.card_alt_bg,
                            );
                        }
                        if !parsed.prev_cal_date.is_empty() {
                            let prev_t = parsed
                                .prev_cal_temp_c
                                .map(|t| format!(" @ {t:.1}°C"))
                                .unwrap_or_default();
                            draw_pill(
                                ui,
                                &format!("Prev Cal: {}{prev_t}", parsed.prev_cal_date),
                                pal.text_primary,
                                pal.card_alt_bg,
                            );
                        }
                        if let Some(max_pct) = parsed.max_abs_pct_of_spec {
                            draw_pill(
                                ui,
                                &format!(
                                    "{} shifts • Max {:.1}% spec ({} >100%)",
                                    parsed.shifts.len(),
                                    max_pct,
                                    parsed.over_spec_count
                                ),
                                if parsed.over_spec_count == 0 {
                                    pal.good
                                } else {
                                    pal.bad
                                },
                                pal.card_alt_bg,
                            );
                        }
                    }
                });
                if let Some(parsed) = active_parsed_for_pills {
                    if !parsed.standards_used.is_empty() {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("Standards Used:")
                                    .size(12.0)
                                    .strong()
                                    .color(pal.text_secondary),
                            );
                            for st in &parsed.standards_used {
                                draw_pill(
                                    ui,
                                    &format!("{}: {}", st.standard, st.value_text),
                                    pal.text_primary,
                                    pal.card_alt_bg,
                                );
                            }
                        });
                    }
                }
            }
        });

        ui.add_space(10.0);

        let is_cal_mode = self.active_report_kind.is_cal_report();
        let active_section_prefix = if is_cal_mode {
            "Calibration Shifts (CAL_RPT? CAL)"
        } else {
            "CalCheck (CAL_RPT? CHECK)"
        };

        // 2. Constant & Range Shift Trends — Split into Multiple Charts Grouped by Function
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{active_section_prefix} — Constant & Range Shift Trends"
                    ))
                    .size(15.5)
                    .strong(),
                );
                ui.separator();
                ui.selectable_value(
                    &mut self.active_report_kind,
                    FlukeCalReportKind::CalCheck,
                    RichText::new(format!(
                        "CalCheck (CAL_RPT? CHECK){}",
                        if self.last_calcheck.is_some() || !self.history_rows.is_empty() {
                            " ●"
                        } else {
                            ""
                        }
                    ))
                    .size(12.4)
                    .strong(),
                );
                ui.selectable_value(
                    &mut self.active_report_kind,
                    FlukeCalReportKind::OutputCalibration,
                    RichText::new(format!(
                        "Calibration Shifts (CAL_RPT? CAL){}",
                        if self.last_cal_report.is_some() || !self.cal_history_rows.is_empty() {
                            " ●"
                        } else {
                            ""
                        }
                    ))
                    .size(12.4)
                    .strong(),
                );
                ui.separator();
                ui.label("Filter:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.constant_filter)
                        .hint_text("e.g. DCV, 11V, OHM, WBV")
                        .desired_width(160.0),
                );
            });

            let active_summary = if self.active_report_kind.is_cal_report() {
                self.last_cal_report.as_ref()
            } else {
                self.last_calcheck.as_ref()
            };
            let active_parsed = if self.active_report_kind.is_cal_report() {
                self.last_parsed_cal.as_ref()
            } else {
                self.last_parsed_check.as_ref()
            };
            let active_hist_rows = if self.active_report_kind.is_cal_report() {
                self.cal_history_rows.as_slice()
            } else {
                self.history_rows.as_slice()
            };
            let active_csv_path = if self.active_report_kind.is_cal_report() {
                self.cal_history_csv_path.as_ref()
            } else {
                self.history_csv_path.as_ref()
            };

            let has_pct_spec = active_parsed
                .is_some_and(|p| p.shifts.iter().any(|s| s.pct_of_spec.is_some()));
            if !has_pct_spec {
                self.plot_pct_of_spec = false;
            }
            ui.horizontal_wrapped(|ui| {
                if has_pct_spec {
                    ui.label(RichText::new("Y-Axis:").size(12.0).color(pal.text_secondary));
                    ui.selectable_value(
                        &mut self.plot_pct_of_spec,
                        false,
                        RichText::new("Shift [ppm]").size(12.0),
                    );
                    ui.selectable_value(
                        &mut self.plot_pct_of_spec,
                        true,
                        RichText::new("% of Spec").size(12.0),
                    );
                    ui.separator();
                    ui.label(RichText::new("Display:").size(12.0).color(pal.text_secondary));
                    ui.selectable_value(
                        &mut self.show_tolerance_gauges,
                        false,
                        RichText::new("Histogram Bars").size(12.0),
                    );
                    if ui
                        .selectable_value(
                            &mut self.show_tolerance_gauges,
                            true,
                            RichText::new("Tolerance Gauges").size(12.0),
                        )
                        .clicked()
                    {
                        self.plot_pct_of_spec = true;
                    }
                }
                if let Some(p) = active_csv_path {
                    ui.monospace(p.display().to_string());
                }
            });
            ui.add_space(4.0);

            let filt = self.constant_filter.trim().to_ascii_uppercase();
            let valid_hist: Vec<&CalCheckHistoryRow> = active_hist_rows
                .iter()
                .filter(|r| r.shift_ppm_or_val.is_finite() && r.shift_ppm_or_val.abs() <= 100_000.0)
                .collect();

            // Build per-function grouped bar items: (full_name, latest, v_min, v_max)
            let mut by_group: BTreeMap<CalShiftFunctionGroup, Vec<(String, f64, f64, f64)>> =
                BTreeMap::new();

            if self.plot_pct_of_spec {
                if let Some(parsed) = active_parsed {
                    for s in &parsed.shifts {
                        let Some(pct) = s.pct_of_spec else {
                            continue;
                        };
                        if !pct.is_finite() {
                            continue;
                        }
                        if !filt.is_empty()
                            && !s.constant_or_range.to_ascii_uppercase().contains(&filt)
                        {
                            continue;
                        }
                        let grp = classify_calcheck_function(&s.constant_or_range);
                        by_group.entry(grp).or_default().push((
                            s.constant_or_range.clone(),
                            pct,
                            pct,
                            pct,
                        ));
                    }
                }
            } else if !valid_hist.is_empty() {
                let mut grouped: BTreeMap<String, Vec<f64>> = BTreeMap::new();
                for r in &valid_hist {
                    if !filt.is_empty() && !r.constant_or_range.to_ascii_uppercase().contains(&filt)
                    {
                        continue;
                    }
                    grouped
                        .entry(r.constant_or_range.clone())
                        .or_default()
                        .push(r.shift_ppm_or_val);
                }
                for (name, vals) in grouped {
                    if vals.is_empty() {
                        continue;
                    }
                    let latest = *vals.last().unwrap_or(&0.0);
                    let v_min = vals.iter().copied().fold(f64::INFINITY, f64::min);
                    let v_max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                    let grp = classify_calcheck_function(&name);
                    by_group
                        .entry(grp)
                        .or_default()
                        .push((name, latest, v_min, v_max));
                }
            } else if let Some(cc) = active_summary {
                for s in cc.shifts.iter().filter(|s| {
                    s.shift_ppm_or_val.is_finite()
                        && s.shift_ppm_or_val.abs() <= 100_000.0
                        && (filt.is_empty()
                            || s.constant_or_range.to_ascii_uppercase().contains(&filt))
                }) {
                    let v = s.shift_ppm_or_val;
                    let grp = classify_calcheck_function(&s.constant_or_range);
                    by_group
                        .entry(grp)
                        .or_default()
                        .push((s.constant_or_range.clone(), v, v, v));
                }
            }

            let mut filter_hash = 0u64;
            for b in filt.bytes() {
                filter_hash = filter_hash.wrapping_mul(131).wrapping_add(b as u64);
            }
            let mode_salt: u64 = (u64::from(self.active_report_kind.is_cal_report()) << 1)
                ^ u64::from(self.plot_pct_of_spec);
            let y_unit = if self.plot_pct_of_spec { "% spec" } else { "ppm" };
            let y_axis_lbl = if self.plot_pct_of_spec {
                "Shift [% of Spec]"
            } else {
                "Shift [ppm]"
            };

            if by_group.is_empty() {
                let empty_h = crate::theme::resizable_chart_height(
                    ui,
                    "service_calcheck_drift_plot_empty",
                    140.0,
                    80.0,
                    600.0,
                );
                let avail_w = ui.available_width().max(200.0);
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_min_size(egui::vec2(avail_w - 26.0, empty_h));
                        ui.label(
                            RichText::new(format!(
                                "No shift data loaded for {active_section_prefix}. Run CAL_CHK, Read CAL_RPT? CHECK / CAL, Load Report .txt, or Load History CSV."
                            ))
                            .color(pal.text_muted),
                        );
                    });
                crate::theme::resizable_chart_handle(
                    ui,
                    "service_calcheck_drift_plot_empty",
                    140.0,
                    80.0,
                    600.0,
                    pal,
                );
            } else {
                for group in CalShiftFunctionGroup::ALL {
                    let Some(bar_items) = by_group.get(&group) else {
                        continue;
                    };
                    if bar_items.is_empty() {
                        continue;
                    }

                    let mut peak_abs: f64 = if self.plot_pct_of_spec { 100.0 } else { 1.0 };
                    let mut max_abs: f64 = 0.0;
                    for (_, latest, v_min, v_max) in bar_items {
                        if v_min.is_finite() {
                            peak_abs = peak_abs.max(v_min.abs());
                        }
                        if v_max.is_finite() {
                            peak_abs = peak_abs.max(v_max.abs());
                        }
                        if latest.is_finite() {
                            peak_abs = peak_abs.max(latest.abs());
                            max_abs = max_abs.max(latest.abs());
                        }
                    }
                    let y_std =
                        pandora_core::RangePointResult::nice_standard_symmetric_bound(peak_abs);
                    let static_y_bounds = (-y_std, y_std);

                    let mut single_bars: Vec<Bar> = Vec::with_capacity(bar_items.len());
                    let mut span_segments: Vec<([f64; 2], [f64; 2])> = Vec::new();
                    for (i, (name, latest, v_min, v_max)) in bar_items.iter().enumerate() {
                        let x = (i + 1) as f64;
                        let col = if self.plot_pct_of_spec {
                            if latest.abs() >= 100.0 {
                                pal.bad
                            } else if latest.abs() >= 75.0 {
                                pal.weak
                            } else {
                                pal.accent
                            }
                        } else if latest.abs() >= 100.0 {
                            pal.bad
                        } else if latest.abs() >= 50.0 {
                            pal.weak
                        } else {
                            pal.accent
                        };
                        let short_lbl = group.strip_prefix(name).to_string();
                        single_bars.push(
                            Bar::new(x, *latest)
                                .width(0.62)
                                .name(short_lbl)
                                .fill(col),
                        );
                        if (*v_max - *v_min).abs() > 1e-9 {
                            span_segments.push(([x, *v_min], [x, *v_max]));
                        }
                    }

                    let x_max = (single_bars.len().max(4) as f64) + 1.0;
                    let plot_id = group.plot_id();
                    let group_nonce = ((valid_hist.len() as u64) << 20)
                        ^ ((single_bars.len() as u64) << 8)
                        ^ (mode_salt << 4)
                        ^ filter_hash;
                    let bar_labels: Vec<String> = bar_items
                        .iter()
                        .map(|(n, _, _, _)| group.strip_prefix(n).to_string())
                        .collect();

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} ({} pts)",
                                group.title(),
                                bar_items.len()
                            ))
                            .size(13.8)
                            .strong()
                            .color(pal.table_chart_title),
                        );
                        draw_pill(
                            ui,
                            &format!("Max |shift|: {max_abs:.2} {y_unit}"),
                            if self.plot_pct_of_spec && max_abs >= 100.0 {
                                pal.bad
                            } else {
                                pal.text_primary
                            },
                            pal.card_alt_bg,
                        );
                    });
                    ui.add_space(2.0);

                    if self.show_tolerance_gauges && self.plot_pct_of_spec {
                        let gauge_items: Vec<(String, f64, String, String)> = bar_items
                            .iter()
                            .map(|(full_name, latest, _, _)| {
                                let short_lbl = group.strip_prefix(full_name).to_string();
                                let detail_row = active_parsed.and_then(|p| {
                                    p.shifts.iter().find(|s| s.constant_or_range == *full_name)
                                });
                                let shift_disp = detail_row
                                    .map(|r| {
                                        if !r.shift_display.is_empty() {
                                            r.shift_display.clone()
                                        } else {
                                            format!("{:+.2} ppm", r.shift_ppm)
                                        }
                                    })
                                    .unwrap_or_default();
                                let spec_disp = detail_row
                                    .map(|r| r.spec_text.clone())
                                    .unwrap_or_default();
                                (short_lbl, *latest, shift_disp, spec_disp)
                            })
                            .collect();
                        Self::render_tolerance_gauges_list(ui, pal, &gauge_items);
                        continue;
                    }

                    let chart_h = crate::theme::resizable_chart_height(
                        ui,
                        plot_id,
                        185.0,
                        110.0,
                        800.0,
                    );
                    let spec_ref = if self.plot_pct_of_spec {
                        Some(100.0)
                    } else {
                        None
                    };
                    let series_name = if self.active_report_kind.is_cal_report() {
                        format!("{} CAL Shift", group.short_code())
                    } else {
                        format!("{} CAL_CHK Shift", group.short_code())
                    };
                    crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                        let resp = crate::theme::interactive_plot(plot_id, group_nonce)
                            .height(chart_h)
                            .auto_bounds([false, false])
                            .y_grid_spacer(crate::theme::bounded_dynamic_y_grid_spacer(
                                chart_h, spec_ref,
                            ))
                            .y_axis_formatter(crate::theme::bounded_dynamic_y_axis_formatter(
                                spec_ref,
                            ))
                            .x_axis_label(format!("{} Constant / Range", group.short_code()))
                            .y_axis_label(y_axis_lbl)
                            .x_axis_formatter(move |mark, _range| {
                                let idx = mark.value.round() as isize - 1;
                                if (mark.value - mark.value.round()).abs() < 0.05
                                    && idx >= 0
                                    && (idx as usize) < bar_labels.len()
                                {
                                    bar_labels[idx as usize].clone()
                                } else {
                                    String::new()
                                }
                            })
                            .show(ui, |plot_ui| {
                                crate::theme::apply_time_plot_zoom_and_bounds(
                                    plot_ui,
                                    plot_id,
                                    group_nonce,
                                    (0.0, x_max),
                                    static_y_bounds,
                                    None,
                                    None,
                                );
                                plot_ui.hline(
                                    HLine::new(0.0)
                                        .color(pal.border_strong)
                                        .style(LineStyle::Dashed { length: 5.0 }),
                                );
                                if self.plot_pct_of_spec {
                                    plot_ui.hline(
                                        HLine::new(100.0)
                                            .name("+100% Spec Limit")
                                            .color(pal.bad)
                                            .width(1.6_f32)
                                            .style(LineStyle::Dashed { length: 6.0 }),
                                    );
                                    plot_ui.hline(
                                        HLine::new(-100.0)
                                            .name("-100% Spec Limit")
                                            .color(pal.bad)
                                            .width(1.6_f32)
                                            .style(LineStyle::Dashed { length: 6.0 }),
                                    );
                                }
                                plot_ui.bar_chart(BarChart::new(single_bars).name(series_name.clone()));
                                for (idx_s, (lo_pt, hi_pt)) in
                                    span_segments.into_iter().enumerate()
                                {
                                    let x = lo_pt[0];
                                    let cap_w = 0.18_f64;
                                    let mut line = Line::new(vec![lo_pt, hi_pt])
                                        .color(pal.text_primary)
                                        .width(1.8_f32);
                                    if idx_s == 0 {
                                        line = line.name("Min/Max History Span");
                                    }
                                    plot_ui.line(line);
                                    plot_ui.line(
                                        Line::new(vec![
                                            [x - cap_w, lo_pt[1]],
                                            [x + cap_w, lo_pt[1]],
                                        ])
                                        .color(pal.text_primary)
                                        .width(1.6_f32),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![
                                            [x - cap_w, hi_pt[1]],
                                            [x + cap_w, hi_pt[1]],
                                        ])
                                        .color(pal.text_primary)
                                        .width(1.6_f32),
                                    );
                                }
                            });
                        crate::theme::draw_plot_reset_zoom_button(
                            ui,
                            pal,
                            &resp.response,
                            plot_id,
                            group_nonce,
                        );
                        {
                            use crate::theme::LegendGlyph;
                            let entries = [
                                (LegendGlyph::ShadedBand(pal.accent), series_name.as_str()),
                                (LegendGlyph::SolidLine(pal.text_primary), "Min/Max History Span"),
                            ];
                            ui.add_space(2.0);
                            crate::theme::draw_external_legend(ui, pal, &entries);
                        }
                    });
                    crate::theme::resizable_chart_handle(ui, plot_id, 185.0, 110.0, 800.0, pal);
                }
            }
        });

        ui.add_space(10.0);

        // 3. History Records (full-width, vertically resizable) + Instrument Fault Queue Viewer below it
        let active_hist_rows = if self.active_report_kind.is_cal_report() {
            self.cal_history_rows.as_slice()
        } else {
            self.history_rows.as_slice()
        };
        let hist_title = if self.active_report_kind.is_cal_report() {
            format!(
                "Calibration Shifts History Records ({})",
                active_hist_rows.len()
            )
        } else {
            format!("CalCheck History Records ({})", active_hist_rows.len())
        };
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(hist_title)
                    .size(15.0)
                    .strong()
                    .color(pal.table_chart_title),
            );
            ui.add_space(4.0);
            let filt = self.constant_filter.trim().to_ascii_uppercase();
            let filtered: Vec<&CalCheckHistoryRow> = active_hist_rows
                .iter()
                .filter(|r| {
                    filt.is_empty() || r.constant_or_range.to_ascii_uppercase().contains(&filt)
                })
                .collect();

            use crate::grid::Grid;
            use std::hash::{Hash, Hasher};

            let ids: Vec<u64> = filtered
                .iter()
                .enumerate()
                .map(|(i, r)| {
                    let mut hasher = std::collections::hash_map::DefaultHasher::new();
                    r.captured_at_utc.hash(&mut hasher);
                    r.constant_or_range.hash(&mut hasher);
                    (i as u64).hash(&mut hasher);
                    hasher.finish()
                })
                .collect();

            let mut grid = Grid::new(
                ui,
                "calcheck_history_grid",
                &CALCHECK_HISTORY_HEADERS,
                ids,
                |r, c| Self::build_calcheck_history_cell(filtered[r], c).0,
            );
            grid.toolbar(ui);
            ui.add_space(2.0);

            let hist_h = crate::theme::resizable_chart_height(
                ui,
                "service_calcheck_history_table",
                240.0,
                100.0,
                900.0,
            );
            let avail_w = ui.available_width().max(500.0);
            let scroll_out = egui::ScrollArea::horizontal()
                .id_salt("calcheck_history_records_hscroll")
                .drag_to_scroll(false)
                .auto_shrink([false, true])
                .max_width(avail_w)
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .show(ui, |ui| {
                    let mut table = TableBuilder::new(ui)
                        .id_salt("calcheck_history_records_tbl")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(hist_h)
                        .max_scroll_height(hist_h)
                        .column(Column::initial((avail_w * 0.22).max(150.0)))
                        .column(Column::initial((avail_w * 0.16).max(110.0)))
                        .column(Column::initial((avail_w * 0.14).max(96.0)))
                        .column(Column::initial((avail_w * 0.12).max(84.0)))
                        .column(Column::remainder().at_least(160.0));

                    if let Some(target) = grid.scroll_target() {
                        table = table.scroll_to_row(target, None);
                    }

                    table
                        .header(22.0, |mut h| {
                            for (c, title) in CALCHECK_HISTORY_HEADERS.iter().enumerate() {
                                let resp = grid.column(&mut h, true, |ui| {
                                    ui.label(RichText::new(*title).strong());
                                });
                                grid.header(&resp, c);
                            }
                        })
                        .body(|body| {
                            body.rows(22.0, filtered.len(), |mut row| {
                                let r = row.index();
                                row.set_selected(grid.selected_row(r) || grid.is_all_selected());
                                for c in 0..CALCHECK_HISTORY_HEADERS.len() {
                                    let resp = grid.column(&mut row, false, |ui| {
                                        let (_, text) =
                                            Self::build_calcheck_history_cell(filtered[r], c);
                                        ui.label(RichText::new(text).monospace());
                                    });
                                    grid.cell(&resp, r, c);
                                }
                            });
                        })
                });

            let _ = crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out);
            crate::theme::resizable_chart_handle(
                ui,
                "service_calcheck_history_table",
                240.0,
                100.0,
                900.0,
                pal,
            );
        });

        ui.add_space(10.0);

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Instrument Fault Queue Viewer ({})",
                        self.fault_queue_log.len()
                    ))
                    .size(15.0)
                    .strong()
                    .color(pal.table_chart_title),
                );
                if let Some((code, ref f)) = self.last_self_test {
                    let real_f = f
                        .iter()
                        .filter(|(c, e)| {
                            pandora_instruments::classify_instrument_diagnostic(*c, e, None)
                                .severity
                                .is_fault()
                        })
                        .count();
                    let info_f = f.len().saturating_sub(real_f);
                    let pill_txt = if info_f > 0 {
                        format!("*TST? / DIAG = {code} ({real_f} faults, {info_f} INFO)")
                    } else {
                        format!("*TST? / DIAG = {code} ({real_f} faults)")
                    };
                    let pill_ok = real_f == 0 && (code == 0 || info_f > 0);
                    draw_pill(
                        ui,
                        &pill_txt,
                        Color32::WHITE,
                        if pill_ok { pal.good } else { pal.bad },
                    );
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !self.fault_queue_log.is_empty() && ui.button("Clear").clicked() {
                        self.fault_queue_log.clear();
                    }
                });
            });
            ui.add_space(4.0);

            let fault_h = crate::theme::resizable_chart_height(
                ui,
                "service_fault_queue_table",
                140.0,
                60.0,
                800.0,
            );
            let avail_w = ui.available_width().max(500.0);
            if self.fault_queue_log.is_empty() {
                Frame::NONE
                    .fill(pal.card_alt_bg)
                    .stroke(Stroke::new(1.0_f32, pal.border))
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_min_size(egui::vec2((avail_w - 22.0).max(200.0), fault_h));
                        ui.label(
                            RichText::new("No faults queued (`FAULT?` returned `0`).")
                                .color(pal.text_muted),
                        );
                    });
            } else {
                const FAULT_HEADERS: [&str; 4] =
                    ["Timestamp", "Severity", "Code", "EXPLAIN? Description"];
                let fault_ids: Vec<u64> = (0..self.fault_queue_log.len() as u64).collect();
                let fault_log = &self.fault_queue_log;
                let mut fault_grid = crate::grid::Grid::new(
                    ui,
                    "calcheck_fault_queue_grid",
                    &FAULT_HEADERS,
                    fault_ids,
                    |r, c| {
                        let (ts, code, expl) = &fault_log[r];
                        let notice =
                            pandora_instruments::classify_instrument_diagnostic(*code, expl, None);
                        match c {
                            0 => crate::grid::Cell::text(ts),
                            1 => crate::grid::Cell::text(notice.severity.label()),
                            2 => crate::grid::Cell::number(code.to_string(), *code as f64, ""),
                            _ => crate::grid::Cell::text(expl),
                        }
                    },
                );
                let scroll_out = egui::ScrollArea::horizontal()
                    .id_salt("calcheck_fault_queue_hscroll")
                    .drag_to_scroll(false)
                    .auto_shrink([false, true])
                    .max_width(avail_w)
                    .scroll_bar_visibility(
                        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded,
                    )
                    .show(ui, |ui| {
                        let mut table = TableBuilder::new(ui)
                            .id_salt("calcheck_fault_queue_tbl")
                            .striped(true)
                            .resizable(true)
                            .min_scrolled_height(fault_h)
                            .max_scroll_height(fault_h)
                            .column(Column::initial((avail_w * 0.19).max(145.0)))
                            .column(Column::initial(64.0))
                            .column(Column::initial((avail_w * 0.09).max(64.0)))
                            .column(Column::remainder().at_least(200.0));
                        if let Some(target) = fault_grid.scroll_target() {
                            table = table.scroll_to_row(target, None);
                        }
                        table
                            .header(22.0, |mut h| {
                                for (c, title) in FAULT_HEADERS.iter().enumerate() {
                                    let resp = fault_grid.column(&mut h, true, |ui| {
                                        ui.label(RichText::new(*title).strong());
                                    });
                                    fault_grid.header(&resp, c);
                                }
                            })
                            .body(|body| {
                                body.rows(22.0, fault_log.len(), |mut row| {
                                    let r = row.index();
                                    row.set_selected(
                                        fault_grid.selected_row(r) || fault_grid.is_all_selected(),
                                    );
                                    let (ts, code, expl) = &fault_log[r];
                                    let notice =
                                        pandora_instruments::classify_instrument_diagnostic(
                                            *code, expl, None,
                                        );
                                    let sev_col = match notice.severity {
                                        pandora_instruments::DiagnosticSeverity::Info => pal.accent,
                                        pandora_instruments::DiagnosticSeverity::Warn => pal.weak,
                                        pandora_instruments::DiagnosticSeverity::Fault => pal.bad,
                                    };
                                    let r0 = fault_grid.column(&mut row, false, |ui| {
                                        ui.monospace(ts);
                                    });
                                    fault_grid.cell(&r0, r, 0);
                                    let r1 = fault_grid.column(&mut row, false, |ui| {
                                        ui.label(
                                            RichText::new(notice.severity.label())
                                                .monospace()
                                                .strong()
                                                .color(sev_col),
                                        );
                                    });
                                    fault_grid.cell(&r1, r, 1);
                                    let r2 = fault_grid.column(&mut row, false, |ui| {
                                        ui.label(
                                            RichText::new(code.to_string())
                                                .monospace()
                                                .strong()
                                                .color(sev_col),
                                        );
                                    });
                                    fault_grid.cell(&r2, r, 2);
                                    let r3 = fault_grid.column(&mut row, false, |ui| {
                                        ui.label(expl);
                                    });
                                    fault_grid.cell(&r3, r, 3);
                                });
                            });
                    });
                let _ = fault_grid.finish(ui, scroll_out.inner_rect);
            }
            crate::theme::resizable_chart_handle(
                ui,
                "service_fault_queue_table",
                140.0,
                60.0,
                800.0,
                pal,
            );

            let active_raw_summary = if self.active_report_kind.is_cal_report() {
                self.last_cal_report.as_ref()
            } else {
                self.last_calcheck.as_ref()
            };
            if let Some(cc) = active_raw_summary {
                if !cc.raw_report.trim().is_empty() {
                    ui.add_space(8.0);
                    let hdr = if cc.report_title.trim().is_empty() {
                        "Raw CAL_RPT? Output".to_string()
                    } else {
                        format!("Raw Output — {}", cc.report_title.trim())
                    };
                    egui::CollapsingHeader::new(RichText::new(hdr).strong())
                        .id_salt("svc_raw_cal_rpt")
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if let Some(ref tp) = cc.report_txt_path {
                                ui.horizontal_wrapped(|ui| {
                                    ui.monospace(tp.display().to_string());
                                    if tp.exists() && ui.button("Open .txt").clicked() {
                                        open_file_in_os(tp);
                                    }
                                });
                            }
                            let raw_h = crate::theme::resizable_chart_height(
                                ui,
                                "service_raw_cal_rpt_view",
                                240.0,
                                100.0,
                                1000.0,
                            );
                            let raw_w = ui.available_width().max(240.0);
                            Frame::NONE
                                .fill(pal.readout_bg)
                                .stroke(Stroke::new(1.0_f32, pal.border))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.set_width((raw_w - 18.0).max(200.0));
                                    egui::ScrollArea::both()
                                        .id_salt("svc_raw_cal_rpt_scroll")
                                        .auto_shrink([false, false])
                                        .min_scrolled_height(raw_h)
                                        .max_height(raw_h)
                                        .show(ui, |ui| {
                                            ui.set_min_width((raw_w - 28.0).max(200.0));
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&cc.raw_report)
                                                        .monospace()
                                                        .size(11.5),
                                                )
                                                .extend()
                                                .selectable(true),
                                            );
                                        });
                                });
                            crate::theme::resizable_chart_handle(
                                ui,
                                "service_raw_cal_rpt_view",
                                240.0,
                                100.0,
                                1000.0,
                                pal,
                            );
                        });
                }
            }
        });
    }

    pub fn build_calcheck_history_cell(
        r: &CalCheckHistoryRow,
        col: usize,
    ) -> (crate::grid::Cell, String) {
        use crate::grid::Cell;
        match col {
            0 => (Cell::text(&r.captured_at_utc), r.captured_at_utc.clone()),
            1 => (
                Cell::text(&r.constant_or_range),
                r.constant_or_range.clone(),
            ),
            2 => {
                let (shift_s, unit) = if r.shift_ppm_or_val.abs() >= 1_000.0 {
                    (format!("{:+.4} %", r.shift_ppm_or_val / 10_000.0), "%")
                } else {
                    (format!("{:+.4} ppm", r.shift_ppm_or_val), "ppm")
                };
                let raw_val = if unit == "%" {
                    r.shift_ppm_or_val / 10_000.0
                } else {
                    r.shift_ppm_or_val
                };
                (Cell::number(&shift_s, raw_val, unit), shift_s)
            }
            3 => {
                let temp_s = if r.cal_temp_c.is_finite() {
                    format!("{:.2}", r.cal_temp_c)
                } else {
                    "—".to_string()
                };
                let cell = if r.cal_temp_c.is_finite() {
                    Cell::number(&temp_s, r.cal_temp_c, "°C")
                } else {
                    Cell::empty(&temp_s)
                };
                (cell, temp_s)
            }
            4 => {
                let days_s = r.cal_days.to_string();
                (Cell::number(&days_s, r.cal_days as f64, "days"), days_s)
            }
            _ => (Cell::empty(""), String::new()),
        }
    }
}

pub const CALCHECK_HISTORY_HEADERS: [&str; 5] =
    ["Captured UTC", "Constant", "Shift", "Temp °C", "CAL_DAYS"];

type SuncalPendingSlot = std::sync::Arc<
    std::sync::Mutex<Option<Result<pandora_analysis::gum_mc::SuncalHostArtifacts, String>>>,
>;

#[cfg(test)]
const TEST_MARK_POSITIONS: &str = "linearity_test_mark_positions";
#[cfg(test)]
const TEST_TABLE_SCROLL: &str = "linearity_test_table_scroll";

/// Stable keys for the sweep rows: step number and capture time, never the row position.
pub fn linearity_row_keys(records: &[LinearityPointRecord]) -> Vec<RecordKey> {
    separate_repeated_keys(
        records
            .iter()
            .map(|r| {
                row_key(
                    "linearity",
                    r.step_index as u64,
                    r.completed_at.timestamp_micros(),
                )
            })
            .collect(),
    )
}

/// Row positions ordered by nominal setpoint (stable for equal setpoints): the order the sweep
/// curve is drawn and smoothed in.
pub fn linearity_plot_order(records: &[LinearityPointRecord]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..records.len()).collect();
    order.sort_by(|&a, &b| records[a].nominal.total_cmp(&records[b].nominal));
    order
}

/// Self-contained UI panel for DUT Linearity (`-FS..+FS`) and AC Flatness sweeps,
/// supporting multi-meter fleets (up to 8 HP 3458A DMMs), human-readable range selection,
/// Pre-Sweep `ACAL`, `±1σ` repeatability error bars, physical `-FS..+FS` X-axis, full-viewport
/// resizable chart/table split, THP environment logging, and vector chart `.pdf` / `.csv` / `.dsv` export.
#[derive(Debug, Clone)]
pub struct LinearitySweepPanel {
    pub sweep: LinearitySweepConfig,
    pub aux_forms: Vec<EndpointFormState>,
    pub show_aux_meters_drawer: bool,
    pub records: Vec<LinearityPointRecord>,
    pub running: bool,
    pub plot_raw_error_instead_of_inl: bool,
    pub plot_x_pct_fs: bool,
    pub show_error_bars: bool,
    pub custom_y_bounds: bool,
    pub y_min_ppm: f64,
    pub y_max_ppm: f64,
    pub reset_bounds_nonce: u64,
    pub status_banner: Option<(bool, String, Option<PathBuf>)>,
    /// Row selected by clicking a plot mark or a table row; follows live data when not pinned.
    pub link: RowLink,
    pub suncal_reports: std::collections::BTreeMap<usize, (PathBuf, PathBuf)>,
    pub suncal_pending: Option<(usize, SuncalPendingSlot)>,
    pub last_table_panel_rect: Option<egui::Rect>,
    /// Number of prior records preserved at the start of an active rerun when `keep_data_on_reruns` is ON.
    pub(crate) rerun_base_len: usize,
    /// Mirrors `Cal5700App::novice_mode` to hide advanced sweep controls while keeping Export Data accessible.
    pub novice_mode: bool,
    /// User-editable base file name (without extension) for Linearity PDF/CSV/DSV/RAW exports.
    pub export_filename: String,
}

impl Default for LinearitySweepPanel {
    fn default() -> Self {
        Self {
            sweep: LinearitySweepConfig::default(),
            aux_forms: Vec::new(),
            show_aux_meters_drawer: false,
            records: Vec::new(),
            running: false,
            plot_raw_error_instead_of_inl: false,
            plot_x_pct_fs: false,
            show_error_bars: true,
            custom_y_bounds: false,
            y_min_ppm: -0.25,
            y_max_ppm: 0.25,
            reset_bounds_nonce: 0,
            status_banner: None,
            link: RowLink::default(),
            suncal_reports: std::collections::BTreeMap::new(),
            suncal_pending: None,
            last_table_panel_rect: None,
            rerun_base_len: 0,
            novice_mode: false,
            export_filename: crate::panels::export_data::DEFAULT_LINEARITY_EXPORT_NAME.to_string(),
        }
    }
}

fn range_presets_for(
    func: &str,
    is_datron: bool,
    is_fluke_5440: bool,
) -> &'static [(&'static str, &'static str, f64, &'static str)] {
    if is_fluke_5440 {
        return &[
            ("220 mV [Divider, DIVY]", "DIV220MV", 0.2, "V"),
            ("2.2 V [Divider, DIVY]", "DIV2.2V", 2.0, "V"),
            ("11 V [±10 V FS]", "DC11V", 10.0, "V"),
            ("22 V [±20 V FS]", "DC22V", 20.0, "V"),
            ("275 V [±250 V FS]", "DC275V", 250.0, "V"),
            ("1100 V [±1000 V FS]", "DC1100V", 1000.0, "V"),
        ];
    }
    match (is_datron, func) {
        (false, "DCV") => &[
            ("220 mV (DC220MV)", "DC220MV", 0.2, "V"),
            ("2.2 V (DC2.2V)", "DC2.2V", 2.0, "V"),
            ("11 V (±10 V FS)", "DC11V", 10.0, "V"),
            ("22 V (DC22V)", "DC22V", 20.0, "V"),
            ("220 V (DC220V)", "DC220V", 200.0, "V"),
            ("1100 V (±1000 V FS)", "DC1100V", 1000.0, "V"),
        ],
        (false, "ACV") => &[
            ("2.2 mV (AC2.2MV)", "AC2.2MV", 0.002, "V"),
            ("22 mV (AC22MV)", "AC22MV", 0.02, "V"),
            ("220 mV (AC220MV)", "AC220MV", 0.2, "V"),
            ("2.2 V (AC2.2V)", "AC2.2V", 2.0, "V"),
            ("22 V (10 V FS)", "AC22V", 10.0, "V"),
            ("220 V (100 V FS)", "AC220V", 100.0, "V"),
            ("1100 V (700 V FS)", "AC1100V", 700.0, "V"),
        ],
        (false, "OHM") => &[
            ("10 Ω (OHM10)", "OHM10", 10.0, "OHM"),
            ("100 Ω (OHM100)", "OHM100", 100.0, "OHM"),
            ("1 kΩ (OHM1K)", "OHM1K", 1_000.0, "OHM"),
            ("10 kΩ (OHM10K)", "OHM10K", 10_000.0, "OHM"),
            ("100 kΩ (OHM100K)", "OHM100K", 100_000.0, "OHM"),
            ("1 MΩ (OHM1M)", "OHM1M", 1_000_000.0, "OHM"),
            ("10 MΩ (OHM10M)", "OHM10M", 10_000_000.0, "OHM"),
            ("100 MΩ (OHM100M)", "OHM100M", 100_000_000.0, "OHM"),
        ],
        (false, "DCI") => &[
            ("220 µA (DC220UA)", "DC220UA", 0.0002, "A"),
            ("2.2 mA (DC2.2MA)", "DC2.2MA", 0.002, "A"),
            ("22 mA (±10 mA FS)", "DC22MA", 0.01, "A"),
            ("220 mA (±100 mA FS)", "DC220MA", 0.1, "A"),
            ("2.2 A (±1 A FS)", "DC2.2A", 1.0, "A"),
        ],
        (false, _) => &[
            ("220 µA (AC220UA)", "AC220UA", 0.0002, "A"),
            ("2.2 mA (AC2.2MA)", "AC2.2MA", 0.002, "A"),
            ("22 mA (10 mA FS)", "AC22MA", 0.01, "A"),
            ("220 mA (100 mA FS)", "AC220MA", 0.1, "A"),
            ("2.2 A (1 A FS)", "AC2.2A", 1.0, "A"),
        ],
        (true, "DCV") => &[
            ("100 µV", "R1", 100e-6, "V"),
            ("1 mV", "R2", 1e-3, "V"),
            ("10 mV", "R3", 10e-3, "V"),
            ("100 mV", "R4", 0.1, "V"),
            ("1 V", "R5", 1.0, "V"),
            ("10 V", "R6", 10.0, "V"),
            ("100 V", "R7", 100.0, "V"),
            ("1000 V", "R8", 1000.0, "V"),
        ],
        (true, "ACV") => &[
            ("1 mV (R2)", "R2", 0.001, "V"),
            ("10 mV (R3)", "R3", 0.01, "V"),
            ("100 mV (R4)", "R4", 0.1, "V"),
            ("1 V (R5)", "R5", 1.0, "V"),
            ("10 V (R6)", "R6", 10.0, "V"),
            ("100 V (R7)", "R7", 100.0, "V"),
            ("700 V / 1 kV (R8)", "R8", 700.0, "V"),
        ],
        (true, "OHM") => &[
            ("10 Ω (R1)", "R1", 10.0, "OHM"),
            ("100 Ω (R2)", "R2", 100.0, "OHM"),
            ("1 kΩ (R3)", "R3", 1_000.0, "OHM"),
            ("10 kΩ (R4)", "R4", 10_000.0, "OHM"),
            ("100 kΩ (R5)", "R5", 100_000.0, "OHM"),
            ("1 MΩ (R6)", "R6", 1_000_000.0, "OHM"),
            ("10 MΩ (R7)", "R7", 10_000_000.0, "OHM"),
            ("100 MΩ (R8)", "R8", 100_000_000.0, "OHM"),
        ],
        (true, _) => &[
            ("100 µA (R1)", "R1", 0.0001, "A"),
            ("1 mA (R2)", "R2", 0.001, "A"),
            ("10 mA (R3)", "R3", 0.01, "A"),
            ("100 mA (R4)", "R4", 0.1, "A"),
            ("1 A (R5)", "R5", 1.0, "A"),
        ],
    }
}

fn smooth_series(pts: &[[f64; 2]], win: usize) -> Vec<[f64; 2]> {
    let w = win.max(1);
    if w <= 1 || pts.len() < 3 {
        return pts.to_vec();
    }
    let half = w / 2;
    pts.iter()
        .enumerate()
        .map(|(i, p)| {
            let lo = i.saturating_sub(half);
            let hi = (i + half + 1).min(pts.len());
            let slice = &pts[lo..hi];
            let mean_y = slice.iter().map(|q| q[1]).sum::<f64>() / (slice.len() as f64);
            [p[0], mean_y]
        })
        .collect()
}

impl LinearitySweepPanel {
    /// Re-finds the selected row after `records` changed. A pinned row that is gone returns the
    /// selection to following live data.
    pub fn sync_link(&mut self) {
        self.link.sync(linearity_row_keys(&self.records));
    }

    /// Row currently selected (clicked in the plot or the table), if any.
    pub fn selected_record_idx(&self) -> Option<usize> {
        self.link.selected()
    }

    pub fn on_point_completed(&mut self, record: LinearityPointRecord) {
        self.records.push(record);
        let base = self.rerun_base_len.min(self.records.len());
        compute_best_fit_inl_ppm_fs(&mut self.records[base..], self.sweep.full_scale_value);
        self.sync_link();
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    pub fn on_sweep_completed(&mut self, mut records: Vec<LinearityPointRecord>, aborted: bool) {
        compute_best_fit_inl_ppm_fs(&mut records, self.sweep.full_scale_value);
        let run_count = records.len();
        if self.sweep.keep_data_on_reruns && self.rerun_base_len > 0 {
            let base = self.rerun_base_len.min(self.records.len());
            self.records.truncate(base);
            self.records.extend(records);
        } else {
            self.records = records;
        }
        self.rerun_base_len = 0;
        self.sync_link();
        self.running = false;
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
        self.status_banner = Some((
            !aborted,
            if aborted {
                format!(
                    "Linearity sweep aborted ({run_count} new pts, {} total).",
                    self.records.len()
                )
            } else {
                format!(
                    "Linearity sweep completed ({run_count} new pts, {} total).",
                    self.records.len()
                )
            },
            None,
        ));
    }

    fn apply_function_defaults(
        &mut self,
        func: &str,
        is_datron: bool,
        primary_dmm: pandora_core::PrimaryReferenceDmm,
    ) {
        self.sweep.function = func.to_string();
        self.sweep.dmm_range_override = None;
        if matches!(func, "OHM" | "DCI") {
            self.sweep.ref_meter = LinearityRefMeter::from_primary_dmm(primary_dmm);
        }
        if primary_dmm == pandora_core::PrimaryReferenceDmm::Hp3458A {
            self.sweep.pre_acal = LinearityPreAcal::Dcv;
        } else {
            self.sweep.pre_acal = LinearityPreAcal::Off;
        }
        match func {
            "DCV" => {
                self.sweep.range_token = if is_datron { "R6" } else { "DC11V" }.to_string();
                self.sweep.full_scale_value = 10.0;
                self.sweep.unit = "V".to_string();
                self.sweep.freq_hz = 0.0;
                self.sweep.start_pct_fs = -110.0;
                self.sweep.stop_pct_fs = 110.0;
            }
            "ACV" => {
                self.sweep.range_token = if is_datron { "R6" } else { "AC22V" }.to_string();
                self.sweep.full_scale_value = 10.0;
                self.sweep.unit = "V".to_string();
                self.sweep.freq_hz = 1_000.0;
                self.sweep.start_pct_fs = 10.0;
                self.sweep.stop_pct_fs = 100.0;
            }
            "OHM" => {
                self.sweep.range_token = if is_datron { "R4" } else { "OHM10K" }.to_string();
                self.sweep.full_scale_value = 10_000.0;
                self.sweep.unit = "OHM".to_string();
                self.sweep.freq_hz = 0.0;
                self.sweep.start_pct_fs = 10.0;
                self.sweep.stop_pct_fs = 100.0;
            }
            "DCI" => {
                self.sweep.range_token = if is_datron { "R3" } else { "DC22MA" }.to_string();
                self.sweep.full_scale_value = 0.01;
                self.sweep.unit = "A".to_string();
                self.sweep.freq_hz = 0.0;
                self.sweep.start_pct_fs = -110.0;
                self.sweep.stop_pct_fs = 110.0;
            }
            "ACI" => {
                self.sweep.range_token = if is_datron { "R3" } else { "AC22MA" }.to_string();
                self.sweep.full_scale_value = 0.01;
                self.sweep.unit = "A".to_string();
                self.sweep.freq_hz = 1_000.0;
                self.sweep.start_pct_fs = 10.0;
                self.sweep.stop_pct_fs = 100.0;
            }
            _ => {}
        }
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_linearity_only(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &mut RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
        meter_5790a_state: Option<&Fluke5790ALiveState>,
        is_busy: bool,
        campaign_paused: bool,
    ) {
        self.show(
            ui,
            pal,
            config,
            channels,
            calibrator_state,
            meter_state,
            meter_5790a_state,
            is_busy,
            campaign_paused,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &mut RunConfiguration,
        _channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
        meter_5790a_state: Option<&Fluke5790ALiveState>,
        is_busy: bool,
        campaign_paused: bool,
    ) {
        let is_datron = config.calibrator_family.is_datron();
        let is_fluke_5440 = config.calibrator_family.is_fluke_5440();
        if is_fluke_5440 && !self.sweep.function.eq_ignore_ascii_case("DCV") {
            self.apply_function_defaults("DCV", false, config.primary_dmm);
        }
        if is_datron && self.sweep.range_token == "DC11V" {
            self.sweep.range_token = "R6".to_string();
        }
        if !is_datron && self.sweep.range_token == "R6" {
            self.sweep.range_token = "DC11V".to_string();
        }

        let mut clear_banner = false;
        if let Some((ok, ref msg, ref opt_path)) = self.status_banner {
            let border = if ok { pal.good } else { pal.weak };
            Frame::NONE
                .fill(border.gamma_multiply(if pal.is_dark { 0.16 } else { 0.11 }))
                .stroke(Stroke::new(1.2_f32, border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "LINEARITY SWEEP", Color32::WHITE, border);
                        ui.label(RichText::new(msg).strong().color(pal.text_primary));
                        if let Some(ref p) = opt_path {
                            if p.exists() && ui.button("Open File").clicked() {
                                open_file_in_os(p);
                            }
                        }
                        if ui.button("Dismiss").clicked() {
                            clear_banner = true;
                        }
                    });
                });
            ui.add_space(6.0);
        }
        if clear_banner {
            self.status_banner = None;
        }

        // 1. Compact Sweep Configuration & Multi-Meter Fleet Bar
        let can_use_5790a = matches!(self.sweep.function.as_str(), "DCV" | "ACV" | "ACI");
        if !can_use_5790a {
            self.sweep.ref_meter = LinearityRefMeter::from_primary_dmm(config.primary_dmm);
        } else if !config.has_reference_dmm() && config.meter_5790a_endpoint.is_some() {
            self.sweep.ref_meter = LinearityRefMeter::Fluke5790A;
        }

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Function:").strong());
                crate::theme::combo_box("lin_fn_dropdown")
                    .selected_text(self.sweep.function.as_str())
                    .width(74.0)
                    .show_ui(ui, |ui| {
                        for f in ["DCV", "ACV", "OHM", "DCI", "ACI"] {
                            let active = self.sweep.function.eq_ignore_ascii_case(f);
                            let supported = !is_fluke_5440 || f == "DCV";
                            if ui
                                .add_enabled(supported, egui::Button::new(f).selected(active))
                                .on_disabled_hover_text(
                                    "Fluke 5440A/B is a DC Voltage calibrator (DCV only)",
                                )
                                .clicked()
                                && !active
                            {
                                self.apply_function_defaults(f, is_datron, config.primary_dmm);
                                self.sweep.source_digits = 6.5;
                            }
                        }
                    });
                ui.separator();

                // Reference Meter Selector (#9: Primary Reference DMM vs Fluke 5790A when DCV / ACV / ACI)
                ui.label(RichText::new("Reference Meter:").strong());
                if can_use_5790a {
                    crate::theme::combo_box("lin_ref_meter_sel")
                        .selected_text(self.sweep.ref_meter.label())
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for rm in LinearityRefMeter::ALL {
                                let enabled = match rm {
                                    LinearityRefMeter::Hp3458A => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Hp3458A
                                    }
                                    LinearityRefMeter::Datron1271 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Datron1271
                                    }
                                    LinearityRefMeter::Datron1281 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Datron1281
                                    }
                                    LinearityRefMeter::Datron4950 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Datron4950
                                    }
                                    LinearityRefMeter::Fluke8508a => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Fluke8508a
                                    }
                                    LinearityRefMeter::Keithley2001 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Keithley2001
                                    }
                                    LinearityRefMeter::Keithley2002 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Keithley2002
                                    }
                                    LinearityRefMeter::Hp34420a => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Hp34420a
                                    }
                                    LinearityRefMeter::Keithley182 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Keithley182
                                    }
                                    LinearityRefMeter::Keithley2182 => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::Keithley2182
                                    }
                                    LinearityRefMeter::SiglentSdm3065x => {
                                        config.has_reference_dmm()
                                            && config.primary_dmm
                                                == pandora_core::PrimaryReferenceDmm::SiglentSdm3065x
                                    }
                                    LinearityRefMeter::Fluke5790A => {
                                        config.meter_5790a_endpoint.is_some()
                                    }
                                };
                                let hover = if rm == LinearityRefMeter::Fluke5790A {
                                    "Fluke 5790A / 5790B is disabled in '1. Bench Connection'"
                                } else {
                                    "Select this instrument as Primary DMM in '1. Bench Connection'"
                                };
                                if ui
                                    .add_enabled(
                                        enabled,
                                        egui::Button::new(rm.label())
                                            .selected(self.sweep.ref_meter == rm),
                                    )
                                    .on_disabled_hover_text(hover)
                                    .clicked()
                                    && self.sweep.ref_meter != rm
                                {
                                    self.sweep.ref_meter = rm;
                                    self.sweep.dmm_range_override = None;
                                }
                            }
                        });
                } else {
                    draw_pill(
                        ui,
                        config.primary_dmm.label(),
                        pal.accent_fg(),
                        pal.accent_soft_bg,
                    );
                }

                ui.separator();
                ui.label(RichText::new("Cal Range:").strong());
                let presets = range_presets_for(&self.sweep.function, is_datron, is_fluke_5440);
                let cur_range_lbl = presets
                    .iter()
                    .find(|(_, tok, _, _)| *tok == self.sweep.range_token)
                    .map(|(lbl, _, _, _)| (*lbl).to_string())
                    .unwrap_or_else(|| {
                        format!(
                            "{} [{} {}]",
                            self.sweep.range_token, self.sweep.full_scale_value, self.sweep.unit
                        )
                    });
                crate::theme::combo_box("linearity_range_dropdown")
                    .selected_text(cur_range_lbl)
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for &(lbl, tok, fs_v, u_str) in presets {
                            let selected = self.sweep.range_token == tok;
                            if ui.selectable_label(selected, lbl).clicked() {
                                self.sweep.range_token = tok.to_string();
                                self.sweep.full_scale_value = fs_v;
                                self.sweep.unit = u_str.to_string();
                                if is_fluke_5440 {
                                    self.sweep.fluke_5440_divider_mode = tok.starts_with("DIV");
                                }
                                self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                            }
                        }
                    });
                if is_fluke_5440 {
                    let peak_v = self.sweep.full_scale_value.abs()
                        * self
                            .sweep
                            .start_pct_fs
                            .abs()
                            .max(self.sweep.stop_pct_fs.abs())
                        / 100.0;
                    let div_allowed =
                        peak_v <= pandora_instruments::FLUKE_5440B_DIVIDER_MAX_VOLTS + 1e-9;
                    if !div_allowed {
                        self.sweep.fluke_5440_divider_mode = false;
                    }
                    ui.add_enabled(
                        div_allowed,
                        egui::Checkbox::new(
                            &mut self.sweep.fluke_5440_divider_mode,
                            "5440B Divider [DIVY, ≤ 2.2 V]",
                        ),
                    )
                    .on_hover_text(
                        "Enables the Fluke 5440A/B internal precision voltage divider (DIVY) on the \
                         front-panel DIVIDED OUTPUT posts (0–220 mV and 0.22–2.2 V ranges; prompts \
                         a wiring gate before sweep start).",
                    )
                    .on_disabled_hover_text(
                        "Fluke 5440A/B DIVIDED OUTPUT (DIVY) is hardware-limited to ±2.2 V. \
                         Select the 220 mV or 2.2 V range (peak ≤ 2.2 V) to use Divider mode; \
                         the 11 V range uses the normal OUTPUT terminals.",
                    );
                } else {
                    ui.checkbox(
                        &mut self.sweep.range_lock,
                        if is_datron { "Fixed Range" } else { "Range Lock" },
                    );
                }

                ui.separator();
                ui.label(RichText::new("Meter Range:").strong());
                let cal_fn_for_mtr = match self.sweep.function.to_ascii_uppercase().as_str() {
                    "ACV" => CalFunction::AcVolts,
                    "OHM" => CalFunction::Resistance4W,
                    "DCI" => CalFunction::DcCurrent,
                    "ACI" => CalFunction::AcCurrent,
                    _ => CalFunction::DcVolts,
                };
                if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                    let sel_mtr = self
                        .sweep
                        .dmm_range_override
                        .map(format_5790a_range_label)
                        .unwrap_or_else(|| "Auto".to_string());
                    crate::theme::combo_box("lin_5790a_rng_ovr")
                        .selected_text(sel_mtr)
                        .width(110.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.sweep.dmm_range_override,
                                None,
                                "Auto",
                            );
                            for &(rv, lbl) in FLUKE_5790A_RANGE_LABELS {
                                ui.selectable_value(
                                    &mut self.sweep.dmm_range_override,
                                    Some(rv),
                                    lbl,
                                );
                            }
                        });
                    crate::theme::combo_box("lin_5790a_input")
                        .selected_text(self.sweep.meter_5790a_input.label())
                        .width(86.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.sweep.meter_5790a_input,
                                Meter5790AInputChoice::Input1,
                                "INPUT 1 (Type-N)",
                            );
                            ui.selectable_value(
                                &mut self.sweep.meter_5790a_input,
                                Meter5790AInputChoice::Input2,
                                "INPUT 2 (Posts)",
                            );
                        });
                    ui.checkbox(&mut self.sweep.meter_5790a_ext_guard, "Ext Guard");
                    ui.checkbox(&mut self.sweep.meter_5790a_hires, "HIRES");
                } else {
                    let active_dmm = config.primary_dmm;
                    let dmm_ranges =
                        pandora_core::dmm_ranges_for_function(active_dmm, cal_fn_for_mtr);
                    let sel_mtr = self
                        .sweep
                        .dmm_range_override
                        .map(|rv| {
                            dmm_ranges
                                .iter()
                                .find(|(r, _)| (*r - rv).abs() <= r.abs().max(1e-12) * 1e-4)
                                .map(|(_, lbl)| lbl.clone())
                                .unwrap_or_else(|| format_3458a_range_label(cal_fn_for_mtr, rv))
                        })
                        .unwrap_or_else(|| "Auto-lock FS".to_string());
                    crate::theme::combo_box("lin_dmm_rng_ovr")
                        .selected_text(sel_mtr)
                        .width(120.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.sweep.dmm_range_override,
                                None,
                                "Auto-lock FS",
                            );
                            for (rv, rlbl) in &dmm_ranges {
                                ui.selectable_value(
                                    &mut self.sweep.dmm_range_override,
                                    Some(*rv),
                                    rlbl,
                                );
                            }
                        });
                }

                ui.separator();
                ui.label("Source Digits:");
                crate::theme::combo_box("lin_src_dig")
                    .selected_text(format!("{:.1}", self.sweep.source_digits))
                    .width(56.0)
                    .show_ui(ui, |ui| {
                        for d in [4.5_f32, 5.5, 6.5, 7.5, 8.5] {
                            ui.selectable_value(
                                &mut self.sweep.source_digits,
                                d,
                                format!("{d:.1}"),
                            );
                        }
                    });
                ui.separator();
                ui.label("FS:");
                let max_fs = match self.sweep.function.as_str() {
                    "ACV" => 700.0,
                    "OHM" => 1.0e9,
                    "DCI" | "ACI" => 1.05,
                    _ => 1000.0,
                };
                if self.sweep.full_scale_value > max_fs {
                    self.sweep.full_scale_value = max_fs;
                }
                ui.add(
                    egui::DragValue::new(&mut self.sweep.full_scale_value)
                        .speed(0.1)
                        .range(1e-7..=max_fs)
                        .max_decimals(7),
                );
                ui.monospace(pandora_instruments::units::display_unit_symbol(
                    &self.sweep.unit,
                ));
                if self.sweep.function == "ACV" || self.sweep.function == "ACI" {
                    ui.label("Freq:");
                    ui.add(
                        egui::DragValue::new(&mut self.sweep.freq_hz)
                            .speed(10.0)
                            .range(10.0..=1_000_000.0)
                            .suffix(" Hz"),
                    );
                }

                if self.sweep.ref_meter != LinearityRefMeter::Fluke5790A
                    && config.primary_dmm == pandora_core::PrimaryReferenceDmm::Hp3458A
                {
                    if self.sweep.pre_acal == LinearityPreAcal::Selfcal {
                        self.sweep.pre_acal = LinearityPreAcal::Off;
                    }
                    ui.separator();
                    ui.label("Pre-ACAL:");
                    crate::theme::combo_box("lin_pre_acal")
                        .selected_text(self.sweep.pre_acal.label())
                        .width(96.0)
                        .show_ui(ui, |ui| {
                            for mode in [
                                LinearityPreAcal::Off,
                                LinearityPreAcal::Dcv,
                                LinearityPreAcal::All,
                            ] {
                                let item_lbl = match mode.estimated_duration_label() {
                                    Some(est) => format!("{} ({est})", mode.label()),
                                    None => mode.label().to_string(),
                                };
                                ui.selectable_value(&mut self.sweep.pre_acal, mode, item_lbl);
                            }
                        });
                    if let Some(est) = self.sweep.pre_acal.estimated_duration_label() {
                        ui.label(
                            RichText::new(format!("Est. {est}"))
                                .size(11.0)
                                .color(pal.text_muted),
                        )
                        .on_hover_text(
                            "Approximate wall-clock time for the HP 3458A internal ACAL sequence \
                             before the first linearity step begins.",
                        );
                    }
                } else if self.sweep.ref_meter != LinearityRefMeter::Fluke5790A
                    && matches!(
                        config.primary_dmm,
                        pandora_core::PrimaryReferenceDmm::Datron1281
                            | pandora_core::PrimaryReferenceDmm::Datron1271
                            | pandora_core::PrimaryReferenceDmm::Fluke8508a
                    )
                {
                    if matches!(
                        self.sweep.pre_acal,
                        LinearityPreAcal::Dcv | LinearityPreAcal::All
                    ) {
                        self.sweep.pre_acal = LinearityPreAcal::Off;
                    }
                    ui.separator();
                    ui.label("Pre-Selfcal:");
                    crate::theme::combo_box("lin_pre_selfcal")
                        .selected_text(self.sweep.pre_acal.label())
                        .width(116.0)
                        .show_ui(ui, |ui| {
                            for mode in [LinearityPreAcal::Off, LinearityPreAcal::Selfcal] {
                                let item_lbl = match mode.estimated_duration_label() {
                                    Some(est) => format!("{} ({est})", mode.label()),
                                    None => mode.label().to_string(),
                                };
                                ui.selectable_value(&mut self.sweep.pre_acal, mode, item_lbl);
                            }
                        });
                    if let Some(est) = self.sweep.pre_acal.estimated_duration_label() {
                        ui.label(
                            RichText::new(format!("Est. {est}"))
                                .size(11.0)
                                .color(pal.text_muted),
                        );
                    }
                }
            });

            if !self.novice_mode {
            ui.add_space(5.0);
            ui.horizontal_wrapped(|ui| {
                let pct_limit = if is_datron { 199.999 } else { 110.0 };
                ui.label("Span:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.start_pct_fs)
                        .speed(1.0)
                        .range(-pct_limit..=pct_limit)
                        .max_decimals(3)
                        .suffix("% FS"),
                );
                ui.label("..");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.stop_pct_fs)
                        .speed(1.0)
                        .range(-pct_limit..=pct_limit)
                        .max_decimals(3)
                        .suffix("% FS"),
                );
                ui.label("Steps:");
                ui.add(egui::DragValue::new(&mut self.sweep.step_count).range(3..=401));
                ui.selectable_value(&mut self.sweep.randomized_order, false, "Sequential");
                ui.selectable_value(
                    &mut self.sweep.randomized_order,
                    true,
                    "Continuous Random in Span",
                )
                .on_hover_text(
                    "Draws continuous uniform random points across [Start %FS .. Stop %FS] truncated to Source Digits resolution (#24)",
                );
                {
                    let sample_raw = 0.549_281_895 * self.sweep.full_scale_value.abs().max(1e-9);
                    let sample_trunc = truncate_to_source_digits(
                        sample_raw,
                        self.sweep.full_scale_value,
                        self.sweep.source_digits,
                    );
                    let disp_u =
                        pandora_instruments::units::display_unit_symbol(&self.sweep.unit);
                    ui.label(
                        RichText::new(format!(
                            "(LSD preview: {} {disp_u})",
                            pandora_instruments::units::format_trimmed_value(sample_trunc, 8)
                        ))
                        .size(12.0)
                        .color(pal.text_muted),
                    );
                }

                ui.separator();
                ui.label("Soak:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.soak_secs)
                        .speed(0.5)
                        .range(0.0..=600.0)
                        .fixed_decimals(1)
                        .suffix(" s"),
                );
                if self.sweep.ref_meter != LinearityRefMeter::Fluke5790A {
                    match pandora_core::dmm_integration_kind(config.primary_dmm) {
                        pandora_core::DmmIntegrationKind::Nplc {
                            min: nplc_lo,
                            max: nplc_hi,
                            ..
                        } => {
                            self.sweep.nplc = self.sweep.nplc.clamp(nplc_lo, nplc_hi);
                            ui.label(RichText::new("NPLC:").color(pal.text_primary));
                            ui.add(
                                egui::DragValue::new(&mut self.sweep.nplc)
                                    .speed(0.5)
                                    .range(nplc_lo..=nplc_hi)
                                    .fixed_decimals(2),
                            )
                            .on_hover_text(format!(
                                "{} NPLC bounds: {nplc_lo}..={nplc_hi}",
                                config.primary_dmm.short_label()
                            ));
                        }
                        pandora_core::DmmIntegrationKind::Resolution { choices, .. } => {
                            let cur_res = pandora_core::active_dmm_resolution_short_label(config)
                                .unwrap_or(choices[0]);
                            ui.label(RichText::new("Resolution:").color(pal.text_primary));
                            crate::theme::combo_box("lin_primary_dmm_res")
                                .selected_text(cur_res)
                                .width(68.0)
                                .show_ui(ui, |ui| {
                                    for &choice in choices {
                                        if ui.selectable_label(cur_res == choice, choice).clicked()
                                        {
                                            let _ = pandora_core::apply_resolution_label_to_config(
                                                config,
                                                config.primary_dmm,
                                                choice,
                                            );
                                        }
                                    }
                                })
                                .response
                                .on_hover_text(format!(
                                    "{} configures integration via Resolution rather than NPLC.",
                                    config.primary_dmm.short_label()
                                ));
                        }
                    }
                }
                ui.label("Samples:");
                let samples_resp = ui.add(
                    egui::DragValue::new(&mut self.sweep.samples_per_step).range(1..=1_000_000),
                );
                let max_rej = self.sweep.samples_per_step.saturating_sub(1);
                if !samples_resp.has_focus() && self.sweep.reject_first_samples > max_rej {
                    self.sweep.reject_first_samples = max_rej;
                }
                ui.label("Reject:");
                ui.add_enabled(
                    max_rej > 0,
                    egui::DragValue::new(&mut self.sweep.reject_first_samples).range(0..=max_rej),
                );
                ui.separator();
                crate::theme::show_samples_to_settle_controls(
                    ui,
                    &mut self.sweep.samples_to_settle,
                    !is_busy && !self.running,
                );
                ui.separator();
                ui.checkbox(&mut self.sweep.keep_data_on_reruns, "Keep data on reruns")
                    .on_hover_text(
                        "When ON, starting a new linearity sweep appends new measurements as additional rows instead of clearing prior run history.",
                    );
                if ui
                    .add_enabled(
                        !self.records.is_empty() && !is_busy && !self.running,
                        egui::Button::new("Clear Data").min_size(egui::vec2(86.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    )
                    .on_hover_text("Clear all captured linearity records from the plot and table")
                    .clicked()
                {
                    self.records.clear();
                    self.rerun_base_len = 0;
                    self.suncal_reports.clear();
                    self.suncal_pending = None;
                    self.sync_link();
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
            });
            }

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if !self.novice_mode {
                let aux_en = self.sweep.aux_meters.iter().filter(|m| m.enabled).count();
                let fleet_lbl = format!(
                    "Detectors / Instruments ({} active) {}",
                    1 + aux_en,
                    if !self.novice_mode && self.show_aux_meters_drawer { "▲" } else { "▼" }
                );
                if ui
                    .selectable_label(self.show_aux_meters_drawer, fleet_lbl)
                    .on_hover_text(
                        "Configure up to 8 instruments in parallel (1 Primary Reference + up to 7 Auxiliary DMMs of any supported model)",
                    )
                    .clicked()
                {
                    self.show_aux_meters_drawer = !self.show_aux_meters_drawer;
                }
                if self.sweep.aux_meters.len() < 7
                    && ui
                        .add(
                            egui::Button::new(RichText::new("+ Add Detector").strong())
                                .min_size(egui::vec2(118.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text(
                            "Add an additional parallel detector / DMM to this Linearity Sweep (up to 7 auxiliary meters alongside the primary reference)",
                        )
                        .clicked()
                {
                    let idx = self.sweep.aux_meters.len() + 2;
                    let mut form = EndpointFormState::from_endpoint(&config.meter_endpoint);
                    form.prologix_pad = (21 + idx as u8).min(30);
                    form.vxi11_pad = (21 + idx as u8).min(30);
                    let ep = form.to_endpoint();
                    let default_kind = config.primary_dmm;
                    self.aux_forms.push(form);
                    self.sweep.aux_meters.push(LinearityAuxMeter {
                        enabled: true,
                        label: format!("{} #{idx}", default_kind.short_label()),
                        meter_kind: default_kind,
                        endpoint: ep,
                        nplc: self.sweep.nplc,
                        resolution_override: None,
                        range_override: None,
                        pre_acal: self.sweep.pre_acal,
                    });
                    self.show_aux_meters_drawer = true;
                }
                ui.separator();
                }

                let is_sweep_running = is_busy || self.running || campaign_paused;

                if ui
                    .add_enabled(
                        !is_sweep_running,
                        egui::Button::new("Import RAW data").min_size(egui::vec2(118.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    )
                    .on_hover_text(
                        "Import a Pandora Linearity .raw.json file with all captured raw samples and recompute INL",
                    )
                    .clicked()
                {
                    let out_dir = pandora_transport::resolve_app_path(&config.output_dir);
                    if let crate::file_dialog::DialogOutcome::Selected(path) =
                        crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                    {
                        match pandora_core::load_raw_data_file(&path) {
                            Ok(raw_file) => match raw_file.payload {
                                pandora_core::PandoraRawDataPayload::LinearitySweep {
                                    mut records,
                                } => {
                                    pandora_core::compute_best_fit_inl_ppm_fs(
                                        &mut records,
                                        self.sweep.full_scale_value,
                                    );
                                    let n_pts = records.len();
                                    let n_raw = raw_file.total_raw_samples;
                                    self.records = records;
                                    self.status_banner = Some((
                                        true,
                                        format!(
                                            "Imported RAW data ({n_pts} pts, {n_raw} samples) <- {}",
                                            path.display()
                                        ),
                                        Some(path),
                                    ));
                                }
                                _ => {
                                    self.status_banner = Some((
                                        false,
                                        "Selected RAW file is not a Linearity Sweep dataset."
                                            .to_string(),
                                        None,
                                    ));
                                }
                            },
                            Err(e) => {
                                self.status_banner =
                                    Some((false, format!("RAW data import failed: {e}"), None));
                            }
                        }
                    }
                }
            });

            // Grouped Export Data Module (always visible in both Standard and Novice modes)
            ui.add_space(6.0);
            let has_records = !self.records.is_empty();
            let novice_mode = self.novice_mode;
            let export_out_dir = pandora_transport::resolve_app_path(&config.output_dir);
            let mut export_pdf_clicked = false;
            let mut export_csv_clicked = false;
            let mut export_dsv_clicked = false;
            let mut export_raw_clicked = false;

            crate::panels::export_data::show_export_data_module(
                ui,
                pal,
                "linearity",
                &mut self.export_filename,
                crate::panels::export_data::DEFAULT_LINEARITY_EXPORT_NAME,
                &export_out_dir,
                novice_mode,
                |ui| {
                    let pdf_resp = ui
                        .add_enabled(
                            has_records,
                            egui::Button::new(
                                RichText::new("Export PDF")
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(pal.accent)
                            .min_size(egui::vec2(106.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text(
                            "Generate Landscape A4 PDF with full-page light-theme vector INL chart, ±1σ error bars, user tags, and recorded table",
                        );
                    crate::theme::novice_datatip(
                        &pdf_resp,
                        novice_mode,
                        "Export Linearity PDF",
                        "Saves a printable A4 PDF report containing the INL linearity chart, repeatability error bars, instrument tags, and full measurement table.",
                    );
                    if pdf_resp.clicked() {
                        export_pdf_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_records,
                            egui::Button::new("Export CSV")
                                .min_size(egui::vec2(92.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text("Export linearity results as comma-separated CSV using the File Name above")
                        .clicked()
                    {
                        export_csv_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_records,
                            egui::Button::new("Export DSV")
                                .min_size(egui::vec2(92.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text("Export linearity results as semicolon-delimited DSV using the File Name above")
                        .clicked()
                    {
                        export_dsv_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_records,
                            egui::Button::new("Export RAW data")
                                .min_size(egui::vec2(118.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text(
                            "Export ALL captured individual raw samples (primary + auxiliary meters, kept + discarded) to a portable .raw.json file",
                        )
                        .clicked()
                    {
                        export_raw_clicked = true;
                    }
                },
            );

            if export_raw_clicked {
                let out_dir = pandora_transport::resolve_app_path(&config.output_dir);
                let def_name = crate::panels::export_data::resolve_export_filename(
                    &self.export_filename,
                    crate::panels::export_data::DEFAULT_LINEARITY_EXPORT_NAME,
                    "raw.json",
                );
                let chosen = match crate::file_dialog::pick_save_dataset_json(
                    Some(&out_dir),
                    &def_name,
                ) {
                    crate::file_dialog::DialogOutcome::Selected(p) => Some(p),
                    crate::file_dialog::DialogOutcome::FallbackModalNeeded => {
                        Some(out_dir.join(&def_name))
                    }
                    crate::file_dialog::DialogOutcome::Cancelled => None,
                };
                if let Some(path) = chosen {
                    let raw_file = pandora_core::PandoraRawDataFile::new(
                        if config.calibrator_family.is_datron() {
                            "Pandora-Datron"
                        } else {
                            "Pandora-57xx"
                        },
                        pandora_core::PandoraRawDataPayload::LinearitySweep {
                            records: self.records.clone(),
                        },
                    );
                    let n_raw = raw_file.total_raw_samples;
                    match pandora_core::save_raw_data_file(&path, &raw_file) {
                        Ok(written) => {
                            self.status_banner = Some((
                                true,
                                format!(
                                    "Exported RAW data ({} pts, {n_raw} samples) -> {}",
                                    self.records.len(),
                                    written.display()
                                ),
                                Some(written),
                            ));
                        }
                        Err(e) => {
                            self.status_banner =
                                Some((false, format!("RAW data export failed: {e}"), None));
                        }
                    }
                }
            }

            if export_csv_clicked {
                let path = crate::panels::export_data::resolve_export_path(
                    &config.output_dir,
                    &self.export_filename,
                    crate::panels::export_data::DEFAULT_LINEARITY_EXPORT_NAME,
                    "csv",
                );
                match export_linearity_records(&self.records, &path, false) {
                    Ok(()) => {
                        self.status_banner = Some((
                            true,
                            format!("Exported CSV to {}", path.display()),
                            Some(path),
                        ));
                    }
                    Err(e) => {
                        self.status_banner =
                            Some((false, format!("CSV export failed: {e}"), None));
                    }
                }
            }

            if export_dsv_clicked {
                let path = crate::panels::export_data::resolve_export_path(
                    &config.output_dir,
                    &self.export_filename,
                    crate::panels::export_data::DEFAULT_LINEARITY_EXPORT_NAME,
                    "dsv",
                );
                match export_linearity_records(&self.records, &path, true) {
                    Ok(()) => {
                        self.status_banner = Some((
                            true,
                            format!("Exported semicolon DSV to {}", path.display()),
                            Some(path),
                        ));
                    }
                    Err(e) => {
                        self.status_banner =
                            Some((false, format!("DSV export failed: {e}"), None));
                    }
                }
            }

            if export_pdf_clicked {
                let path = crate::panels::export_data::resolve_export_path(
                    &config.output_dir,
                    &self.export_filename,
                    crate::panels::export_data::DEFAULT_LINEARITY_EXPORT_NAME,
                    "pdf",
                );
                let mut cal_id = calibrator_state
                    .map(|c| format!("{} SN {}", model_display_str(c.model), c.serial))
                    .unwrap_or_else(|| config.calibrator_family.label().to_string());
                if !config.user_tags.calibrator.trim().is_empty() {
                    cal_id.push_str(&format!(" [{}]", config.user_tags.calibrator.trim()));
                }
                let mut mtr_id = if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                    let base = meter_5790a_state
                        .map(|m| format!("Fluke {} SN {}", m.model, m.serial))
                        .unwrap_or_else(|| "Fluke 5790A".to_string());
                    let tag = config.user_tags.meter_5790a.trim();
                    if tag.is_empty() {
                        base
                    } else {
                        format!("{base} [{tag}]")
                    }
                } else {
                    let base = meter_state
                        .map(|m| m.id_string.clone())
                        .unwrap_or_else(|| "HP 3458A".to_string());
                    let tag = config.user_tags.meter_3458a.trim();
                    if tag.is_empty() {
                        base
                    } else {
                        format!("{base} [{tag}]")
                    }
                };
                if mtr_id.is_empty() {
                    mtr_id = self.sweep.ref_meter.label().to_string();
                }
                match write_linearity_pdf_report(
                    &self.sweep,
                    &self.records,
                    &cal_id,
                    &mtr_id,
                    &path,
                ) {
                    Ok(p) => {
                        self.status_banner = Some((
                            true,
                            format!("Saved Linearity PDF report to {}", p.display()),
                            Some(p),
                        ));
                    }
                    Err(e) => {
                        self.status_banner =
                            Some((false, format!("PDF export failed: {e}"), None));
                    }
                }
            }

            if !self.novice_mode && self.show_aux_meters_drawer {
                ui.add_space(6.0);
                ui.separator();
                while self.aux_forms.len() < self.sweep.aux_meters.len() {
                    let ep = &self.sweep.aux_meters[self.aux_forms.len()].endpoint;
                    self.aux_forms.push(EndpointFormState::from_endpoint(ep));
                }
                ui.horizontal_wrapped(|ui| {
                    let primary_lbl = if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                        "Fluke 5790A"
                    } else {
                        config.primary_dmm.short_label()
                    };
                    ui.label(
                        RichText::new(format!(
                            "Parallel Multi-Instrument Fleet: Primary {primary_lbl} [{}] + up to 7 Auxiliary Instruments",
                            config.meter_endpoint.bus_summary()
                        ))
                        .size(12.2)
                        .strong()
                        .color(pal.text_secondary),
                    );
                    if self.sweep.aux_meters.len() < 7
                        && ui.button("+ Add Auxiliary Instrument").clicked()
                    {
                        let idx = self.sweep.aux_meters.len() + 2;
                        let mut form = EndpointFormState::from_endpoint(&config.meter_endpoint);
                        form.prologix_pad = (21 + idx as u8).min(30);
                        form.vxi11_pad = (21 + idx as u8).min(30);
                        let ep = form.to_endpoint();
                        let default_kind = config.primary_dmm;
                        self.aux_forms.push(form);
                        self.sweep.aux_meters.push(LinearityAuxMeter {
                            enabled: true,
                            label: format!("{} #{idx}", default_kind.short_label()),
                            meter_kind: default_kind,
                            endpoint: ep,
                            nplc: self.sweep.nplc,
                            resolution_override: None,
                            range_override: None,
                            pre_acal: self.sweep.pre_acal,
                        });
                    }
                });
                let mut remove_idx: Option<usize> = None;
                let b_names = ["VISA", "Prologix TCP", "Prologix USB", "VXI-11 LAN", "Simulated"];
                for i in 0..self.sweep.aux_meters.len() {
                    let m = &mut self.sweep.aux_meters[i];
                    let f = &mut self.aux_forms[i];
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut m.enabled, "");
                        ui.add(egui::TextEdit::singleline(&mut m.label).desired_width(95.0));
                        crate::theme::combo_box(format!("aux_m_kind_{i}"))
                            .selected_text(m.meter_kind.short_label())
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for k in pandora_core::PrimaryReferenceDmm::ALL {
                                    ui.selectable_value(&mut m.meter_kind, k, k.short_label());
                                }
                            });
                        let cur_b = f.backend_idx.min(4);
                        crate::theme::combo_box(format!("aux_m_bk_{i}"))
                            .selected_text(b_names[cur_b])
                            .width(105.0)
                            .show_ui(ui, |ui| {
                                for (bi, bl) in b_names.iter().enumerate() {
                                    ui.selectable_value(&mut f.backend_idx, bi, *bl);
                                }
                            });
                        match f.backend_idx {
                            0 => {
                                ui.add(
                                    egui::TextEdit::singleline(&mut f.visa_resource)
                                        .hint_text("GPIB0::23::INSTR")
                                        .desired_width(145.0),
                                );
                            }
                            1 => {
                                ui.add(
                                    egui::TextEdit::singleline(&mut f.prologix_host)
                                        .desired_width(110.0),
                                );
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut f.prologix_pad).range(0..=30));
                            }
                            2 => {
                                ui.add(
                                    egui::TextEdit::singleline(&mut f.usb_port_name)
                                        .desired_width(82.0),
                                );
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut f.usb_pad).range(0..=30));
                            }
                            3 => {
                                ui.add(
                                    egui::TextEdit::singleline(&mut f.vxi11_host)
                                        .desired_width(110.0),
                                );
                                ui.add(
                                    egui::TextEdit::singleline(&mut f.vxi11_interface)
                                        .desired_width(54.0),
                                );
                                ui.label("PAD:");
                                ui.add(egui::DragValue::new(&mut f.vxi11_pad).range(0..=30));
                            }
                            _ => {
                                ui.weak(format!("Sim {}", m.meter_kind.short_label()));
                            }
                        }
                        match pandora_core::dmm_integration_kind(m.meter_kind) {
                            pandora_core::DmmIntegrationKind::Nplc { min: lo, max: hi, .. } => {
                                m.nplc = m.nplc.clamp(lo, hi);
                                ui.label("NPLC:");
                                ui.add(
                                    egui::DragValue::new(&mut m.nplc)
                                        .speed(0.5)
                                        .range(lo..=hi)
                                        .fixed_decimals(2),
                                );
                            }
                            pandora_core::DmmIntegrationKind::Resolution {
                                choices,
                                default_label,
                            } => {
                                let cur_res: &str = choices
                                    .iter()
                                    .copied()
                                    .find(|c| m.resolution_override.as_deref() == Some(*c))
                                    .unwrap_or(default_label);
                                ui.label("Res:");
                                crate::theme::combo_box(format!("aux_m_res_{i}"))
                                    .selected_text(cur_res)
                                    .width(64.0)
                                    .show_ui(ui, |ui| {
                                        for &choice in choices {
                                            if ui
                                                .selectable_label(cur_res == choice, choice)
                                                .clicked()
                                            {
                                                m.resolution_override = Some(choice.to_string());
                                            }
                                        }
                                    });
                            }
                        }
                        if m.meter_kind == pandora_core::PrimaryReferenceDmm::Hp3458A {
                            if m.pre_acal == LinearityPreAcal::Selfcal {
                                m.pre_acal = LinearityPreAcal::Off;
                            }
                            crate::theme::combo_box(format!("aux_m_acal_{i}"))
                                .selected_text(m.pre_acal.label())
                                .width(92.0)
                                .show_ui(ui, |ui| {
                                    for mode in [
                                        LinearityPreAcal::Off,
                                        LinearityPreAcal::Dcv,
                                        LinearityPreAcal::All,
                                    ] {
                                        ui.selectable_value(&mut m.pre_acal, mode, mode.label());
                                    }
                                });
                        } else if matches!(
                            m.meter_kind,
                            pandora_core::PrimaryReferenceDmm::Datron1281
                                | pandora_core::PrimaryReferenceDmm::Datron1271
                                | pandora_core::PrimaryReferenceDmm::Fluke8508a
                        ) {
                            if matches!(
                                m.pre_acal,
                                LinearityPreAcal::Dcv | LinearityPreAcal::All
                            ) {
                                m.pre_acal = LinearityPreAcal::Off;
                            }
                            crate::theme::combo_box(format!("aux_m_selfcal_{i}"))
                                .selected_text(m.pre_acal.label())
                                .width(112.0)
                                .show_ui(ui, |ui| {
                                    for mode in [LinearityPreAcal::Off, LinearityPreAcal::Selfcal]
                                    {
                                        ui.selectable_value(&mut m.pre_acal, mode, mode.label());
                                    }
                                });
                        } else {
                            m.pre_acal = LinearityPreAcal::Off;
                        }
                        if ui.button("Remove").clicked() {
                            remove_idx = Some(i);
                        }
                        m.endpoint = f.to_endpoint();
                    });
                }
                if let Some(ri) = remove_idx {
                    self.sweep.aux_meters.remove(ri);
                    if ri < self.aux_forms.len() {
                        self.aux_forms.remove(ri);
                    }
                }
            }
        });

        ui.add_space(6.0);

        // 2 & 3. Full-Viewport Resizable Chart + Measurement Records Split (Zero Dead Space!)
        let avail_total_h = ui.available_height().max(320.0);
        let default_chart_h = (avail_total_h * 0.64).clamp(240.0, 760.0);

        egui::TopBottomPanel::top("linearity_full_viewport_chart_split")
            .resizable(true)
            .default_height(default_chart_h)
            .height_range(210.0..=(avail_total_h - 115.0).max(220.0))
            .frame(Frame::NONE.inner_margin(Margin {
                left: 0,
                right: 0,
                top: 0,
                bottom: 5,
            }))
            .show_inside(ui, |ui| {
                self.show_inl_chart_card(ui, pal, meter_state);
            });

        egui::CentralPanel::default()
            .frame(Frame::NONE.inner_margin(Margin {
                left: 0,
                right: 0,
                top: 5,
                bottom: 0,
            }))
            .show_inside(ui, |ui| {
                self.last_table_panel_rect = Some(ui.max_rect());
                self.show_records_table_card(ui, pal, config);
            });
    }

    fn show_inl_chart_card(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        meter_state: Option<&Meter3458ALiveState>,
    ) {
        self.sync_link();
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            let max_inl = self
                .records
                .iter()
                .map(|r| r.inl_residual_ppm_fs.abs())
                .fold(0.0_f64, f64::max);
            let pk_pk_inl = if self.records.len() >= 2 {
                let lo = self
                    .records
                    .iter()
                    .map(|r| r.inl_residual_ppm_fs)
                    .fold(f64::INFINITY, f64::min);
                let hi = self
                    .records
                    .iter()
                    .map(|r| r.inl_residual_ppm_fs)
                    .fold(f64::NEG_INFINITY, f64::max);
                hi - lo
            } else {
                0.0
            };

            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("DUT Linearity (Best-Fit INL)")
                        .size(14.5)
                        .strong(),
                );
                if ui
                    .selectable_value(
                        &mut self.plot_raw_error_instead_of_inl,
                        false,
                        "Best-Fit INL [ppm FS]",
                    )
                    .changed()
                    || ui
                        .selectable_value(
                            &mut self.plot_raw_error_instead_of_inl,
                            true,
                            "Raw Error [ppm FS]",
                        )
                        .changed()
                {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }

                ui.separator();
                if ui.checkbox(&mut self.show_error_bars, "±1σ Bars").changed() {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                if ui
                    .checkbox(&mut self.plot_x_pct_fs, "X in % FS")
                    .changed()
                {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }

                ui.label("Smooth:");
                let cur_sm = self.sweep.smoothing_window.max(1);
                crate::theme::combo_box("lin_smooth_win")
                    .selected_text(if cur_sm <= 1 {
                        "Raw (1)".to_string()
                    } else {
                        format!("{cur_sm}-pt")
                    })
                    .width(74.0)
                    .show_ui(ui, |ui| {
                        for (w, lbl) in [(1usize, "Raw (1)"), (3, "3-pt"), (5, "5-pt"), (7, "7-pt")]
                        {
                            ui.selectable_value(&mut self.sweep.smoothing_window, w, lbl);
                        }
                    });

                ui.separator();
                if ui.checkbox(&mut self.custom_y_bounds, "Lock Y:").changed() {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                if self.custom_y_bounds {
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.y_min_ppm)
                                .speed(0.02)
                                .range(-5000.0..=5000.0)
                                .fixed_decimals(2),
                        )
                        .changed()
                    {
                        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                    }
                    ui.label("..");
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.y_max_ppm)
                                .speed(0.02)
                                .range(-5000.0..=5000.0)
                                .fixed_decimals(2),
                        )
                        .changed()
                    {
                        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                    }
                }
                if ui
                    .button("Auto-Fit")
                    .on_hover_text("Reset plot zoom to tight [min, max] bounds (Wheel = Y zoom, Shift+Wheel = X zoom)")
                    .clicked()
                {
                    self.custom_y_bounds = false;
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }

                if !self.records.is_empty() {
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "Peak |INL|: {max_inl:.3} ppm FS   •   p-p: {pk_pk_inl:.3} ppm FS ({} pts)",
                            self.records.len()
                        ))
                        .size(12.2)
                        .strong()
                        .color(if max_inl <= 0.25 { pal.good } else { pal.pass }),
                    );
                }
            });
            ui.add_space(4.0);

            let plot_order = linearity_plot_order(&self.records);
            let sorted_pts: Vec<&LinearityPointRecord> =
                plot_order.iter().map(|&i| &self.records[i]).collect();
            let pinned = self.link.selected();
            let mut clicked: Option<usize> = None;

            let fs = self.sweep.full_scale_value.abs().max(1e-9);
            let x_of = |r: &LinearityPointRecord| -> f64 {
                if self.plot_x_pct_fs {
                    r.pct_full_scale
                } else {
                    r.nominal
                }
            };

            // Strictly respect the user-defined sweep x-axis bounds (no 3% overshoot).
            let x_lo_bound = if self.plot_x_pct_fs {
                self.sweep.start_pct_fs.min(self.sweep.stop_pct_fs)
            } else {
                (self.sweep.start_pct_fs.min(self.sweep.stop_pct_fs) / 100.0) * fs
            };
            let x_hi_bound = if self.plot_x_pct_fs {
                self.sweep.start_pct_fs.max(self.sweep.stop_pct_fs)
            } else {
                (self.sweep.start_pct_fs.max(self.sweep.stop_pct_fs) / 100.0) * fs
            };
            let (x_lo_bound, x_hi_bound) = if (x_hi_bound - x_lo_bound).abs() < 1e-12 {
                (x_lo_bound - 1.0, x_hi_bound + 1.0)
            } else {
                (x_lo_bound, x_hi_bound)
            };
            let x_span = (x_hi_bound - x_lo_bound).abs().max(1e-6);

            let raw_curve: Vec<[f64; 2]> = sorted_pts
                .iter()
                .map(|r| {
                    let y = if self.plot_raw_error_instead_of_inl {
                        r.raw_error_ppm_fs
                    } else {
                        r.inl_residual_ppm_fs
                    };
                    [x_of(r), y]
                })
                .collect();
            let curve = smooth_series(&raw_curve, self.sweep.smoothing_window);

            let mut y_lo = f64::INFINITY;
            let mut y_hi = f64::NEG_INFINITY;
            for (r, &[_, y]) in sorted_pts.iter().zip(curve.iter()) {
                let sig = if self.show_error_bars {
                    r.stdev_ppm_fs.abs()
                } else {
                    0.0
                };
                y_lo = y_lo.min(y - sig);
                y_hi = y_hi.max(y + sig);
                for aux in &r.aux_readings {
                    let ay = if self.plot_raw_error_instead_of_inl {
                        aux.raw_error_ppm_fs
                    } else {
                        aux.inl_residual_ppm_fs
                    };
                    let asig = if self.show_error_bars {
                        aux.stdev_ppm_fs.abs()
                    } else {
                        0.0
                    };
                    y_lo = y_lo.min(ay - asig);
                    y_hi = y_hi.max(ay + asig);
                }
            }
            if !y_lo.is_finite() || !y_hi.is_finite() {
                y_lo = -0.20;
                y_hi = 0.20;
            }
            // Snap auto y-axis limits to standard symmetric metrology bounds (±0.5, ±1, ±2, ±2.5, ±5, ...)
            let (fit_y0, fit_y1) = if self.custom_y_bounds && self.y_max_ppm > self.y_min_ppm {
                (self.y_min_ppm, self.y_max_ppm)
            } else {
                let y_std = pandora_core::RangePointResult::nice_standard_symmetric_bound(
                    y_lo.abs().max(y_hi.abs()),
                );
                (-y_std, y_std)
            };

            let lin_plot_nonce = self.reset_bounds_nonce
                ^ ((self.plot_x_pct_fs as u64) << 16)
                ^ ((self.show_error_bars as u64) << 17)
                ^ ((self.plot_raw_error_instead_of_inl as u64) << 18)
                ^ ((self.sweep.smoothing_window as u64) << 20);

            let x_lbl = if self.plot_x_pct_fs {
                "Nominal Setpoint (% Full Scale)".to_string()
            } else {
                format!("Nominal Setpoint ({})", self.sweep.unit)
            };
            let primary_name = if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                "Fluke 5790A".to_string()
            } else {
                meter_state
                    .map(|m| m.id_string.clone())
                    .unwrap_or_else(|| format!("Primary {}", self.sweep.ref_meter.label()))
            };

            let trace_palette = [
                Color32::from_rgb(56, 189, 248),  // Cyan (Primary)
                Color32::from_rgb(52, 211, 153),  // Emerald (Aux 1)
                Color32::from_rgb(251, 191, 36),  // Amber (Aux 2)
                Color32::from_rgb(167, 139, 250), // Violet (Aux 3)
                Color32::from_rgb(251, 113, 133), // Rose (Aux 4)
                Color32::from_rgb(45, 212, 191),  // Teal (Aux 5)
                Color32::from_rgb(163, 230, 53),  // Lime (Aux 6)
                Color32::from_rgb(244, 114, 182), // Pink (Aux 7)
            ];

            crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                {
                    use crate::theme::LegendGlyph;
                    let entries = [
                        (LegendGlyph::SolidLine(pal.accent), "Primary Meter"),
                        (LegendGlyph::DashedLine(pal.text_muted), "0 ppm FS"),
                    ];
                    crate::theme::draw_external_legend(ui, pal, &entries);
                }
                ui.add_space(2.0);
                let approx_plot_h = ui.available_height().max(48.0);
                let plot_resp = crate::theme::interactive_plot("linearity_inl_sweep_plot", lin_plot_nonce)
                    .y_grid_spacer(crate::theme::bounded_dynamic_y_grid_spacer(approx_plot_h, None))
                    .y_axis_formatter(crate::theme::bounded_dynamic_y_axis_formatter(None))
                    .y_axis_min_width(52.0)
                    .x_axis_label(x_lbl)
                    .y_axis_label(if self.plot_raw_error_instead_of_inl {
                        "Error [ppm FS]"
                    } else {
                        "INL [ppm FS]"
                    })
                    .show(ui, |plot_ui| {
                    crate::theme::apply_plot_zoom_and_preset_bounds(
                        plot_ui,
                        "linearity_inl_sweep_plot",
                        lin_plot_nonce,
                        (x_lo_bound, x_hi_bound),
                        (fit_y0, fit_y1),
                        Some((x_lo_bound, x_hi_bound)),
                        Some((fit_y0, fit_y1)),
                    );
                    // One mark per sweep row (primary and auxiliary meters): `(row, [x, y])`.
                    let mut marks: Vec<(usize, [f64; 2])> = Vec::new();
                    let b = plot_ui.plot_bounds();
                    let active_x_span = {
                        let s = (b.max()[0] - b.min()[0]).abs();
                        if s.is_finite() && s > 1e-12 {
                            s
                        } else {
                            x_span * 1.06
                        }
                    };
                    let px_to_x =
                        active_x_span / (plot_ui.response().rect.width().max(120.0) as f64);
                    // 5 linewidths total horizontal cap width (±2.5 * stroke_width in screen pixels)
                    let primary_cap_dx = px_to_x * (2.5 * 1.3);
                    let aux_cap_dx = px_to_x * (2.5 * 1.1);
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 5.0 }),
                    );

                    if self.show_error_bars {
                        let bar_col = trace_palette[0].gamma_multiply(0.62);
                        for (r, &[xv, yv]) in sorted_pts.iter().zip(curve.iter()) {
                            let sig = r.stdev_ppm_fs.abs();
                            if sig > 0.0 {
                                plot_ui.line(
                                    Line::new(vec![[xv, yv - sig], [xv, yv + sig]])
                                        .color(bar_col)
                                        .width(1.3_f32),
                                );
                                plot_ui.line(
                                    Line::new(vec![
                                        [xv - primary_cap_dx, yv - sig],
                                        [xv + primary_cap_dx, yv - sig],
                                    ])
                                    .color(bar_col)
                                    .width(1.3_f32),
                                );
                                plot_ui.line(
                                    Line::new(vec![
                                        [xv - primary_cap_dx, yv + sig],
                                        [xv + primary_cap_dx, yv + sig],
                                    ])
                                    .color(bar_col)
                                    .width(1.3_f32),
                                );
                            }
                        }
                    }

                    marks.extend(plot_order.iter().zip(curve.iter()).map(|(&i, &p)| (i, p)));
                    if !curve.is_empty() {
                        plot_ui.line(
                            Line::new(curve.clone())
                                .name(format!(
                                    "{} ({} {})",
                                    primary_name, self.sweep.function, self.sweep.range_token
                                ))
                                .color(trace_palette[0])
                                .width(2.1_f32),
                        );
                        plot_ui.points(
                            Points::new(curve)
                                .name(format!("{primary_name} Pts"))
                                .color(trace_palette[0])
                                .radius(4.8_f32)
                                .shape(MarkerShape::Diamond),
                        );
                    }

                    let aux_cnt = sorted_pts
                        .first()
                        .map(|r| r.aux_readings.len())
                        .unwrap_or(0);
                    for ai in 0..aux_cnt {
                        let col = trace_palette[(ai + 1) % trace_palette.len()];
                        let bar_col = col.gamma_multiply(0.55);
                        let mut aux_lbl = format!("Aux #{}", ai + 1);
                        let mut aux_raw: Vec<[f64; 2]> = Vec::new();
                        let mut aux_sigs: Vec<f64> = Vec::new();
                        let mut aux_rows: Vec<usize> = Vec::new();
                        for (k, r) in sorted_pts.iter().enumerate() {
                            if let Some(ar) = r.aux_readings.get(ai) {
                                aux_rows.push(plot_order[k]);
                                aux_lbl = ar.label.clone();
                                let ay = if self.plot_raw_error_instead_of_inl {
                                    ar.raw_error_ppm_fs
                                } else {
                                    ar.inl_residual_ppm_fs
                                };
                                aux_raw.push([x_of(r), ay]);
                                aux_sigs.push(ar.stdev_ppm_fs.abs());
                            }
                        }
                        let aux_curve = smooth_series(&aux_raw, self.sweep.smoothing_window);
                        marks.extend(aux_rows.iter().zip(aux_curve.iter()).map(|(&i, &p)| (i, p)));
                        if self.show_error_bars {
                            for (&[xv, yv], &sig) in aux_curve.iter().zip(aux_sigs.iter()) {
                                if sig > 0.0 {
                                    plot_ui.line(
                                        Line::new(vec![[xv, yv - sig], [xv, yv + sig]])
                                            .color(bar_col)
                                            .width(1.1_f32),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![
                                            [xv - aux_cap_dx, yv - sig],
                                            [xv + aux_cap_dx, yv - sig],
                                        ])
                                        .color(bar_col)
                                        .width(1.1_f32),
                                    );
                                    plot_ui.line(
                                        Line::new(vec![
                                            [xv - aux_cap_dx, yv + sig],
                                            [xv + aux_cap_dx, yv + sig],
                                        ])
                                        .color(bar_col)
                                        .width(1.1_f32),
                                    );
                                }
                            }
                        }
                        if !aux_curve.is_empty() {
                            plot_ui.line(
                                Line::new(aux_curve.clone())
                                    .name(&aux_lbl)
                                    .color(col)
                                    .width(1.9_f32),
                            );
                            plot_ui.points(
                                Points::new(aux_curve)
                                    .name(format!("{aux_lbl} Pts"))
                                    .color(col)
                                    .radius(4.2_f32)
                                    .shape(MarkerShape::Circle),
                            );
                        }
                    }

                    #[cfg(test)]
                    {
                        let at: Vec<(usize, egui::Pos2)> = marks
                            .iter()
                            .map(|&(i, p)| {
                                (
                                    i,
                                    plot_ui.screen_from_plot(egui_plot::PlotPoint::new(p[0], p[1])),
                                )
                            })
                            .collect();
                        plot_ui
                            .ctx()
                            .data_mut(|d| d.insert_temp(egui::Id::new(TEST_MARK_POSITIONS), at));
                    }

                    // The selected row's marks are outlined in the accent colour.
                    let outlined: Vec<[f64; 2]> = marks
                        .iter()
                        .filter(|m| Some(m.0) == pinned)
                        .map(|m| m.1)
                        .collect();
                    if !outlined.is_empty() {
                        plot_ui.points(
                            Points::new(outlined)
                                .radius(7.5_f32)
                                .filled(false)
                                .color(pal.accent),
                        );
                    }
                    // Hover data-value callout + right-click context menu
                    let hover_pts: Vec<crate::theme::GenericPlotPoint> = marks
                        .iter()
                        .filter_map(|&(rec_idx, [px, py])| {
                            let r = self.records.get(rec_idx)?;
                            Some(crate::theme::GenericPlotPoint {
                                x: px,
                                y: py,
                                color: trace_palette[0],
                                series_name: format!("{} {}", r.function, r.range_token),
                                title: format!(
                                    "Step #{} ({:+.1}% FS | {:.6} {})",
                                    r.step_index + 1,
                                    r.pct_full_scale,
                                    r.nominal,
                                    r.unit
                                ),
                                details: format!(
                                    "Meas Mean: {:.8} {}\nINL Residual: {:+.4} ppm FS\nRaw Err: {:+.4} ppm FS | 1σ: {:.4} ppm FS\nSamples: {} kept / {} disc",
                                    r.measured_mean,
                                    r.unit,
                                    r.inl_residual_ppm_fs,
                                    r.raw_error_ppm_fs,
                                    r.stdev_ppm_fs,
                                    r.kept_samples,
                                    r.discarded_samples
                                ),
                                raw_value: format!("{:.12e}", r.measured_mean),
                                record_idx: Some(rec_idx),
                            })
                        })
                        .collect();
                    let snapped_pt =
                        crate::theme::snap_generic_plot_point(plot_ui, pal, &hover_pts);

                    // A plain left click on a mark selects its row; a click on empty plot does nothing.
                    if crate::linked_plot::is_selecting_click(plot_ui.response()) {
                        if let Some(ptr) = plot_ui.pointer_coordinate() {
                            let b = plot_ui.plot_bounds();
                            let rect = plot_ui.response().rect;
                            clicked = crate::linked_plot::nearest_mark_within(
                                &marks,
                                [ptr.x, ptr.y],
                                b.min(),
                                b.max(),
                                [f64::from(rect.width()), f64::from(rect.height())],
                                crate::linked_plot::PICK_THRESHOLD_PX,
                            );
                        }
                    }
                    snapped_pt
                });
                crate::theme::draw_plot_reset_zoom_button(
                    ui,
                    pal,
                    &plot_resp.response,
                    "linearity_inl_sweep_plot",
                    lin_plot_nonce,
                );
                if let Some(crate::theme::GenericPlotContextAction::ShowInTable(rec_idx)) =
                    crate::theme::handle_generic_plot_hover_and_context_menu(
                        &plot_resp.response,
                        pal,
                        plot_resp.inner.as_ref(),
                        "linearity_inl_sweep_plot",
                    )
                {
                    clicked = Some(rec_idx);
                }
            });
            });
            if let Some(i) = clicked {
                self.link.select_from_plot(i);
            }
        });
    }

    fn show_records_table_card(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &RunConfiguration,
    ) {
        if let Some((step_idx, ref slot)) = self.suncal_pending.clone() {
            let taken = slot.lock().ok().and_then(|mut g| g.take());
            if let Some(res) = taken {
                self.suncal_pending = None;
                match res {
                    Ok(art) => {
                        let msg = format!(
                            "Suncal PDF ready ({}) -> {}",
                            art.backend_used,
                            art.pdf_path.display()
                        );
                        self.suncal_reports
                            .insert(step_idx, (art.yaml_path, art.pdf_path.clone()));
                        self.status_banner = Some((true, msg, Some(art.pdf_path)));
                    }
                    Err(err_msg) => {
                        self.status_banner = Some((false, err_msg, None));
                    }
                }
            } else {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(80));
            }
        }

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "Sweep Measurement Records ({} / {} steps) — Click any row for Suncal",
                        self.records.len(),
                        self.sweep.step_count
                    ))
                    .size(13.5)
                    .strong()
                    .color(pal.table_chart_title),
                );
                if self.link.is_pinned()
                    && ui
                        .button("Follow live")
                        .on_hover_text(
                            "Release the selected row; the Suncal buttons go back to the newest step",
                        )
                        .clicked()
                {
                    self.link.follow_live();
                }
                if let Some(sel_rec) = self
                    .link
                    .selected()
                    .and_then(|i| self.records.get(i))
                    .or_else(|| self.records.last())
                    .cloned()
                {
                    ui.separator();
                    let fs = self.sweep.full_scale_value.abs().max(1e-9);
                    let ref_ppm_fs = pandora_core::primary_dmm::primary_dmm_uncertainty_ppm(
                        config.primary_dmm,
                        &self.sweep.function,
                        fs,
                        self.sweep.freq_hz,
                        config.ref_spec_interval,
                        config.effective_meter_ref_tier(),
                        self.sweep.dmm_range_override.or(Some(fs)),
                    )
                    .unwrap_or(1.0);
                    if ui
                        .button(format!("Suncal (.yaml, Step #{})", sel_rec.step_index + 1))
                        .on_hover_text("Export this captured INL step to a Sandia Suncal .yaml project file")
                        .clicked()
                    {
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let yaml_req = config.output_dir.join(format!(
                            "suncal_inl_step{:03}_{ts}.yaml",
                            sel_rec.step_index + 1
                        ));
                        match pandora_analysis::gum_mc::export_linearity_suncal_yaml(
                            &sel_rec, fs, ref_ppm_fs, &yaml_req,
                        ) {
                            Ok(written) => {
                                self.status_banner = Some((
                                    true,
                                    format!("Exported Suncal YAML -> {}", written.display()),
                                    Some(written),
                                ));
                            }
                            Err(e) => {
                                self.status_banner =
                                    Some((false, format!("Suncal YAML export failed: {e}"), None));
                            }
                        }
                    }
                    let busy = self.suncal_pending.is_some();
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(format!(
                                "Run Suncal PDF (Step #{})",
                                sel_rec.step_index + 1
                            )),
                        )
                        .on_hover_text("Save .yaml, run host Sandia 'suncal', and link the PDF report for this INL step")
                        .clicked()
                    {
                        let out_dir = config.output_dir.clone();
                        let step_idx = sel_rec.step_index;
                        let rec_bg = sel_rec.clone();
                        let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
                        let slot_bg = std::sync::Arc::clone(&slot);
                        std::thread::spawn(move || {
                            let res = pandora_analysis::gum_mc::run_host_suncal_linearity_pdf(
                                &rec_bg, fs, ref_ppm_fs, &out_dir,
                            );
                            if let Ok(mut g) = slot_bg.lock() {
                                *g = Some(res);
                            }
                        });
                        self.suncal_pending = Some((step_idx, slot));
                    }
                    if busy {
                        draw_pill(ui, "Running Suncal…", Color32::WHITE, pal.accent);
                    }
                    if let Some((yaml_p, pdf_p)) =
                        self.suncal_reports.get(&sel_rec.step_index).cloned()
                    {
                        if pdf_p.exists()
                            && ui
                                .add(egui::Link::new(
                                    RichText::new(format!(
                                        "📄 Open Suncal PDF (Step #{})",
                                        sel_rec.step_index + 1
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
                            crate::app::Cal5700App::open_file_with_os_default(&pdf_p);
                        }
                    }
                }
            });
            let eval_count = self
                .records
                .iter()
                .filter(|r| r.spec_ppm.is_some() || r.grade.is_some())
                .count();
            if eval_count > 0 {
                let pass_n = self
                    .records
                    .iter()
                    .filter(|r| {
                        matches!(
                            r.grade,
                            Some(pandora_core::SpecGrade::Good | pandora_core::SpecGrade::Pass)
                        )
                    })
                    .count();
                let warn_n = self
                    .records
                    .iter()
                    .filter(|r| r.grade == Some(pandora_core::SpecGrade::Weak))
                    .count();
                let fail_n = self
                    .records
                    .iter()
                    .filter(|r| {
                        matches!(
                            r.grade,
                            Some(pandora_core::SpecGrade::Fail | pandora_core::SpecGrade::Bad)
                        )
                    })
                    .count();
                let min_tur = self
                    .records
                    .iter()
                    .filter_map(|r| r.tur)
                    .fold(f64::INFINITY, f64::min);
                let max_pct = self
                    .records
                    .iter()
                    .filter_map(|r| r.pct_of_spec)
                    .fold(0.0_f64, f64::max);
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(ui, "LIVE SPEC EVAL", Color32::WHITE, pal.accent);
                    ui.label(
                        RichText::new(format!(
                            "{eval_count} pts evaluated • Pass {pass_n} / Warn {warn_n} / Fail {fail_n} • Max %Spec: {max_pct:.1}%{}",
                            if min_tur.is_finite() {
                                format!(" • Min TUR: {min_tur:.2}:1")
                            } else {
                                String::new()
                            }
                        ))
                        .size(12.0)
                        .color(pal.text_secondary),
                    );
                });
            }
            ui.add_space(4.0);

            use crate::grid::Grid;

            let ids: Vec<u64> = self.records.iter().map(|r| egui::Id::new((r.step_index,r.completed_at)).value()).collect();
            let records = &self.records;
            let mut grid = Grid::new(
                ui,
                "linearity_sweep_grid",
                &LINEARITY_HEADERS,
                ids,
                |r, c| Self::build_linearity_cell(&records[r], c).0,
            );
            grid.state.active_record = self.link.selected();
            if let Some(target) = self.link.take_scroll() {
                grid.state.scroll_target = Some(target);
                #[cfg(test)]
                ui.ctx()
                    .data_mut(|d| d.insert_temp(egui::Id::new(TEST_TABLE_SCROLL), target));
            }
            grid.toolbar(ui);
            ui.add_space(2.0);

            let mut deferred_open_pdf: Option<PathBuf> = None;
            let suncal_reports = &self.suncal_reports;
            let scroll_out = crate::theme::show_bidirectional_table(
                ui,
                "linearity_sweep_records_hscroll",
                36.0,
                80.0,
                None,
                |ui, tbl_h| {
                    let mut table = TableBuilder::new(ui)
                        .id_salt("linearity_sweep_records_tbl")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(80.0)
                        .max_scroll_height(tbl_h)
                        .column(Column::initial(42.0))
                        .column(Column::initial(40.0))
                        .column(Column::initial(62.0))
                        .column(Column::initial(112.0))
                        .column(Column::initial(126.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(92.0))
                        .column(Column::initial(86.0))
                        .column(Column::initial(62.0))
                        .column(Column::remainder().at_least(210.0));

                    if let Some(target) = grid.scroll_target() {
                        table = table.scroll_to_row(target, None);
                    }

                    table
                .header(22.0, |mut h| {
                    for (c, title) in LINEARITY_HEADERS.iter().enumerate() {
                        let resp = grid.column(&mut h, true, |ui| {
                            ui.label(RichText::new(*title).size(12.0).strong());
                        });
                        grid.header(&resp, c);
                    }
                })
                .body(|body| {
                    body.rows(22.0, records.len(), |mut row| {
                        let r = row.index();
                        row.set_selected(grid.selected_row(r) || grid.is_all_selected());
                        for c in 0..LINEARITY_HEADERS.len() {
                            let resp = grid.column(&mut row, false, |ui| {
                                let (_, text) = Self::build_linearity_cell(&records[r], c);
                                if c == 6 {
                                    ui.label(
                                        RichText::new(text)
                                            .monospace()
                                            .strong()
                                            .color(pal.good),
                                    );
                                } else if c == 9 {
                                    ui.horizontal(|ui| {
                                        if let Some((yaml_p, pdf_p)) =
                                            suncal_reports.get(&records[r].step_index)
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
                                                        "Open Sandia Suncal PDF report:\nPDF: {}\nYAML: {}",
                                                        pdf_p.display(),
                                                        yaml_p.display()
                                                    ))
                                                    .clicked()
                                            {
                                                deferred_open_pdf = Some(pdf_p.clone());
                                            }
                                        }
                                        ui.label(RichText::new(text).monospace());
                                    });
                                } else {
                                    ui.label(RichText::new(text).monospace());
                                }
                            });
                            grid.cell(&resp, r, c);
                        }
                    });
                })
                },
            );

            if let Some(activated) =
                crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out)
            {
                self.link.pin(activated);
            }
            if let Some(pdf_p) = deferred_open_pdf {
                crate::app::Cal5700App::open_file_with_os_default(&pdf_p);
            }
        });
    }

    pub fn build_linearity_cell(
        r: &LinearityPointRecord,
        col: usize,
    ) -> (crate::grid::Cell, String) {
        use crate::grid::Cell;
        let disp_u = pandora_instruments::units::display_unit_symbol(&r.unit);
        match col {
            0 => {
                let s = (r.step_index + 1).to_string();
                (Cell::number(&s, (r.step_index + 1) as f64, ""), s)
            }
            1 => {
                let s = (r.sweep_order_index + 1).to_string();
                (Cell::number(&s, (r.sweep_order_index + 1) as f64, ""), s)
            }
            2 => {
                let s = format!("{:+.1}%", r.pct_full_scale);
                (Cell::number(&s, r.pct_full_scale, "%"), s)
            }
            3 => {
                let s = format!("{:+.7} {disp_u}", r.nominal);
                (Cell::number(&s, r.nominal, disp_u), s)
            }
            4 => {
                let s = format!("{:+.8} {disp_u}", r.measured_mean);
                (Cell::number(&s, r.measured_mean, disp_u), s)
            }
            5 => {
                let s = format!("{:+.3} ppm FS", r.raw_error_ppm_fs);
                (Cell::number(&s, r.raw_error_ppm_fs, "ppm FS"), s)
            }
            6 => {
                let s = format!("{:+.3} ppm FS", r.inl_residual_ppm_fs);
                (Cell::number(&s, r.inl_residual_ppm_fs, "ppm FS"), s)
            }
            7 => {
                let s = format!("±{:.3} ppm FS", r.stdev_ppm_fs);
                (Cell::number(&s, r.stdev_ppm_fs, "ppm FS"), s)
            }
            8 => {
                let t_s = r
                    .meter_temp_c
                    .map(|t| format!("{t:.2}"))
                    .unwrap_or_else(|| "—".into());
                let cell = if let Some(t) = r.meter_temp_c {
                    Cell::number(&t_s, t, "°C")
                } else {
                    Cell::empty(&t_s)
                };
                (cell, t_s)
            }
            9 => {
                let env_str = match (r.env_temp_c, r.env_rh_pct, r.env_pressure_hpa) {
                    (Some(et), Some(rh), Some(pr)) => {
                        format!("n={} • {et:.2}°C • {rh:.1}%RH • {pr:.1}hPa", r.kept_samples)
                    }
                    (Some(et), Some(rh), None) => {
                        format!("n={} • {et:.2}°C • {rh:.1}%RH", r.kept_samples)
                    }
                    (Some(et), None, _) => {
                        format!("n={} • Lab {et:.2}°C", r.kept_samples)
                    }
                    _ if !r.aux_readings.is_empty() => {
                        format!("n={} (+{} aux DMMs)", r.kept_samples, r.aux_readings.len())
                    }
                    _ => format!("n={}", r.kept_samples),
                };
                let cell = Cell::compound(
                    &env_str,
                    vec![
                        ("Samples", Some(r.kept_samples as f64)),
                        ("Temp [°C]", r.env_temp_c),
                        ("RH [%]", r.env_rh_pct),
                        ("Pressure [hPa]", r.env_pressure_hpa),
                    ],
                );
                (cell, env_str)
            }
            _ => (Cell::empty(""), String::new()),
        }
    }
}

pub const LINEARITY_HEADERS: [&str; 10] = [
    "Step",
    "Ord",
    "% FS",
    "Nominal",
    "Measured Mean",
    "Raw [ppm FS]",
    "INL [ppm FS]",
    "1σ [ppm FS]",
    "DMM_int [°C]",
    "Kept / Lab THP",
];

/// Combined workspace view hosting [`ServiceFunctionsPanel`] (`57xxCal` only) and [`LinearitySweepPanel`]
/// (`57xxCal` & `DatronCal`).
#[derive(Debug, Clone, Default)]
pub struct CalCheckAndLinearityWorkspace {
    pub active_subtab: usize,
    pub service: ServiceFunctionsPanel,
    pub linearity: LinearitySweepPanel,
}

impl CalCheckAndLinearityWorkspace {
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &mut RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
        completed_results: &[RangePointResult],
        is_busy: bool,
        campaign_paused: bool,
    ) {
        let is_datron = config.calibrator_family.is_datron();
        if is_datron {
            self.active_subtab = 1;
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(if is_datron {
                    "DUT Linearity & AC Flatness Sweep"
                } else {
                    "Service Diagnostics & DUT Linearity"
                })
                .size(21.0)
                .strong(),
            );
            if !is_datron {
                ui.separator();
                ui.selectable_value(
                    &mut self.active_subtab,
                    0,
                    RichText::new("1. Service Functions & CalCheck")
                        .size(13.5)
                        .strong(),
                );
                ui.selectable_value(
                    &mut self.active_subtab,
                    1,
                    RichText::new("2. Linearity / AC Flatness Sweep")
                        .size(13.5)
                        .strong(),
                );
            }
        });
        ui.add_space(6.0);

        if self.active_subtab == 0 && !is_datron {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.service.show(
                        ui,
                        pal,
                        config,
                        channels,
                        calibrator_state,
                        completed_results,
                        is_busy,
                    );
                });
        } else {
            self.linearity.show(
                ui,
                pal,
                config,
                channels,
                calibrator_state,
                meter_state,
                None,
                is_busy,
                campaign_paused,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_linearity_only(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &mut RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
        meter_5790a_state: Option<&Fluke5790ALiveState>,
        is_busy: bool,
        campaign_paused: bool,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("Linearity Sweep (Best-Fit INL)")
                    .size(21.0)
                    .strong(),
            );
        });
        ui.add_space(6.0);
        self.linearity.show(
            ui,
            pal,
            config,
            channels,
            calibrator_state,
            meter_state,
            meter_5790a_state,
            is_busy,
            campaign_paused,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_calcheck_history_filters_corrupted_outliers() {
        let rows = vec![
            CalCheckHistoryRow {
                captured_at_utc: "2026-12-01T00:00:00Z".into(),
                model: "5720A".into(),
                serial: "0000100".into(),
                firmware: "V1.4".into(),
                cal_date: "2026-01-01".into(),
                zero_date: "2026-12-01".into(),
                cal_days: 100,
                cal_temp_c: 23.0,
                constant_or_range: "DC11V".into(),
                shift_ppm_or_val: 1.42,
                fault_count: 0,
            },
            CalCheckHistoryRow {
                captured_at_utc: "2026-12-01T00:00:00Z".into(),
                model: "5720A".into(),
                serial: "0000100".into(),
                firmware: "V1.4".into(),
                cal_date: "2026-01-01".into(),
                zero_date: "2026-12-01".into(),
                cal_days: 100,
                cal_temp_c: 23.0,
                constant_or_range: "SERIAL_GLITCH".into(),
                shift_ppm_or_val: 7_500_000.0,
                fault_count: 0,
            },
        ];
        let cleaned = sanitize_calcheck_history_rows(rows);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].constant_or_range, "DC11V");
    }

    fn lin_rec(step: usize, nominal: f64, aux: bool) -> LinearityPointRecord {
        LinearityPointRecord {
            step_index: step,
            sweep_order_index: step,
            completed_at: chrono::DateTime::<Utc>::from_timestamp(1_700_000_000 + step as i64, 0)
                .unwrap(),
            function: "DCV".into(),
            range_token: "DC11V".into(),
            pct_full_scale: nominal * 10.0,
            nominal,
            unit: "V".into(),
            freq_hz: 0.0,
            measured_mean: nominal,
            measured_median: nominal,
            raw_error_ppm_fs: step as f64 * 0.05,
            inl_residual_ppm_fs: 0.0,
            stdev_ppm_fs: 0.02,
            kept_samples: 10,
            discarded_samples: 0,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            aux_readings: if aux {
                vec![pandora_core::LinearityMeterReading {
                    label: "Aux A".into(),
                    measured_mean: nominal + 1e-4 * (step * step) as f64,
                    raw_error_ppm_fs: 1.0 + step as f64 * 0.1,
                    inl_residual_ppm_fs: 0.0,
                    stdev_ppm_fs: 0.02,
                    meter_temp_c: None,
                    raw_readings: Vec::new(),
                    discarded_readings: Vec::new(),
                }]
            } else {
                Vec::new()
            },
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        }
    }

    /// Four steps captured out of setpoint order, so row position and curve position differ.
    fn lin_panel(aux: bool) -> LinearitySweepPanel {
        let mut p = LinearitySweepPanel::default();
        p.sweep.full_scale_value = 10.0;
        p.sweep.smoothing_window = 1;
        for (step, nominal) in [(0, 5.0), (1, -10.0), (2, 0.0), (3, 10.0)] {
            p.on_point_completed(lin_rec(step, nominal, aux));
        }
        p
    }

    #[test]
    fn plot_order_is_by_setpoint_and_maps_back_to_rows() {
        let p = lin_panel(false);
        assert_eq!(linearity_plot_order(&p.records), vec![1, 2, 0, 3]);
        assert_eq!(linearity_plot_order(&[]), Vec::<usize>::new());
    }

    #[test]
    fn linearity_row_keys_follow_the_step_not_its_position() {
        let a = lin_rec(0, 1.0, false);
        let b = lin_rec(1, 2.0, false);
        let before = linearity_row_keys(&[a.clone(), b.clone()]);
        let after = linearity_row_keys(&[a.clone(), b.clone(), lin_rec(2, 3.0, false)]);
        assert_eq!(before[..], after[..2]);
        let mut later = a.clone();
        later.completed_at += chrono::Duration::seconds(30);
        assert_ne!(linearity_row_keys(&[a])[0], linearity_row_keys(&[later])[0]);
        let dup = linearity_row_keys(&[b.clone(), b]);
        assert_ne!(dup[0], dup[1]);
    }

    #[test]
    fn linearity_rows_arriving_while_pinned_do_not_move_the_selection() {
        let mut p = lin_panel(false);
        assert_eq!(p.selected_record_idx(), None);
        assert!(p.link.select_from_plot(2));
        let key = p.link.pinned_key().cloned();
        p.on_point_completed(lin_rec(4, 2.5, false));
        p.on_point_completed(lin_rec(5, 7.5, false));
        assert_eq!(p.selected_record_idx(), Some(2));
        assert_eq!(p.link.pinned_key().cloned(), key);
        let mut all = p.records.clone();
        all.insert(0, lin_rec(9, -5.0, false));
        p.on_sweep_completed(all, false);
        assert_eq!(p.selected_record_idx(), Some(3));
        p.on_sweep_completed(vec![lin_rec(0, 1.0, false)], false);
        assert_eq!(p.selected_record_idx(), None);
        assert!(!p.link.is_pinned());
    }

    fn run_lin<'a>(panel: &'a mut LinearitySweepPanel) -> impl FnMut(&egui::Context) + 'a {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut config = RunConfiguration::default();
        let pal = Palette::for_mode(crate::theme::ThemeMode::Dark);
        move |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(
                    ui,
                    &pal,
                    &mut config,
                    &channels,
                    None,
                    None,
                    None,
                    false,
                    false,
                );
            });
        }
    }

    fn settle(ctx: &egui::Context, run: &mut dyn FnMut(&egui::Context), t: &mut f64) {
        for _ in 0..3 {
            crate::linked_plot::sim::frame(ctx, vec![], egui::Modifiers::NONE, t, run);
        }
    }

    fn lin_marks(ctx: &egui::Context) -> Vec<(usize, egui::Pos2)> {
        ctx.data(|d| d.get_temp::<Vec<(usize, egui::Pos2)>>(egui::Id::new(TEST_MARK_POSITIONS)))
            .expect("the plot published its mark positions")
    }

    #[test]
    fn a_selecting_click_on_a_mark_pins_its_row_and_scrolls_the_table() {
        let mut panel = lin_panel(true);
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut run = run_lin(&mut panel);
        settle(&ctx, &mut run, &mut t);
        let marks = lin_marks(&ctx);
        // Primary and auxiliary meter: two marks per row.
        assert_eq!(marks.len(), 8);
        // Row 0 is the +5 V step, drawn third in the curve.
        let primary = marks.iter().find(|m| m.0 == 0).unwrap().1;
        crate::linked_plot::sim::click(
            &ctx,
            primary,
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            &mut t,
            &mut run,
        );
        drop(run);
        assert_eq!(panel.selected_record_idx(), Some(0));
        assert_eq!(
            panel.link.pinned_key(),
            Some(&linearity_row_keys(&panel.records)[0])
        );
        assert_eq!(
            ctx.data(|d| d.get_temp::<usize>(egui::Id::new(TEST_TABLE_SCROLL))),
            Some(0)
        );
        // Clicking the auxiliary meter's mark selects its row too, here row 3 (the +10 V step).
        assert_ne!(
            marks.iter().find(|m| m.0 == 3).unwrap().1,
            marks.iter().rfind(|m| m.0 == 3).unwrap().1,
            "the auxiliary mark sits apart from the primary one"
        );
        let mut run = run_lin(&mut panel);
        let aux = *marks.iter().rfind(|m| m.0 == 3).unwrap();
        crate::linked_plot::sim::click(
            &ctx,
            aux.1,
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            &mut t,
            &mut run,
        );
        drop(run);
        assert_eq!(panel.selected_record_idx(), Some(3));
        // A new step arrives: the selection stays on the same step.
        panel.on_point_completed(lin_rec(4, 2.5, true));
        let mut run = run_lin(&mut panel);
        settle(&ctx, &mut run, &mut t);
        drop(run);
        assert_eq!(panel.selected_record_idx(), Some(3));
    }

    #[test]
    fn linearity_other_gestures_and_empty_plot_clicks_do_not_select() {
        let mut panel = lin_panel(false);
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut run = run_lin(&mut panel);
        settle(&ctx, &mut run, &mut t);
        let at = lin_marks(&ctx)[1].1;
        let gestures = [
            (egui::PointerButton::Primary, egui::Modifiers::CTRL),
            (egui::PointerButton::Primary, egui::Modifiers::SHIFT),
            (egui::PointerButton::Primary, egui::Modifiers::ALT),
            (egui::PointerButton::Secondary, egui::Modifiers::NONE),
            (egui::PointerButton::Middle, egui::Modifiers::NONE),
        ];
        for (button, mods) in gestures {
            crate::linked_plot::sim::click(&ctx, at, button, mods, &mut t, &mut run);
        }
        let empty = egui::pos2(at.x + 30.0, at.y + 70.0);
        crate::linked_plot::sim::click(
            &ctx,
            empty,
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            &mut t,
            &mut run,
        );
        drop(run);
        assert_eq!(panel.selected_record_idx(), None);
        assert!(!panel.link.is_pinned());
    }

    #[test]
    fn linearity_panel_renders_with_a_pinned_row_and_with_none() {
        for aux in [false, true] {
            for raw in [false, true] {
                let mut panel = lin_panel(aux);
                panel.plot_raw_error_instead_of_inl = raw;
                let ctx = egui::Context::default();
                let mut t = 0.0;
                let mut run = run_lin(&mut panel);
                settle(&ctx, &mut run, &mut t);
                drop(run);
                assert_eq!(panel.selected_record_idx(), None);
                panel.link.select_from_plot(1);
                let mut run = run_lin(&mut panel);
                settle(&ctx, &mut run, &mut t);
                drop(run);
                assert_eq!(panel.selected_record_idx(), Some(1));
                panel.link.follow_live();
                let mut run = run_lin(&mut panel);
                settle(&ctx, &mut run, &mut t);
                drop(run);
                assert_eq!(panel.selected_record_idx(), None);
            }
        }
    }

    #[test]
    fn classify_calcheck_function_splits_all_functions_and_legacy_tokens() {
        assert_eq!(
            classify_calcheck_function("REF_6.5V"),
            CalShiftFunctionGroup::Ref
        );
        assert_eq!(
            classify_calcheck_function("DCV 220 mV (+FS)"),
            CalShiftFunctionGroup::Dcv
        );
        assert_eq!(
            classify_calcheck_function("DC11V"),
            CalShiftFunctionGroup::Dcv
        );
        assert_eq!(
            classify_calcheck_function("DCI 22 mA (-FS)"),
            CalShiftFunctionGroup::Dci
        );
        assert_eq!(
            classify_calcheck_function("DC22MA"),
            CalShiftFunctionGroup::Dci
        );
        assert_eq!(
            classify_calcheck_function("ACV 2.2 V (1.0000 MHz)"),
            CalShiftFunctionGroup::Acv
        );
        assert_eq!(
            classify_calcheck_function("AC220MV"),
            CalShiftFunctionGroup::Acv
        );
        assert_eq!(
            classify_calcheck_function("ACI 220 uA (7.000 kHz)"),
            CalShiftFunctionGroup::Aci
        );
        assert_eq!(
            classify_calcheck_function("AC220UA"),
            CalShiftFunctionGroup::Aci
        );
        assert_eq!(
            classify_calcheck_function("OHM 10 kΩ"),
            CalShiftFunctionGroup::Ohm
        );
        assert_eq!(
            classify_calcheck_function("OHM10K"),
            CalShiftFunctionGroup::Ohm
        );
        assert_eq!(
            classify_calcheck_function("WBV 1.1 V (10.000 MHz)"),
            CalShiftFunctionGroup::Wbv
        );
        assert_eq!(
            classify_calcheck_function("CUSTOM_CONST"),
            CalShiftFunctionGroup::Other
        );
        assert_eq!(
            CalShiftFunctionGroup::Dcv.strip_prefix("DCV 11 V (+FS)"),
            "11 V (+FS)"
        );
        assert_eq!(
            CalShiftFunctionGroup::Wbv.strip_prefix("WBV 1.1 V (FS)"),
            "1.1 V (FS)"
        );
    }

    #[test]
    fn service_panel_handles_calcheck_and_cal_rpt_cal_independently_and_renders() {
        use pandora_instruments::fluke5700::CalCheckShiftEntry;

        let dir = std::env::temp_dir().join("pandora_service_panel_cal_rpt_test");
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(&dir);

        let mut panel = ServiceFunctionsPanel::default();
        let check_sum = CalCheckSummary {
            captured_at_utc: "2026-12-23T06:00:00Z".into(),
            model: "Fluke5720A".into(),
            serial: "0000100".into(),
            firmware: "1.8+B+*".into(),
            cal_date: "5/16/26".into(),
            zero_date: "12/08/26".into(),
            cal_days: 209,
            cal_temp_c: 26.4,
            raw_report: "DC11V, 0.10\nOHM10K, -0.20".into(),
            shifts: vec![
                CalCheckShiftEntry {
                    constant_or_range: "DCV 11 V (+FS)".into(),
                    shift_ppm_or_val: 0.10,
                    raw_line: "DCV 11 V (+FS)".into(),
                    ..Default::default()
                },
                CalCheckShiftEntry {
                    constant_or_range: "OHM 10 kΩ".into(),
                    shift_ppm_or_val: -0.20,
                    raw_line: "OHM 10 kΩ".into(),
                    ..Default::default()
                },
            ],
            faults: Vec::new(),
            history_csv_path: None,
            report_title: "Last CalCheck Report (CAL_RPT? CHECK)".into(),
            report_txt_path: None,
            is_cal_report: false,
        };
        panel.on_calcheck_completed(check_sum, &dir);
        assert_eq!(panel.active_report_kind, FlukeCalReportKind::CalCheck);
        assert!(panel.last_calcheck.is_some());
        assert!(panel.last_cal_report.is_none());

        let cal_sum = CalCheckSummary {
            captured_at_utc: "2026-12-23T06:05:00Z".into(),
            model: "Fluke5720A".into(),
            serial: "0000100".into(),
            firmware: "1.8+B+*".into(),
            cal_date: "5/16/26".into(),
            zero_date: "12/08/26".into(),
            cal_days: 209,
            cal_temp_c: 26.4,
            raw_report: "FLUKE CORPORATION S/N 0000100 5720A OUTPUT CALIBRATION\n----\nDC VOLTAGE OUTPUT SHIFTS\n220 mV +FS 0.00000 mV 0.00199 mV 9.04 ppm 7.27 ppm 124.33\n".into(),
            shifts: vec![
                CalCheckShiftEntry {
                    constant_or_range: "DCV 220 mV (+FS)".into(),
                    shift_ppm_or_val: 9.04,
                    raw_line: "220 mV +FS".into(),
                    ..Default::default()
                },
                CalCheckShiftEntry {
                    constant_or_range: "WBV 1.1 V (FS)".into(),
                    shift_ppm_or_val: 91.0,
                    raw_line: "1.1 V FS".into(),
                    ..Default::default()
                },
            ],
            faults: Vec::new(),
            history_csv_path: None,
            report_title: "Last Artifact Adjustment Report (CAL_RPT? CAL)".into(),
            report_txt_path: None,
            is_cal_report: true,
        };
        panel.on_calcheck_completed(cal_sum, &dir);
        assert_eq!(
            panel.active_report_kind,
            FlukeCalReportKind::OutputCalibration
        );
        assert!(panel.last_calcheck.is_some());
        assert!(panel.last_cal_report.is_some());

        // Render both modes headlessly in egui to ensure zero panics in split charts & resizable sections
        let ctx = egui::Context::default();
        let pal = Palette::for_mode(crate::theme::ThemeMode::Dark);
        let cfg = RunConfiguration::default();
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let screen = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 900.0),
        ));
        for kind in [
            FlukeCalReportKind::CalCheck,
            FlukeCalReportKind::OutputCalibration,
        ] {
            panel.active_report_kind = kind;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: screen,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            panel.show(ui, &pal, &cfg, &channels, None, &[], false);
                        });
                    });
                },
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod linearity_grid_regression_tests {
    use super::*;

    #[test]
    fn test_linearity_cell_building_including_env() {
        let rec = LinearityPointRecord {
            step_index: 0,
            function: "DCV".into(),
            range_token: "DC11V".into(),
            freq_hz: 0.0,
            measured_median: 10.000012,
            sweep_order_index: 0,
            nominal: 10.0,
            pct_full_scale: 100.0,
            unit: "V".into(),
            measured_mean: 10.000012,
            stdev_ppm_fs: 0.12,
            raw_error_ppm_fs: 1.2,
            inl_residual_ppm_fs: -0.3,
            kept_samples: 20,
            discarded_samples: 0,
            meter_temp_c: Some(25.3),
            env_temp_c: Some(23.1),
            env_rh_pct: Some(40.5),
            env_pressure_hpa: Some(1012.8),
            aux_readings: Vec::new(),
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            completed_at: Utc::now(),
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        };

        // Gutter / column 0
        let (_, c0) = LinearitySweepPanel::build_linearity_cell(&rec, 0);
        assert_eq!(c0, "1");

        // Step Ord
        let (_, c1) = LinearitySweepPanel::build_linearity_cell(&rec, 1);
        assert_eq!(c1, "1");

        // % FS
        let (_, c2) = LinearitySweepPanel::build_linearity_cell(&rec, 2);
        assert_eq!(c2, "+100.0%");

        // DMM temp
        let (_, c8) = LinearitySweepPanel::build_linearity_cell(&rec, 8);
        assert_eq!(c8, "25.30");

        // Env THP compound string contains pressure, temp, RH
        let (_, c9) = LinearitySweepPanel::build_linearity_cell(&rec, 9);
        assert!(c9.contains("1012.8hPa"));
        assert!(c9.contains("23.10°C"));
        assert!(c9.contains("40.5%RH"));
    }

    #[test]
    fn linearity_chart_split_keeps_user_dragged_height_across_frames() {
        let make_rec = |idx: usize, pct: f64| LinearityPointRecord {
            step_index: idx,
            function: "DCV".into(),
            range_token: "DC11V".into(),
            freq_hz: 0.0,
            measured_median: pct * 0.1,
            sweep_order_index: idx,
            nominal: pct * 0.1,
            pct_full_scale: pct,
            unit: "V".into(),
            measured_mean: pct * 0.1,
            stdev_ppm_fs: 0.08,
            raw_error_ppm_fs: 0.4,
            inl_residual_ppm_fs: (idx as f64 - 2.0) * 0.05,
            kept_samples: 10,
            discarded_samples: 0,
            meter_temp_c: Some(25.0),
            env_temp_c: Some(23.0),
            env_rh_pct: Some(45.0),
            env_pressure_hpa: Some(1013.0),
            aux_readings: Vec::new(),
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            completed_at: Utc::now(),
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        };

        for (vp_w, vp_h, target_heights) in [
            (1280.0_f32, 900.0_f32, &[220.0_f32, 340.0, 520.0][..]),
            (820.0_f32, 900.0_f32, &[240.0_f32, 380.0][..]),
        ] {
            let mut panel = LinearitySweepPanel::default();
            for i in 0..6 {
                panel.records.push(make_rec(i, -100.0 + (i as f64) * 40.0));
            }
            let ctx = egui::Context::default();
            crate::theme::apply_theme(&ctx, crate::theme::ThemeMode::Dark, 1.0);
            let pal = Palette::for_mode(crate::theme::ThemeMode::Dark);
            let cfg = RunConfiguration::default();
            let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
            let screen = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(vp_w, vp_h),
            ));

            let run_frame = |panel: &mut LinearitySweepPanel, events: Vec<egui::Event>| {
                let mut frame_cfg = cfg.clone();
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: screen,
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            panel.show(
                                ui,
                                &pal,
                                &mut frame_cfg,
                                &channels,
                                None,
                                None,
                                None,
                                false,
                                false,
                            );
                        });
                    },
                );
            };

            // Initial settle
            for _ in 0..4 {
                run_frame(&mut panel, vec![]);
            }
            let initial_top = panel
                .last_table_panel_rect
                .expect("table panel rendered")
                .top();
            // Compute the top of the chart split panel by reading the table top minus default height
            for &desired_delta_y in target_heights {
                let cur_top = panel
                    .last_table_panel_rect
                    .expect("table panel rendered")
                    .top();
                // Drag the TopBottomPanel resize bar (right above the table panel) to a new Y position
                let sep_y = cur_top - 5.0;
                // Position relative to the top of the viewport (header is ~110-160px)
                let base_y = (initial_top - 450.0).max(120.0);
                let drag_to_y = (base_y + desired_delta_y).clamp(base_y + 215.0, vp_h - 135.0);
                let x = vp_w * 0.5;
                run_frame(
                    &mut panel,
                    vec![
                        egui::Event::PointerMoved(egui::pos2(x, sep_y)),
                        egui::Event::PointerButton {
                            pos: egui::pos2(x, sep_y),
                            button: egui::PointerButton::Primary,
                            pressed: true,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
                run_frame(
                    &mut panel,
                    vec![egui::Event::PointerMoved(egui::pos2(x, drag_to_y))],
                );
                run_frame(
                    &mut panel,
                    vec![egui::Event::PointerButton {
                        pos: egui::pos2(x, drag_to_y),
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
                run_frame(&mut panel, vec![]);

                let locked_top = panel
                    .last_table_panel_rect
                    .expect("table panel rendered")
                    .top();
                // Run 15 more frames (including live points arriving) and ensure zero drift
                for f in 0..15 {
                    if f == 7 {
                        let next_i = panel.records.len();
                        panel.records.push(make_rec(next_i, 75.0));
                    }
                    run_frame(&mut panel, vec![]);
                    let after_top = panel
                        .last_table_panel_rect
                        .expect("table panel rendered")
                        .top();
                    assert!(
                        (after_top - locked_top).abs() < 0.5,
                        "Linearity chart height drifted on vp=({vp_w}x{vp_h}) target={desired_delta_y} frame={f}: locked_top={locked_top:.2}, after_top={after_top:.2}"
                    );
                }
            }
        }
    }

    #[test]
    fn test_calcheck_history_cell_building() {
        let row = CalCheckHistoryRow {
            captured_at_utc: "2026-12-10T12:00:00Z".into(),
            model: "5720A".into(),
            serial: "1234567".into(),
            firmware: "V1.0".into(),
            cal_date: "2026-01-01".into(),
            zero_date: "2026-06-01".into(),
            cal_days: 180,
            cal_temp_c: 22.8,
            constant_or_range: "DC10V".into(),
            shift_ppm_or_val: 0.85,
            fault_count: 0,
        };

        let (_, c0) = ServiceFunctionsPanel::build_calcheck_history_cell(&row, 0);
        assert_eq!(c0, "2026-12-10T12:00:00Z");

        let (_, c1) = ServiceFunctionsPanel::build_calcheck_history_cell(&row, 1);
        assert_eq!(c1, "DC10V");

        let (_, c2) = ServiceFunctionsPanel::build_calcheck_history_cell(&row, 2);
        assert_eq!(c2, "+0.8500 ppm");

        let (_, c3) = ServiceFunctionsPanel::build_calcheck_history_cell(&row, 3);
        assert_eq!(c3, "22.80");

        let (_, c4) = ServiceFunctionsPanel::build_calcheck_history_cell(&row, 4);
        assert_eq!(c4, "180");
    }

    #[test]
    fn linearity_headers_use_square_brackets_and_dmm_int_title() {
        assert_eq!(LINEARITY_HEADERS[5], "Raw [ppm FS]");
        assert_eq!(LINEARITY_HEADERS[6], "INL [ppm FS]");
        assert_eq!(LINEARITY_HEADERS[7], "1σ [ppm FS]");
        assert_eq!(LINEARITY_HEADERS[8], "DMM_int [°C]");

        let presets = range_presets_for("DCV", false, true);
        assert!(presets.iter().any(|(_, tok, _, _)| *tok == "DIV220MV"));
        assert!(presets.iter().any(|(_, tok, _, _)| *tok == "DIV2.2V"));
    }
}
