//! Dedicated Deep CalCheck / CalReport Analyzer & A/B Comparison Studio workspace panel
//! (`Pandora-Calibration` 0.7.x).
//!
//! Provides:
//! - Strict Per-S/N Dataset Isolation (`<output_dir>/calibrators/<MODEL>_SN_<SERIAL>/`)
//! - Non-destructive migration of legacy flat CSVs
//! - Historical Constant & Shift Trend plots
//! - Drift & Thermal Analytics (OLS, Theil-Sen robust slope, Step-Jump detection, 30/90/180/365d forecasts)
//! - Same-Instrument Time A/B and Cross-Instrument S/N A/B Comparison Studio
//! - Isolated per-S/N CSV and PDF report exports

use crate::theme::{
    bounded_dynamic_y_axis_formatter, bounded_dynamic_y_grid_spacer, card_frame,
    draw_external_legend, draw_pill, resizable_chart_handle, resizable_chart_height, LegendGlyph,
    Palette,
};
use eframe::egui::{self, Color32, RichText};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, HLine, Line, LineStyle, MarkerShape, Points};
use pandora_analysis::cal_deep_analyzer::{
    analyze_calcheck_history, compute_ab_comparison, export_ab_comparison_csv,
    export_deep_analysis_csv, list_isolated_calibrator_stores,
    migrate_flat_calcheck_csv_to_sn_store, AbComparisonMode, AbComparisonReport, AbDeltaStatus,
    DeepCalAnalysisReport, IsolatedCalibratorStore,
};
use pandora_instruments::fluke5700::CalCheckHistoryRow;
use pandora_reporting::write_deep_cal_pdf_report;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct CalDeepAnalyzerPanel {
    /// 0 = Historical Trends, 1 = Drift & Thermal Analytics, 2 = A/B Comparison Studio
    pub subtab: usize,
    /// false = CalCheck (`calcheck_history.csv`), true = CalReport Shifts (`cal_shifts_history.csv`)
    pub use_cal_shifts: bool,
    pub discovered_stores: Vec<IsolatedCalibratorStore>,
    pub selected_store_idx: usize,
    pub active_rows: Vec<CalCheckHistoryRow>,
    pub cached_report: Option<DeepCalAnalysisReport>,
    pub selected_constant: Option<String>,
    pub group_filter: String,
    pub search_filter: String,
    // A/B Comparison Studio state
    pub ab_mode: AbComparisonMode,
    pub ab_time_idx_a: usize,
    pub ab_time_idx_b: usize,
    pub ab_store_idx_a: usize,
    pub ab_store_idx_b: usize,
    pub cached_ab: Option<AbComparisonReport>,
    pub status_banner: Option<(bool, String, Option<PathBuf>)>,
    pub export_modal: Option<(String, PathBuf)>,
    pub initial_scan_done: bool,
    /// Tracks active IAL bench personality (`<model>::<serial>`) so switching instruments
    /// automatically scopes Deep-Cal datasets to the active instrument personality.
    pub active_personality_key: String,
}

impl Default for CalDeepAnalyzerPanel {
    fn default() -> Self {
        Self {
            subtab: 0,
            use_cal_shifts: false,
            discovered_stores: Vec::new(),
            selected_store_idx: 0,
            active_rows: Vec::new(),
            cached_report: None,
            selected_constant: None,
            group_filter: "ALL".to_string(),
            search_filter: String::new(),
            ab_mode: AbComparisonMode::SameInstrumentTime,
            ab_time_idx_a: 0,
            ab_time_idx_b: 0,
            ab_store_idx_a: 0,
            ab_store_idx_b: 0,
            cached_ab: None,
            status_banner: None,
            export_modal: None,
            initial_scan_done: false,
            active_personality_key: String::new(),
        }
    }
}

fn personality_model_matches(store_model: &str, active_model: &str) -> bool {
    let norm = |s: &str| -> String {
        s.chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_uppercase()
    };
    let sm = norm(store_model);
    let am = norm(active_model);
    if am.is_empty() || sm.is_empty() {
        return true;
    }
    if sm == am || sm.contains(&am) || am.contains(&sm) {
        return true;
    }
    // Compare model number tokens (e.g. "5450A", "5720A", "4808", "5440B")
    let digits = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_digit()).collect() };
    let sd = digits(&sm);
    let ad = digits(&am);
    !ad.is_empty() && sd == ad
}

impl CalDeepAnalyzerPanel {
    /// Refreshes the list of isolated per-S/N calibrator stores under `<output_dir>/calibrators/`,
    /// scoped strictly to the active IAL bench personality (`active_model`).
    pub fn refresh_stores_for_personality(
        &mut self,
        output_dir: &Path,
        active_model: &str,
        active_serial: &str,
    ) {
        let all = list_isolated_calibrator_stores(output_dir);
        self.discovered_stores = all
            .into_iter()
            .filter(|s| personality_model_matches(&s.model, active_model))
            .collect();
        self.initial_scan_done = true;
        self.active_personality_key = format!("{active_model}::{active_serial}");
        // Prefer exact serial match for the active personality if present.
        if let Some(exact_idx) = self
            .discovered_stores
            .iter()
            .position(|s| !active_serial.is_empty() && s.serial.eq_ignore_ascii_case(active_serial))
        {
            self.selected_store_idx = exact_idx;
        } else if self.selected_store_idx >= self.discovered_stores.len() {
            self.selected_store_idx = 0;
        }
        if self.ab_store_idx_a >= self.discovered_stores.len() {
            self.ab_store_idx_a = 0;
        }
        if self.ab_store_idx_b >= self.discovered_stores.len() {
            self.ab_store_idx_b = self.discovered_stores.len().saturating_sub(1);
        }
        if self.discovered_stores.is_empty() {
            self.active_rows.clear();
            self.cached_report = None;
            self.cached_ab = None;
        } else {
            self.reload_active_store();
        }
    }

    /// Refreshes the list of isolated per-S/N calibrator stores under `<output_dir>/calibrators/`.
    pub fn refresh_stores(&mut self, output_dir: &Path) {
        let active_model = self
            .active_personality_key
            .split("::")
            .next()
            .unwrap_or("")
            .to_string();
        let active_serial = self
            .active_personality_key
            .split("::")
            .nth(1)
            .unwrap_or("")
            .to_string();
        self.refresh_stores_for_personality(output_dir, &active_model, &active_serial);
    }

    pub fn reload_active_store(&mut self) {
        let Some(store) = self.discovered_stores.get(self.selected_store_idx).cloned() else {
            return;
        };
        let csv_path = if self.use_cal_shifts {
            &store.cal_shifts_csv
        } else {
            &store.calcheck_csv
        };
        let rows = pandora_core::load_calcheck_csv(csv_path).unwrap_or_default();
        self.load_rows_for_analysis(
            &store.model,
            &store.serial,
            if self.use_cal_shifts {
                "CalReport Shifts"
            } else {
                "CalCheck History"
            },
            rows,
        );
    }

    pub fn load_rows_for_analysis(
        &mut self,
        model: &str,
        serial: &str,
        dataset_label: &str,
        rows: Vec<CalCheckHistoryRow>,
    ) {
        let report = analyze_calcheck_history(model, serial, dataset_label, &rows);
        if self.selected_constant.as_ref().map_or(true, |c| {
            !report.series.iter().any(|s| &s.constant_name == c)
        }) {
            self.selected_constant = report.series.first().map(|s| s.constant_name.clone());
        }
        let n_snaps = report.snapshot_timestamps.len();
        self.ab_time_idx_a = 0;
        self.ab_time_idx_b = n_snaps.saturating_sub(1);
        self.active_rows = rows;
        self.cached_report = Some(report);
        self.recompute_ab();
    }

    /// Seeds realistic multi-snapshot historical data for headless `--smoke` & demo tours.
    pub fn seed_demo_history(&mut self) {
        let mk = |ts: &str, c: &str, ppm: f64, temp: f64| CalCheckHistoryRow {
            captured_at_utc: ts.to_string(),
            model: "Fluke 5720A".to_string(),
            serial: "DEMO0001".to_string(),
            firmware: "1.3".to_string(),
            cal_date: "2026-01-01".to_string(),
            zero_date: "2026-01-01".to_string(),
            cal_days: 45,
            cal_temp_c: temp,
            constant_or_range: c.to_string(),
            shift_ppm_or_val: ppm,
            fault_count: 0,
        };
        let rows = vec![
            mk("2026-01-01T00:00:00Z", "DCV 11V", 0.45, 22.8),
            mk("2026-01-15T00:00:00Z", "DCV 11V", 0.62, 23.1),
            mk("2026-02-01T00:00:00Z", "DCV 11V", 0.80, 23.4),
            mk("2026-02-15T00:00:00Z", "DCV 11V", 0.95, 23.0),
            mk("2026-01-01T00:00:00Z", "OHM 10K", -1.10, 22.8),
            mk("2026-01-15T00:00:00Z", "OHM 10K", -1.25, 23.1),
            mk("2026-02-01T00:00:00Z", "OHM 10K", -1.42, 23.4),
            mk("2026-02-15T00:00:00Z", "OHM 10K", -1.58, 23.0),
            mk("2026-01-01T00:00:00Z", "ACV 22V", 3.20, 22.8),
            mk("2026-01-15T00:00:00Z", "ACV 22V", 3.45, 23.1),
            mk("2026-02-01T00:00:00Z", "ACV 22V", 3.60, 23.4),
            mk("2026-02-15T00:00:00Z", "ACV 22V", 15.80, 23.0),
        ];
        self.load_rows_for_analysis("Fluke 5720A", "DEMO0001", "CalCheck Demo", rows);
    }

    pub fn recompute_ab(&mut self) {
        match self.ab_mode {
            AbComparisonMode::SameInstrumentTime => {
                let Some(ref rep) = self.cached_report else {
                    self.cached_ab = None;
                    return;
                };
                let snaps = &rep.snapshot_timestamps;
                if snaps.len() < 2 {
                    self.cached_ab = None;
                    return;
                }
                let ts_a = snaps
                    .get(self.ab_time_idx_a.min(snaps.len() - 1))
                    .cloned()
                    .unwrap_or_default();
                let ts_b = snaps
                    .get(self.ab_time_idx_b.min(snaps.len() - 1))
                    .cloned()
                    .unwrap_or_default();
                let rows_a: Vec<CalCheckHistoryRow> = self
                    .active_rows
                    .iter()
                    .filter(|r| r.captured_at_utc == ts_a)
                    .cloned()
                    .collect();
                let rows_b: Vec<CalCheckHistoryRow> = self
                    .active_rows
                    .iter()
                    .filter(|r| r.captured_at_utc == ts_b)
                    .cloned()
                    .collect();
                self.cached_ab = Some(compute_ab_comparison(
                    AbComparisonMode::SameInstrumentTime,
                    &ts_a,
                    &rows_a,
                    &ts_b,
                    &rows_b,
                ));
            }
            AbComparisonMode::CrossInstrumentSerial => {
                let Some(st_a) = self.discovered_stores.get(self.ab_store_idx_a) else {
                    self.cached_ab = None;
                    return;
                };
                let Some(st_b) = self.discovered_stores.get(self.ab_store_idx_b) else {
                    self.cached_ab = None;
                    return;
                };
                let path_a = if self.use_cal_shifts {
                    &st_a.cal_shifts_csv
                } else {
                    &st_a.calcheck_csv
                };
                let path_b = if self.use_cal_shifts {
                    &st_b.cal_shifts_csv
                } else {
                    &st_b.calcheck_csv
                };
                let rows_a = pandora_core::load_calcheck_csv(path_a).unwrap_or_default();
                let rows_b = pandora_core::load_calcheck_csv(path_b).unwrap_or_default();
                self.cached_ab = Some(compute_ab_comparison(
                    AbComparisonMode::CrossInstrumentSerial,
                    &st_a.display_label(),
                    &rows_a,
                    &st_b.display_label(),
                    &rows_b,
                ));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        output_dir: &Path,
        live_calcheck_rows: &[CalCheckHistoryRow],
        live_cal_shift_rows: &[CalCheckHistoryRow],
        active_model: &str,
        active_serial: &str,
    ) {
        let is_datron = active_model.to_ascii_uppercase().contains("DATRON")
            || active_model.contains("4708")
            || active_model.contains("4808");
        let personality_key = format!("{active_model}::{active_serial}");
        if !self.initial_scan_done || self.active_personality_key != personality_key {
            if is_datron {
                let _ =
                    pandora_core::import_datron_cal_backups_to_sn_store(output_dir, active_serial);
            }
            self.refresh_stores_for_personality(output_dir, active_model, active_serial);
            if self.active_rows.is_empty() && !live_calcheck_rows.is_empty() {
                self.load_rows_for_analysis(
                    active_model,
                    active_serial,
                    if is_datron {
                        "Datron X0..X6 Constants"
                    } else {
                        "Active Session CalCheck"
                    },
                    live_calcheck_rows.to_vec(),
                );
            }
        }

        egui::ScrollArea::vertical()
            .id_salt("deep_cal_analyzer_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Header & Per-S/N Dataset Isolation Controls
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "DEEP CAL ANALYZER", Color32::WHITE, pal.accent);
                        draw_pill(
                            ui,
                            &format!(
                                "PERSONALITY: {}{}",
                                active_model,
                                if active_serial.is_empty() {
                                    String::new()
                                } else {
                                    format!(" ({active_serial})")
                                }
                            ),
                            Color32::WHITE,
                            pal.good,
                        );
                        ui.label(
                            RichText::new(
                                "Historical Constant & Shift Trends • Drift & Thermal Analytics • A/B Comparison Studio",
                            )
                            .strong()
                            .size(14.5),
                        );
                    });
                    ui.add_space(6.0);

                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Isolated S/N Dataset:").strong());
                        let sel_lbl = self
                            .discovered_stores
                            .get(self.selected_store_idx)
                            .map(|s| s.display_label())
                            .unwrap_or_else(|| "No isolated S/N stores yet".to_string());
                        let prev_idx = self.selected_store_idx;
                        crate::theme::combo_box("deep_cal_sn_store_combo")
                            .selected_text(sel_lbl)
                            .width(260.0)
                            .show_ui(ui, |ui| {
                                for (i, st) in self.discovered_stores.iter().enumerate() {
                                    ui.selectable_value(
                                        &mut self.selected_store_idx,
                                        i,
                                        st.display_label(),
                                    );
                                }
                            });
                        if self.selected_store_idx != prev_idx {
                            self.reload_active_store();
                        }

                        let prev_shifts = self.use_cal_shifts;
                        if is_datron {
                            ui.selectable_value(
                                &mut self.use_cal_shifts,
                                false,
                                "Datron X0..X6 Constants",
                            );
                        } else {
                            ui.selectable_value(&mut self.use_cal_shifts, false, "CalCheck");
                            ui.selectable_value(&mut self.use_cal_shifts, true, "CalReport Shifts");
                        }
                        if self.use_cal_shifts != prev_shifts {
                            self.reload_active_store();
                        }

                        if ui.button("Refresh S/N Stores").clicked() {
                            if is_datron {
                                let _ = pandora_core::import_datron_cal_backups_to_sn_store(
                                    output_dir,
                                    active_serial,
                                );
                            }
                            self.refresh_stores(output_dir);
                        }
                        if is_datron {
                            if ui
                                .button("Import Datron X0..X8 Backups -> S/N Store")
                                .on_hover_text("Scan output/vault folders for SHA-256 Datron X0..X8 JSON backups and extract per-range X0..X6 calibration constants into isolated S/N history")
                                .clicked()
                            {
                                match pandora_core::import_datron_cal_backups_to_sn_store(
                                    output_dir,
                                    active_serial,
                                ) {
                                    Ok(n) => {
                                        self.refresh_stores(output_dir);
                                        self.status_banner = Some((
                                            true,
                                            format!("Imported {n} Datron X0..X6 constant rows from JSON backups into isolated S/N store."),
                                            Some(output_dir.join("calibrators")),
                                        ));
                                    }
                                    Err(e) => self.status_banner = Some((false, e, None)),
                                }
                            }
                        } else if ui
                            .button("Load Live Session")
                            .on_hover_text("Load currently captured CalCheck/CalReport history from the Service panel")
                            .clicked()
                        {
                            let src = if self.use_cal_shifts {
                                live_cal_shift_rows
                            } else {
                                live_calcheck_rows
                            };
                            self.load_rows_for_analysis(
                                active_model,
                                active_serial,
                                if self.use_cal_shifts {
                                    "Live Session CalReport Shifts"
                                } else {
                                    "Live Session CalCheck"
                                },
                                src.to_vec(),
                            );
                        }
                        if ui
                            .button("Migrate Flat CSVs -> S/N Folders")
                            .on_hover_text("Non-destructively copy legacy flat calcheck_history.csv / cal_shifts_history.csv into isolated <output_dir>/calibrators/<MODEL>_SN_<SERIAL>/ folders")
                            .clicked()
                        {
                            let mut total = 0usize;
                            for (fname, is_shifts) in [
                                ("calcheck_history.csv", false),
                                ("cal_shifts_history.csv", true),
                            ] {
                                let flat = output_dir.join(fname);
                                if flat.exists() {
                                    match migrate_flat_calcheck_csv_to_sn_store(
                                        output_dir,
                                        &flat,
                                        is_shifts,
                                        active_model,
                                        active_serial,
                                    ) {
                                        Ok(paths) => total += paths.len(),
                                        Err(e) => {
                                            self.status_banner = Some((false, e, None));
                                        }
                                    }
                                }
                            }
                            self.refresh_stores(output_dir);
                            self.status_banner = Some((
                                true,
                                format!("Non-destructive migration complete ({total} isolated S/N CSVs updated; originals untouched)."),
                                Some(output_dir.join("calibrators")),
                            ));
                        }
                    });

                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.subtab, 0, "1. Historical Constant & Shift Trends");
                        ui.selectable_value(&mut self.subtab, 1, "2. Drift & Thermal Analytics");
                        ui.selectable_value(&mut self.subtab, 2, "3. A/B Comparison Studio");
                        ui.separator();

                        if ui.button("Export Deep CSV").clicked() {
                            if let Some(ref rep) = self.cached_report {
                                let dir = pandora_core::calibrator_sn_dir(
                                    output_dir,
                                    &rep.model,
                                    &rep.serial,
                                )
                                .join("reports");
                                let out = dir.join(format!(
                                    "deep_cal_analysis_{}.csv",
                                    chrono::Utc::now().format("%Y%m%d_%H%M%S")
                                ));
                                match export_deep_analysis_csv(rep, &out) {
                                    Ok(()) => {
                                        self.status_banner = Some((
                                            true,
                                            format!("Exported Deep Analysis CSV -> {}", out.display()),
                                            Some(out),
                                        ));
                                    }
                                    Err(e) => self.status_banner = Some((false, e, None)),
                                }
                            }
                        }
                        if ui.button("Export A/B CSV").clicked() {
                            if let Some(ref ab) = self.cached_ab {
                                let base_dir = self
                                    .cached_report
                                    .as_ref()
                                    .map(|r| {
                                        pandora_core::calibrator_sn_dir(
                                            output_dir, &r.model, &r.serial,
                                        )
                                        .join("reports")
                                    })
                                    .unwrap_or_else(|| output_dir.join("calibrators"));
                                let out = base_dir.join(format!(
                                    "ab_comparison_{}.csv",
                                    chrono::Utc::now().format("%Y%m%d_%H%M%S")
                                ));
                                match export_ab_comparison_csv(ab, &out) {
                                    Ok(()) => {
                                        self.status_banner = Some((
                                            true,
                                            format!("Exported A/B Comparison CSV -> {}", out.display()),
                                            Some(out),
                                        ));
                                    }
                                    Err(e) => self.status_banner = Some((false, e, None)),
                                }
                            }
                        }
                        if ui.button("Export PDF Report").clicked() {
                            if let Some(ref rep) = self.cached_report {
                                let dir = pandora_core::calibrator_sn_dir(
                                    output_dir,
                                    &rep.model,
                                    &rep.serial,
                                )
                                .join("reports");
                                let out = dir.join(format!(
                                    "deep_cal_report_{}.pdf",
                                    chrono::Utc::now().format("%Y%m%d_%H%M%S")
                                ));
                                match write_deep_cal_pdf_report(
                                    rep,
                                    self.cached_ab.as_ref(),
                                    &out,
                                ) {
                                    Ok(()) => {
                                        self.status_banner = Some((
                                            true,
                                            format!("Exported Deep Cal PDF -> {}", out.display()),
                                            Some(out.clone()),
                                        ));
                                        self.export_modal =
                                            Some(("Deep Cal Analyzer PDF Exported".to_string(), out));
                                    }
                                    Err(e) => self.status_banner = Some((false, e, None)),
                                }
                            }
                        }
                    });

                    if let Some((ok, ref msg, ref opt_path)) = self.status_banner {
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(msg)
                                    .size(12.2)
                                    .color(if ok { pal.good } else { pal.bad }),
                            );
                            if let Some(p) = opt_path {
                                if ui
                                    .button(
                                        RichText::new("Open File")
                                            .size(12.0)
                                            .strong()
                                            .color(pal.accent_fg()),
                                    )
                                    .clicked()
                                {
                                    crate::app::Cal5700App::open_file_with_os_default(p);
                                }
                            }
                        });
                    }
                });

                if let Some((title, path)) = self.export_modal.clone() {
                    let mut close_modal = false;
                    egui::Window::new(title)
                        .collapsible(false)
                        .resizable(false)
                        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                        .show(ui.ctx(), |ui| {
                            ui.label("Report saved to:");
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new(path.display().to_string())
                                    .monospace()
                                    .size(12.0)
                                    .color(pal.accent_fg()),
                            );
                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Open PDF")
                                                .strong()
                                                .color(Color32::WHITE),
                                        )
                                        .fill(pal.good),
                                    )
                                    .clicked()
                                {
                                    crate::app::Cal5700App::open_file_with_os_default(&path);
                                    close_modal = true;
                                }
                                if ui.button("Close").clicked() {
                                    close_modal = true;
                                }
                            });
                        });
                    if close_modal {
                        self.export_modal = None;
                    }
                }

                ui.add_space(8.0);

                match self.subtab {
                    0 => self.show_historical_trends(ui, pal),
                    1 => self.show_drift_and_thermal(ui, pal),
                    _ => self.show_ab_studio(ui, pal),
                }
            });
    }

    fn show_historical_trends(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(report) = self.cached_report.clone() else {
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(
                        "No historical CalCheck / CalReport snapshots loaded yet. Capture a CalCheck or CalReport on the Service tab, or click 'Migrate Flat CSVs -> S/N Folders'.",
                    )
                    .color(pal.text_muted),
                );
            });
            return;
        };

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Function Group:").strong());
                for g in [
                    "ALL", "REF", "DCV", "DCI", "ACV", "ACI", "OHM", "WBV", "OTHER",
                ] {
                    ui.selectable_value(&mut self.group_filter, g.to_string(), g);
                }
                ui.separator();
                ui.add(
                    egui::TextEdit::singleline(&mut self.search_filter)
                        .hint_text("Filter constant...")
                        .desired_width(150.0),
                );
            });

            let needle = self.search_filter.trim().to_ascii_lowercase();
            let filtered: Vec<_> = report
                .series
                .iter()
                .filter(|s| {
                    (self.group_filter == "ALL" || s.function_group == self.group_filter)
                        && (needle.is_empty()
                            || s.constant_name.to_ascii_lowercase().contains(&needle))
                })
                .collect();

            ui.add_space(6.0);
            let trace_palette = [
                Color32::from_rgb(31, 119, 180),
                Color32::from_rgb(255, 127, 14),
                Color32::from_rgb(44, 160, 44),
                Color32::from_rgb(214, 39, 40),
                Color32::from_rgb(148, 103, 189),
                Color32::from_rgb(140, 86, 75),
                Color32::from_rgb(227, 119, 194),
                Color32::from_rgb(127, 127, 127),
                Color32::from_rgb(188, 189, 34),
                Color32::from_rgb(23, 190, 207),
                Color32::from_rgb(57, 106, 177),
                Color32::from_rgb(218, 124, 48),
            ];
            let mut trend_legend: Vec<(LegendGlyph, String)> =
                vec![(LegendGlyph::DashedLine(pal.text_muted), "0 ppm".to_string())];
            let mut has_step_jumps = false;
            if let Some(sel_name) = self.selected_constant.clone() {
                ui.horizontal(|ui| {
                    draw_pill(
                        ui,
                        &format!("Focused Constant: {sel_name}"),
                        Color32::WHITE,
                        pal.accent,
                    );
                    if ui.small_button("Show All Filtered").clicked() {
                        self.selected_constant = None;
                    }
                });
                ui.add_space(4.0);
            }
            let plotted_series: Vec<_> = if let Some(ref sel_name) = self.selected_constant {
                let matched: Vec<_> = filtered
                    .iter()
                    .copied()
                    .filter(|s| s.constant_name == *sel_name)
                    .collect();
                if matched.is_empty() {
                    filtered.iter().copied().take(12).collect()
                } else {
                    matched
                }
            } else {
                filtered.iter().copied().take(12).collect()
            };
            let trend_h =
                resizable_chart_height(ui, "deep_cal_historical_trends_plot", 280.0, 140.0, 720.0);
            egui_plot::Plot::new("deep_cal_historical_trends_plot")
                .height(trend_h)
                .y_grid_spacer(bounded_dynamic_y_grid_spacer(trend_h, None))
                .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                .x_axis_label("Elapsed Time [days]")
                .y_axis_label("Shift [ppm]")
                .show(ui, |plot_ui| {
                    crate::theme::apply_standalone_axis_locks(
                        plot_ui,
                        "deep_cal_historical_trends_plot",
                    );
                    plot_ui.hline(
                        HLine::new(0.0)
                            .name("0 ppm")
                            .style(LineStyle::Dashed { length: 6.0 })
                            .color(pal.text_muted),
                    );
                    for (idx, s) in plotted_series.iter().enumerate() {
                        let col = trace_palette[idx % trace_palette.len()];
                        trend_legend.push((LegendGlyph::SolidLine(col), s.constant_name.clone()));
                        let pts: Vec<[f64; 2]> = s
                            .points
                            .iter()
                            .map(|p| [p.elapsed_days, p.shift_ppm])
                            .collect();
                        plot_ui.line(
                            Line::new(pts.clone())
                                .name(s.constant_name.clone())
                                .color(col),
                        );
                        plot_ui.points(
                            Points::new(pts)
                                .color(col)
                                .radius(3.5_f32)
                                .shape(MarkerShape::Circle),
                        );
                        if !s.step_jumps.is_empty() {
                            has_step_jumps = true;
                            let jpts: Vec<[f64; 2]> = s
                                .step_jumps
                                .iter()
                                .filter_map(|j| {
                                    s.points
                                        .get(j.point_index)
                                        .map(|p| [p.elapsed_days, p.shift_ppm])
                                })
                                .collect();
                            plot_ui.points(
                                Points::new(jpts)
                                    .name(format!("{} step-jump", s.constant_name))
                                    .radius(6.5_f32)
                                    .shape(MarkerShape::Diamond)
                                    .color(pal.bad),
                            );
                        }
                    }
                });
            if has_step_jumps {
                trend_legend.push((LegendGlyph::FilledDiamond(pal.bad), "Step-Jump".to_string()));
            }
            {
                let entries: Vec<(LegendGlyph, &str)> =
                    trend_legend.iter().map(|(g, s)| (*g, s.as_str())).collect();
                ui.add_space(3.0);
                draw_external_legend(ui, pal, &entries);
            }
            resizable_chart_handle(
                ui,
                "deep_cal_historical_trends_plot",
                280.0,
                140.0,
                720.0,
                pal,
            );

            ui.add_space(8.0);
            TableBuilder::new(ui)
                .id_salt("deep_cal_trends_table")
                .striped(true)
                .resizable(true)
                .max_scroll_height(260.0)
                .column(Column::initial(130.0).at_least(90.0))
                .column(Column::initial(55.0))
                .column(Column::initial(40.0))
                .column(Column::initial(85.0))
                .column(Column::initial(75.0))
                .column(Column::initial(95.0))
                .column(Column::initial(95.0))
                .column(Column::initial(80.0))
                .column(Column::initial(80.0))
                .column(Column::initial(80.0))
                .column(Column::initial(65.0))
                .header(22.0, |mut h| {
                    for title in [
                        "Constant",
                        "Grp",
                        "N",
                        "Latest (ppm)",
                        "Pk-Pk",
                        "OLS (ppm/d)",
                        "Theil-Sen (/d)",
                        "30d Fcst",
                        "90d Fcst",
                        "365d Fcst",
                        "Jumps",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(title).strong().size(12.0));
                        });
                    }
                })
                .body(|mut body| {
                    let fmt_opt = |v: Option<f64>| {
                        v.map(|x| format!("{x:+.3}"))
                            .unwrap_or_else(|| "—".to_string())
                    };
                    for s in filtered {
                        body.row(20.0, |mut row| {
                            row.col(|ui| {
                                let is_sel =
                                    self.selected_constant.as_deref() == Some(&s.constant_name);
                                if ui.selectable_label(is_sel, &s.constant_name).clicked() {
                                    self.selected_constant = Some(s.constant_name.clone());
                                }
                            });
                            row.col(|ui| {
                                ui.label(&s.function_group);
                            });
                            row.col(|ui| {
                                ui.label(s.sample_count.to_string());
                            });
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(format!("{:+.3}", s.latest_shift_ppm))
                                        .monospace(),
                                );
                            });
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(format!("{:.3}", s.peak_to_peak_ppm)).monospace(),
                                );
                            });
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(fmt_opt(s.ols_slope_ppm_per_day)).monospace(),
                                );
                            });
                            row.col(|ui| {
                                ui.label(
                                    RichText::new(fmt_opt(s.theil_sen_slope_ppm_per_day))
                                        .monospace(),
                                );
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(fmt_opt(s.forecast_30d_ppm)).monospace());
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(fmt_opt(s.forecast_90d_ppm)).monospace());
                            });
                            row.col(|ui| {
                                ui.label(RichText::new(fmt_opt(s.forecast_365d_ppm)).monospace());
                            });
                            row.col(|ui| {
                                let c = if s.step_jumps.is_empty() {
                                    pal.good
                                } else {
                                    pal.bad
                                };
                                ui.label(
                                    RichText::new(s.step_jumps.len().to_string())
                                        .color(c)
                                        .strong(),
                                );
                            });
                        });
                    }
                });
        });
    }

    fn show_drift_and_thermal(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(report) = self.cached_report.clone() else {
            card_frame(pal).show(ui, |ui| {
                ui.label("No dataset loaded for Drift & Thermal Analytics.");
            });
            return;
        };

        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                draw_pill(
                    ui,
                    &format!("Snapshots: {}", report.snapshot_timestamps.len()),
                    Color32::WHITE,
                    pal.accent,
                );
                draw_pill(
                    ui,
                    &format!("Constants: {}", report.series.len()),
                    Color32::WHITE,
                    pal.accent,
                );
                draw_pill(
                    ui,
                    &format!("Step-Jumps: {}", report.total_step_jumps),
                    Color32::WHITE,
                    if report.total_step_jumps == 0 {
                        pal.good
                    } else {
                        pal.bad
                    },
                );
                if let (Some(wc), Some(rate)) = (
                    &report.worst_drifting_constant,
                    report.max_abs_drift_ppm_per_day,
                ) {
                    draw_pill(
                        ui,
                        &format!("Max Drift: {wc} ({rate:.4} ppm/d)"),
                        Color32::WHITE,
                        Color32::from_rgb(217, 119, 6),
                    );
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Inspect Constant:").strong());
                let cur = self
                    .selected_constant
                    .clone()
                    .unwrap_or_else(|| "Select constant".to_string());
                crate::theme::combo_box("deep_cal_thermal_const_combo")
                    .selected_text(cur)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for s in &report.series {
                            ui.selectable_value(
                                &mut self.selected_constant,
                                Some(s.constant_name.clone()),
                                format!("{} ({})", s.constant_name, s.function_group),
                            );
                        }
                    });
            });

            if let Some(sel) = self
                .selected_constant
                .as_deref()
                .and_then(|c| report.series.iter().find(|s| s.constant_name == c))
            {
                ui.add_space(6.0);
                let temp_pts: Vec<[f64; 2]> = sel
                    .points
                    .iter()
                    .filter_map(|p| p.cal_temp_c.map(|t| [t, p.shift_ppm]))
                    .collect();
                ui.label(
                    RichText::new(format!(
                        "{} — Tempco: {} (R² = {}) | OLS: {} ppm/d | Theil-Sen: {} ppm/d | 180d Fcst: {} ppm",
                        sel.constant_name,
                        sel.tempco_ppm_per_c
                            .map(|v| format!("{v:+.4} ppm/°C"))
                            .unwrap_or_else(|| "insufficient ΔT".into()),
                        sel.tempco_r2
                            .map(|v| format!("{v:.3}"))
                            .unwrap_or_else(|| "—".into()),
                        sel.ols_slope_ppm_per_day
                            .map(|v| format!("{v:+.4}"))
                            .unwrap_or_else(|| "—".into()),
                        sel.theil_sen_slope_ppm_per_day
                            .map(|v| format!("{v:+.4}"))
                            .unwrap_or_else(|| "—".into()),
                        sel.forecast_180d_ppm
                            .map(|v| format!("{v:+.3}"))
                            .unwrap_or_else(|| "—".into()),
                    ))
                    .size(12.5)
                    .strong(),
                );
                let thermal_h = resizable_chart_height(
                    ui,
                    "deep_cal_thermal_scatter",
                    220.0,
                    140.0,
                    640.0,
                );
                egui_plot::Plot::new("deep_cal_thermal_scatter")
                    .height(thermal_h)
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(thermal_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .x_axis_label("Calibration Temperature [°C]")
                    .y_axis_label("Shift [ppm]")
                    .show(ui, |plot_ui| {
                        crate::theme::apply_standalone_axis_locks(
                            plot_ui,
                            "deep_cal_thermal_scatter",
                        );
                        plot_ui.points(
                            Points::new(temp_pts)
                                .name("Shift vs Temp")
                                .radius(4.5_f32)
                                .color(pal.accent),
                        );
                    });
                resizable_chart_handle(
                    ui,
                    "deep_cal_thermal_scatter",
                    220.0,
                    140.0,
                    640.0,
                    pal,
                );
            }

            ui.add_space(8.0);
            ui.label(RichText::new("Detected Step-Jump Alerts").strong().size(13.5));
            let all_jumps: Vec<_> = report
                .series
                .iter()
                .flat_map(|s| {
                    s.step_jumps
                        .iter()
                        .map(move |j| (&s.constant_name, &s.function_group, j))
                })
                .collect();
            if all_jumps.is_empty() {
                ui.label(
                    RichText::new("No abnormal step-jumps detected across tracked constants.")
                        .color(pal.good),
                );
            } else {
                for (cname, grp, j) in all_jumps {
                    ui.label(
                        RichText::new(format!(
                            "⚠ [{grp}] {cname} @ {}: {:+.3} -> {:+.3} ppm (Δ {:+.3} ppm, threshold {:.2} ppm)",
                            j.timestamp_utc, j.prev_ppm, j.new_ppm, j.delta_ppm, j.threshold_ppm
                        ))
                        .color(pal.bad)
                        .monospace(),
                    );
                }
            }
        });
    }

    fn show_ab_studio(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Comparison Mode:").strong());
                if ui
                    .selectable_value(
                        &mut self.ab_mode,
                        AbComparisonMode::SameInstrumentTime,
                        AbComparisonMode::SameInstrumentTime.label(),
                    )
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .selectable_value(
                        &mut self.ab_mode,
                        AbComparisonMode::CrossInstrumentSerial,
                        AbComparisonMode::CrossInstrumentSerial.label(),
                    )
                    .changed()
                {
                    changed = true;
                }
            });

            ui.add_space(4.0);
            match self.ab_mode {
                AbComparisonMode::SameInstrumentTime => {
                    let snaps = self
                        .cached_report
                        .as_ref()
                        .map(|r| r.snapshot_timestamps.clone())
                        .unwrap_or_default();
                    if snaps.len() < 2 {
                        ui.label(
                            RichText::new(
                                "Need at least 2 timestamped snapshots on the active S/N for Same-Instrument Time A/B comparison.",
                            )
                            .color(pal.text_muted),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Snapshot A (Baseline):").strong());
                            let la = snaps
                                .get(self.ab_time_idx_a)
                                .cloned()
                                .unwrap_or_default();
                            crate::theme::combo_box("ab_time_a")
                                .selected_text(la)
                                .width(210.0)
                                .show_ui(ui, |ui| {
                                    for (i, ts) in snaps.iter().enumerate() {
                                        if ui
                                            .selectable_value(&mut self.ab_time_idx_a, i, ts)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label(RichText::new("Snapshot B (Target):").strong());
                            let lb = snaps
                                .get(self.ab_time_idx_b)
                                .cloned()
                                .unwrap_or_default();
                            crate::theme::combo_box("ab_time_b")
                                .selected_text(lb)
                                .width(210.0)
                                .show_ui(ui, |ui| {
                                    for (i, ts) in snaps.iter().enumerate() {
                                        if ui
                                            .selectable_value(&mut self.ab_time_idx_b, i, ts)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                    }
                }
                AbComparisonMode::CrossInstrumentSerial => {
                    if self.discovered_stores.is_empty() {
                        ui.label(
                            RichText::new(
                                "No isolated per-S/N stores found under <output_dir>/calibrators/. Capture or migrate datasets for two instruments to run Cross-Instrument S/N A/B comparison.",
                            )
                            .color(pal.text_muted),
                        );
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new("Calibrator A:").strong());
                            let la = self
                                .discovered_stores
                                .get(self.ab_store_idx_a)
                                .map(|s| s.display_label())
                                .unwrap_or_default();
                            crate::theme::combo_box("ab_store_a")
                                .selected_text(la)
                                .width(230.0)
                                .show_ui(ui, |ui| {
                                    for (i, st) in self.discovered_stores.iter().enumerate() {
                                        if ui
                                            .selectable_value(
                                                &mut self.ab_store_idx_a,
                                                i,
                                                st.display_label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label(RichText::new("Calibrator B:").strong());
                            let lb = self
                                .discovered_stores
                                .get(self.ab_store_idx_b)
                                .map(|s| s.display_label())
                                .unwrap_or_default();
                            crate::theme::combo_box("ab_store_b")
                                .selected_text(lb)
                                .width(230.0)
                                .show_ui(ui, |ui| {
                                    for (i, st) in self.discovered_stores.iter().enumerate() {
                                        if ui
                                            .selectable_value(
                                                &mut self.ab_store_idx_b,
                                                i,
                                                st.display_label(),
                                            )
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                        });
                    }
                }
            }
            if changed {
                self.recompute_ab();
            }

            if let Some(ref ab) = self.cached_ab {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(
                        ui,
                        &format!("Matched: {}", ab.matched_count),
                        Color32::WHITE,
                        pal.accent,
                    );
                    if let Some(m) = ab.mean_abs_delta_ppm {
                        draw_pill(
                            ui,
                            &format!("Mean |Δ|: {m:.3} ppm"),
                            Color32::WHITE,
                            pal.accent,
                        );
                    }
                    if let Some(mx) = ab.max_abs_delta_ppm {
                        draw_pill(
                            ui,
                            &format!(
                                "Max |Δ|: {mx:.3} ppm ({})",
                                ab.worst_constant.as_deref().unwrap_or("-")
                            ),
                            Color32::WHITE,
                            if mx > 10.0 { pal.bad } else { pal.good },
                        );
                    }
                    draw_pill(
                        ui,
                        &format!("Alerts: {}", ab.alert_count),
                        Color32::WHITE,
                        if ab.alert_count == 0 {
                            pal.good
                        } else {
                            pal.bad
                        },
                    );
                });

                ui.add_space(6.0);
                let bars: Vec<Bar> = ab
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| {
                        r.delta_b_minus_a_ppm.map(|d| {
                            let col = match r.status {
                                AbDeltaStatus::StepAlert => pal.bad,
                                AbDeltaStatus::Improved => pal.good,
                                AbDeltaStatus::Degraded => Color32::from_rgb(217, 119, 6),
                                _ => pal.accent,
                            };
                            Bar::new(i as f64, d)
                                .name(r.constant_name.clone())
                                .fill(col)
                                .width(0.65)
                        })
                    })
                    .collect();
                let ab_h =
                    resizable_chart_height(ui, "deep_cal_ab_delta_bars", 210.0, 140.0, 640.0);
                egui_plot::Plot::new("deep_cal_ab_delta_bars")
                    .height(ab_h)
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(ab_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .x_axis_label("Constant Index [#]")
                    .y_axis_label("Δ (B − A) [ppm]")
                    .show(ui, |plot_ui| {
                        crate::theme::apply_standalone_axis_locks(
                            plot_ui,
                            "deep_cal_ab_delta_bars",
                        );
                        plot_ui.bar_chart(BarChart::new(bars).name("Δ (B − A) ppm"));
                    });
                resizable_chart_handle(ui, "deep_cal_ab_delta_bars", 210.0, 140.0, 640.0, pal);

                ui.add_space(6.0);
                TableBuilder::new(ui)
                    .id_salt("deep_cal_ab_table")
                    .striped(true)
                    .resizable(true)
                    .max_scroll_height(250.0)
                    .column(Column::initial(140.0).at_least(90.0))
                    .column(Column::initial(55.0))
                    .column(Column::initial(95.0))
                    .column(Column::initial(95.0))
                    .column(Column::initial(105.0))
                    .column(Column::initial(85.0))
                    .column(Column::initial(105.0))
                    .column(Column::initial(110.0))
                    .header(22.0, |mut h| {
                        for title in [
                            "Constant",
                            "Grp",
                            "A (ppm)",
                            "B (ppm)",
                            "Δ (B − A)",
                            "Δt (days)",
                            "Rate (ppm/d)",
                            "Status",
                        ] {
                            h.col(|ui| {
                                ui.label(RichText::new(title).strong().size(12.0));
                            });
                        }
                    })
                    .body(|mut body| {
                        let fmt_opt = |v: Option<f64>| {
                            v.map(|x| format!("{x:+.3}"))
                                .unwrap_or_else(|| "—".to_string())
                        };
                        for r in &ab.rows {
                            body.row(20.0, |mut row| {
                                row.col(|ui| {
                                    ui.label(&r.constant_name);
                                });
                                row.col(|ui| {
                                    ui.label(&r.function_group);
                                });
                                row.col(|ui| {
                                    ui.label(RichText::new(fmt_opt(r.value_a_ppm)).monospace());
                                });
                                row.col(|ui| {
                                    ui.label(RichText::new(fmt_opt(r.value_b_ppm)).monospace());
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(fmt_opt(r.delta_b_minus_a_ppm)).monospace().strong(),
                                    );
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(
                                            r.elapsed_days_a_to_b
                                                .map(|d| format!("{d:.1}"))
                                                .unwrap_or_else(|| "—".into()),
                                        )
                                        .monospace(),
                                    );
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(fmt_opt(r.implied_rate_ppm_per_day))
                                            .monospace(),
                                    );
                                });
                                row.col(|ui| {
                                    let col = match r.status {
                                        AbDeltaStatus::StepAlert => pal.bad,
                                        AbDeltaStatus::Improved => pal.good,
                                        AbDeltaStatus::Degraded => Color32::from_rgb(217, 119, 6),
                                        _ => pal.text_secondary,
                                    };
                                    ui.label(RichText::new(r.status.label()).color(col).strong());
                                });
                            });
                        }
                    });
            }
        });
    }
}
