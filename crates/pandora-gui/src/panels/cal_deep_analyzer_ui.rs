//! Dedicated Calibrator Data History Analytics & Fleet Health Studio
//! (`Pandora-Calibration` 0.8.x).
//!
//! Hybrid Option 2 + Option 3 architecture:
//! - **Tab 1 (Primary): Timeline Audit** — Multi-year chronological event pin strip with
//!   interactive `A ↔ B` cursors, Same-Instrument Time & Cross-Instrument S/N A/B delta charts
//!   and ledger, plus **Fleet Health** cross-S/N ranking to identify the best-performing unit.
//! - **Tab 2 (Secondary): Stability Audit** — Master-Detail Constant Workbench with searchable
//!   **Sparkline Constant Sidebar**, **multi-constant selection** for simultaneous overlay across
//!   Drift Timeline, Thermal Correlation, Forecast (30/90/180/365d), and Step-Jump Alerts.
//! - Strict Per-S/N Dataset Isolation (`<output_dir>/calibrators/<MODEL>_SN_<SERIAL>/`),
//!   non-destructive legacy CSV migration, and isolated CSV / PDF report exports.

use crate::theme::{
    bounded_dynamic_y_axis_formatter, bounded_dynamic_y_grid_spacer, card_frame,
    draw_external_legend, draw_pill, resizable_chart_handle, resizable_chart_height, LegendGlyph,
    Palette,
};
use eframe::egui::{self, Color32, Pos2, RichText, Stroke, Vec2};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, HLine, Line, LineStyle, MarkerShape, Points};
use pandora_analysis::cal_deep_analyzer::{
    analyze_calcheck_history, compute_ab_comparison, export_ab_comparison_csv,
    export_deep_analysis_csv, list_isolated_calibrator_stores,
    migrate_flat_calcheck_csv_to_sn_store, AbComparisonMode, AbComparisonReport, AbDeltaStatus,
    ConstantSeriesAnalysis, DeepCalAnalysisReport, IsolatedCalibratorStore,
};
use pandora_instruments::fluke5700::CalCheckHistoryRow;
use pandora_reporting::write_deep_cal_pdf_report;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const TRACE_PALETTE: [Color32; 12] = [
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

/// Summary metrics for one isolated S/N calibrator store used in Fleet Health ranking.
#[derive(Debug, Clone)]
pub struct FleetUnitMetrics {
    pub store_idx: usize,
    pub model: String,
    pub serial: String,
    pub label: String,
    pub snapshot_count: usize,
    pub matched_constants: usize,
    pub mean_abs_shift_ppm: f64,
    pub max_abs_drift_ppm_per_day: Option<f64>,
    pub mean_pk_pk_ppm: f64,
    pub total_step_jumps: usize,
    /// Per-constant latest shift (ppm) for side-by-side fleet constant comparison.
    pub constant_latest_ppm: BTreeMap<String, f64>,
    /// Composite health score (lower is better).
    pub health_score: f64,
}

/// Computes ranked Fleet Health metrics across multiple per-S/N reports, optionally scoped to a
/// user-selected subset of constants. Lower `health_score` ranks higher (`#1 Best`).
pub fn compute_fleet_health_ranking(
    reports: &[(usize, String, DeepCalAnalysisReport)],
    selected_constants: &BTreeSet<String>,
) -> Vec<FleetUnitMetrics> {
    let mut out = Vec::with_capacity(reports.len());
    for (store_idx, label, rep) in reports {
        let scoped: Vec<&ConstantSeriesAnalysis> = if selected_constants.is_empty() {
            rep.series.iter().collect()
        } else {
            rep.series
                .iter()
                .filter(|s| selected_constants.contains(&s.constant_name))
                .collect()
        };
        if scoped.is_empty() {
            continue;
        }
        let mut sum_abs_shift = 0.0;
        let mut sum_pk_pk = 0.0;
        let mut max_abs_drift: Option<f64> = None;
        let mut jumps = 0usize;
        let mut constant_latest_ppm = BTreeMap::new();
        for s in &scoped {
            sum_abs_shift += s.latest_shift_ppm.abs();
            sum_pk_pk += s.peak_to_peak_ppm;
            jumps += s.step_jumps.len();
            constant_latest_ppm.insert(s.constant_name.clone(), s.latest_shift_ppm);
            let drift = s
                .theil_sen_slope_ppm_per_day
                .or(s.ols_slope_ppm_per_day)
                .map(f64::abs);
            if let Some(d) = drift {
                max_abs_drift = Some(max_abs_drift.map_or(d, |cur| cur.max(d)));
            }
        }
        let n = scoped.len() as f64;
        let mean_abs_shift_ppm = sum_abs_shift / n;
        let mean_pk_pk_ppm = sum_pk_pk / n;
        // Composite score: lower shift, lower pk-pk, lower drift, and zero step-jumps rank best.
        let health_score = mean_abs_shift_ppm
            + 0.5 * mean_pk_pk_ppm
            + max_abs_drift.unwrap_or(0.0) * 30.0
            + (jumps as f64) * 5.0;
        out.push(FleetUnitMetrics {
            store_idx: *store_idx,
            model: rep.model.clone(),
            serial: rep.serial.clone(),
            label: label.clone(),
            snapshot_count: rep.snapshot_timestamps.len(),
            matched_constants: scoped.len(),
            mean_abs_shift_ppm,
            max_abs_drift_ppm_per_day: max_abs_drift,
            mean_pk_pk_ppm,
            total_step_jumps: jumps,
            constant_latest_ppm,
            health_score,
        });
    }
    out.sort_by(|a, b| {
        a.health_score
            .partial_cmp(&b.health_score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.serial.cmp(&b.serial))
    });
    out
}

#[derive(Debug, Clone)]
pub struct CalDeepAnalyzerPanel {
    /// 0 = Timeline Audit (Primary — Option 3 + A/B + Fleet Health),
    /// 1 = Stability Audit (Secondary — Option 2 Master-Detail Sparkline Workbench)
    pub subtab: usize,
    /// Stability Audit plot perspective:
    /// 0 = Drift Timeline, 1 = Thermal Correlation, 2 = Forecast (30/90/180/365d), 3 = Step-Jumps
    pub stability_plot_tab: usize,
    /// false = CalCheck (`calcheck_history.csv`), true = CalReport Shifts (`cal_shifts_history.csv`)
    pub use_cal_shifts: bool,
    pub discovered_stores: Vec<IsolatedCalibratorStore>,
    pub selected_store_idx: usize,
    pub active_rows: Vec<CalCheckHistoryRow>,
    pub cached_report: Option<DeepCalAnalysisReport>,
    /// Primary focused constant (kept synced with `selected_constants`).
    pub selected_constant: Option<String>,
    /// Multi-constant selection set for overlaid comparison across charts and Fleet Health.
    pub selected_constants: BTreeSet<String>,
    pub group_filter: String,
    pub search_filter: String,
    // A/B Comparison Studio state (integrated into Timeline Audit)
    pub ab_mode: AbComparisonMode,
    pub ab_time_idx_a: usize,
    pub ab_time_idx_b: usize,
    pub ab_store_idx_a: usize,
    pub ab_store_idx_b: usize,
    pub cached_ab: Option<AbComparisonReport>,
    /// Cached per-S/N reports for Fleet Health cross-unit comparison.
    pub fleet_reports: Vec<(usize, String, DeepCalAnalysisReport)>,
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
            stability_plot_tab: 0,
            use_cal_shifts: false,
            discovered_stores: Vec::new(),
            selected_store_idx: 0,
            active_rows: Vec::new(),
            cached_report: None,
            selected_constant: None,
            selected_constants: BTreeSet::new(),
            group_filter: "ALL".to_string(),
            search_filter: String::new(),
            ab_mode: AbComparisonMode::SameInstrumentTime,
            ab_time_idx_a: 0,
            ab_time_idx_b: 0,
            ab_store_idx_a: 0,
            ab_store_idx_b: 0,
            cached_ab: None,
            fleet_reports: Vec::new(),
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
    let digits = |s: &str| -> String { s.chars().filter(|c| c.is_ascii_digit()).collect() };
    let sd = digits(&sm);
    let ad = digits(&am);
    !ad.is_empty() && sd == ad
}

/// Draws a compact inline sparkline inside the Constant Sidebar using `egui::Painter`.
fn draw_inline_sparkline(
    ui: &mut egui::Ui,
    points: &[f64],
    color: Color32,
    width: f32,
    height: f32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    if points.is_empty() {
        return;
    }
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &v in points {
        if v.is_finite() {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return;
    }
    let span = (max_v - min_v).max(1e-6);
    let pad_y = 2.0;
    let inner_h = (rect.height() - 2.0 * pad_y).max(2.0);
    // Subtle baseline
    let mid_y = rect.center().y;
    painter.line_segment(
        [
            Pos2::new(rect.left(), mid_y),
            Pos2::new(rect.right(), mid_y),
        ],
        Stroke::new(0.6_f32, color.gamma_multiply(0.28)),
    );
    if points.len() == 1 {
        painter.circle_filled(rect.center(), 2.0, color);
        return;
    }
    let step_x = rect.width() / ((points.len() - 1) as f32);
    let mut coords = Vec::with_capacity(points.len());
    for (i, &v) in points.iter().enumerate() {
        let norm = ((v - min_v) / span).clamp(0.0, 1.0) as f32;
        let x = rect.left() + (i as f32) * step_x;
        let y = rect.bottom() - pad_y - norm * inner_h;
        coords.push(Pos2::new(x, y));
    }
    painter.add(egui::Shape::line(
        coords.clone(),
        Stroke::new(1.5_f32, color),
    ));
    if let Some(&last) = coords.last() {
        painter.circle_filled(last, 2.0, color);
    }
}

impl CalDeepAnalyzerPanel {
    /// Toggles a constant in the multi-constant selection set and keeps `selected_constant` synced.
    pub fn toggle_constant_selection(&mut self, name: &str) {
        if self.selected_constants.contains(name) {
            self.selected_constants.remove(name);
            if self.selected_constant.as_deref() == Some(name) {
                self.selected_constant = self.selected_constants.iter().next().cloned();
            }
        } else {
            self.selected_constants.insert(name.to_string());
            self.selected_constant = Some(name.to_string());
        }
    }

    /// Focuses/selects a constant from a table row click.
    /// Plain click focuses that single constant on the chart; Ctrl/Cmd+Click toggles multi-select.
    pub fn focus_constant(&mut self, name: &str, multi_select: bool) {
        if multi_select {
            self.toggle_constant_selection(name);
        } else {
            self.selected_constants.clear();
            self.selected_constants.insert(name.to_string());
            self.selected_constant = Some(name.to_string());
        }
    }

    /// Selects the top `limit` constants ranked by absolute drift / peak-to-peak shift.
    pub fn select_top_drifters(&mut self, limit: usize) {
        let Some(ref rep) = self.cached_report else {
            return;
        };
        let mut ranked: Vec<&ConstantSeriesAnalysis> = rep.series.iter().collect();
        ranked.sort_by(|a, b| {
            let sa = a
                .theil_sen_slope_ppm_per_day
                .or(a.ols_slope_ppm_per_day)
                .map(f64::abs)
                .unwrap_or(0.0)
                * 30.0
                + a.peak_to_peak_ppm;
            let sb = b
                .theil_sen_slope_ppm_per_day
                .or(b.ols_slope_ppm_per_day)
                .map(f64::abs)
                .unwrap_or(0.0)
                * 30.0
                + b.peak_to_peak_ppm;
            sb.partial_cmp(&sa).unwrap_or(std::cmp::Ordering::Equal)
        });
        self.selected_constants.clear();
        for s in ranked.into_iter().take(limit) {
            self.selected_constants.insert(s.constant_name.clone());
        }
        self.selected_constant = self.selected_constants.iter().next().cloned();
    }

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
        self.rebuild_fleet_reports();
        if self.discovered_stores.is_empty() {
            self.active_rows.clear();
            self.cached_report = None;
            self.cached_ab = None;
        } else {
            self.reload_active_store();
        }
    }

    /// Rebuilds per-S/N Fleet Health analysis reports across all discovered stores.
    pub fn rebuild_fleet_reports(&mut self) {
        self.fleet_reports.clear();
        let label = if self.use_cal_shifts {
            "CalReport Shifts"
        } else {
            "CalCheck History"
        };
        for (idx, st) in self.discovered_stores.iter().enumerate() {
            let path = if self.use_cal_shifts {
                &st.cal_shifts_csv
            } else {
                &st.calcheck_csv
            };
            let rows = pandora_core::load_calcheck_csv(path).unwrap_or_default();
            if !rows.is_empty() {
                let rep = analyze_calcheck_history(&st.model, &st.serial, label, &rows);
                self.fleet_reports.push((idx, st.display_label(), rep));
            }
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
        // Prune selected constants that don't exist in this dataset.
        self.selected_constants
            .retain(|c| report.series.iter().any(|s| &s.constant_name == c));
        if self.selected_constants.is_empty() {
            for s in report.series.iter().take(3) {
                self.selected_constants.insert(s.constant_name.clone());
            }
        }
        if self.selected_constant.as_ref().map_or(true, |c| {
            !report.series.iter().any(|s| &s.constant_name == c)
        }) {
            self.selected_constant = self
                .selected_constants
                .iter()
                .next()
                .cloned()
                .or_else(|| report.series.first().map(|s| s.constant_name.clone()));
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
                        draw_pill(ui, "CALIBRATOR HISTORY ANALYTICS", Color32::WHITE, pal.accent);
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
                        if !self.selected_constants.is_empty() {
                            draw_pill(
                                ui,
                                &format!("{} constants selected", self.selected_constants.len()),
                                Color32::WHITE,
                                Color32::from_rgb(37, 99, 235),
                            );
                        }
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
                            self.rebuild_fleet_reports();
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

                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.subtab, 0, "1. Timeline Audit");
                        ui.selectable_value(&mut self.subtab, 1, "2. Stability Audit");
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
                    0 => self.show_timeline_audit(ui, pal),
                    _ => self.show_stability_audit(ui, pal),
                }
            });
    }

    /// Primary Tab 1: **Timeline Audit** (Option 3 Event Pin Strip + A↔B Cursors + Fleet Health).
    fn show_timeline_audit(&mut self, ui: &mut egui::Ui, pal: &Palette) {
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

        // 1. Chronological Multi-Year Event Pin Strip with A ↔ B Cursors
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Chronological Event Pin Strip (A ↔ B Audit)")
                        .strong()
                        .size(14.0),
                );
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
            ui.add_space(6.0);

            let jump_timestamps: BTreeSet<&str> = report
                .series
                .iter()
                .flat_map(|s| s.step_jumps.iter().map(|j| j.timestamp_utc.as_str()))
                .collect();

            let mut ab_changed = false;
            if report.snapshot_timestamps.is_empty() {
                ui.label(RichText::new("No timestamped snapshots in dataset.").color(pal.text_muted));
            } else {
                ui.label(
                    RichText::new("Click any event pin to set Cursor B (Target); Shift+Click sets Cursor A (Baseline).")
                        .size(11.5)
                        .color(pal.text_muted),
                );
                ui.add_space(4.0);
                egui::ScrollArea::horizontal()
                    .id_salt("timeline_event_pin_strip")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let shift_down = ui.input(|i| i.modifiers.shift);
                            for (idx, ts) in report.snapshot_timestamps.iter().enumerate() {
                                let short_date = ts.get(..10).unwrap_or(ts.as_str());
                                let is_a = self.ab_mode == AbComparisonMode::SameInstrumentTime
                                    && idx == self.ab_time_idx_a;
                                let is_b = self.ab_mode == AbComparisonMode::SameInstrumentTime
                                    && idx == self.ab_time_idx_b;
                                let has_jump = jump_timestamps.contains(ts.as_str());
                                let tag = if is_a && is_b {
                                    "A/B"
                                } else if is_a {
                                    "A"
                                } else if is_b {
                                    "B"
                                } else if has_jump {
                                    "!"
                                } else {
                                    "●"
                                };
                                let fill = if is_a {
                                    Color32::from_rgb(37, 99, 235)
                                } else if is_b {
                                    Color32::from_rgb(217, 119, 6)
                                } else if has_jump {
                                    pal.bad
                                } else {
                                    pal.card_alt_bg
                                };
                                let txt_col = if is_a || is_b || has_jump {
                                    Color32::WHITE
                                } else {
                                    pal.text_primary
                                };
                                let btn = egui::Button::new(
                                    RichText::new(format!("{tag} {short_date}"))
                                        .size(11.5)
                                        .strong()
                                        .color(txt_col),
                                )
                                .fill(fill);
                                if ui.add(btn).on_hover_text(ts).clicked() {
                                    self.ab_mode = AbComparisonMode::SameInstrumentTime;
                                    if shift_down {
                                        self.ab_time_idx_a = idx;
                                    } else {
                                        self.ab_time_idx_b = idx;
                                    }
                                    ab_changed = true;
                                }
                            }
                        });
                    });
            }

            ui.add_space(6.0);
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
                    ab_changed = true;
                }
                if ui
                    .selectable_value(
                        &mut self.ab_mode,
                        AbComparisonMode::CrossInstrumentSerial,
                        AbComparisonMode::CrossInstrumentSerial.label(),
                    )
                    .changed()
                {
                    ab_changed = true;
                }
                ui.separator();
                match self.ab_mode {
                    AbComparisonMode::SameInstrumentTime => {
                        let snaps = &report.snapshot_timestamps;
                        if snaps.len() >= 2 {
                            ui.label(RichText::new("A:").strong());
                            let la = snaps.get(self.ab_time_idx_a).cloned().unwrap_or_default();
                            crate::theme::combo_box("ab_time_a")
                                .selected_text(la)
                                .width(195.0)
                                .show_ui(ui, |ui| {
                                    for (i, ts) in snaps.iter().enumerate() {
                                        if ui
                                            .selectable_value(&mut self.ab_time_idx_a, i, ts)
                                            .changed()
                                        {
                                            ab_changed = true;
                                        }
                                    }
                                });
                            ui.label(RichText::new("B:").strong());
                            let lb = snaps.get(self.ab_time_idx_b).cloned().unwrap_or_default();
                            crate::theme::combo_box("ab_time_b")
                                .selected_text(lb)
                                .width(195.0)
                                .show_ui(ui, |ui| {
                                    for (i, ts) in snaps.iter().enumerate() {
                                        if ui
                                            .selectable_value(&mut self.ab_time_idx_b, i, ts)
                                            .changed()
                                        {
                                            ab_changed = true;
                                        }
                                    }
                                });
                        } else {
                            ui.label(
                                RichText::new("Need ≥ 2 snapshots for Same-Instrument Time A↔B.")
                                    .color(pal.text_muted),
                            );
                        }
                    }
                    AbComparisonMode::CrossInstrumentSerial => {
                        if !self.discovered_stores.is_empty() {
                            ui.label(RichText::new("Unit A:").strong());
                            let la = self
                                .discovered_stores
                                .get(self.ab_store_idx_a)
                                .map(|s| s.display_label())
                                .unwrap_or_default();
                            crate::theme::combo_box("ab_store_a")
                                .selected_text(la)
                                .width(210.0)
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
                                            ab_changed = true;
                                        }
                                    }
                                });
                            ui.label(RichText::new("Unit B:").strong());
                            let lb = self
                                .discovered_stores
                                .get(self.ab_store_idx_b)
                                .map(|s| s.display_label())
                                .unwrap_or_default();
                            crate::theme::combo_box("ab_store_b")
                                .selected_text(lb)
                                .width(210.0)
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
                                            ab_changed = true;
                                        }
                                    }
                                });
                        }
                    }
                }
            });
            if ab_changed {
                self.recompute_ab();
            }

            // A/B Delta Bar Chart + Ledger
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
                let ab_rows: Vec<_> = if self.selected_constants.is_empty() {
                    ab.rows.iter().collect()
                } else {
                    let matching: Vec<_> = ab
                        .rows
                        .iter()
                        .filter(|r| self.selected_constants.contains(&r.constant_name))
                        .collect();
                    if matching.is_empty() {
                        ab.rows.iter().collect()
                    } else {
                        matching
                    }
                };
                let bars: Vec<Bar> = ab_rows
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
                ui.label(
                    RichText::new(
                        "Click any constant row to focus it on the chart (Ctrl+Click to multi-select).",
                    )
                    .size(11.0)
                    .color(pal.text_muted),
                );
                let ab_multi_select = ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                let mut ab_clicked_constant: Option<String> = None;
                TableBuilder::new(ui)
                    .id_salt("deep_cal_ab_table")
                    .striped(true)
                    .resizable(true)
                    .sense(egui::Sense::click())
                    .max_scroll_height(240.0)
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
                            "A [ppm]",
                            "B [ppm]",
                            "Δ (B − A)",
                            "Δt [days]",
                            "Rate [ppm/d]",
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
                            let is_sel = self.selected_constants.contains(&r.constant_name);
                            let is_focus = self.selected_constant.as_deref()
                                == Some(r.constant_name.as_str());
                            body.row(20.0, |mut row| {
                                row.set_selected(is_sel);
                                row.col(|ui| {
                                    let txt = if is_focus {
                                        RichText::new(&r.constant_name).strong().color(pal.accent)
                                    } else {
                                        RichText::new(&r.constant_name)
                                    };
                                    ui.label(txt);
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
                                        RichText::new(fmt_opt(r.delta_b_minus_a_ppm))
                                            .monospace()
                                            .strong(),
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
                                if row.response().clicked() {
                                    ab_clicked_constant = Some(r.constant_name.clone());
                                }
                            });
                        }
                    });
                if let Some(cname) = ab_clicked_constant {
                    self.focus_constant(&cname, ab_multi_select);
                }
            }
        });

        ui.add_space(8.0);

        // 2. Fleet Health — Cross-S/N Unit Comparison & Best-Unit Ranking
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Fleet Health — Cross-S/N Comparison & Best-Performer Ranking")
                        .strong()
                        .size(14.0),
                );
                draw_pill(
                    ui,
                    &format!("{} S/N Units", self.fleet_reports.len()),
                    Color32::WHITE,
                    pal.accent,
                );
                if !self.selected_constants.is_empty() {
                    draw_pill(
                        ui,
                        &format!(
                            "Scoped to {} selected constants",
                            self.selected_constants.len()
                        ),
                        Color32::WHITE,
                        Color32::from_rgb(37, 99, 235),
                    );
                }
            });
            ui.add_space(4.0);

            let ranking =
                compute_fleet_health_ranking(&self.fleet_reports, &self.selected_constants);
            if ranking.is_empty() {
                ui.label(
                    RichText::new(
                        "Capture or migrate isolated per-S/N datasets for 2+ units of this model to compare constants across serial numbers and identify the best-performing unit.",
                    )
                    .color(pal.text_muted),
                );
            } else {
                // Multi-S/N bar comparison of Mean |Shift| across units
                let fleet_bars: Vec<Bar> = ranking
                    .iter()
                    .enumerate()
                    .map(|(i, u)| {
                        let col = if i == 0 {
                            pal.good
                        } else if u.total_step_jumps > 0 {
                            pal.bad
                        } else {
                            TRACE_PALETTE[i % TRACE_PALETTE.len()]
                        };
                        Bar::new(i as f64, u.mean_abs_shift_ppm)
                            .name(format!("#{} {} (SN {})", i + 1, u.model, u.serial))
                            .fill(col)
                            .width(0.55)
                    })
                    .collect();
                let fleet_h =
                    resizable_chart_height(ui, "deep_cal_fleet_health_bars", 170.0, 120.0, 480.0);
                egui_plot::Plot::new("deep_cal_fleet_health_bars")
                    .height(fleet_h)
                    .y_grid_spacer(bounded_dynamic_y_grid_spacer(fleet_h, None))
                    .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                    .x_axis_label("Fleet Rank [#]")
                    .y_axis_label("Mean |Shift| [ppm]")
                    .show(ui, |plot_ui| {
                        crate::theme::apply_standalone_axis_locks(
                            plot_ui,
                            "deep_cal_fleet_health_bars",
                        );
                        plot_ui.bar_chart(BarChart::new(fleet_bars).name("Mean |Shift| [ppm]"));
                    });
                resizable_chart_handle(ui, "deep_cal_fleet_health_bars", 170.0, 120.0, 480.0, pal);

                ui.add_space(6.0);
                let mut switch_to_store: Option<usize> = None;
                TableBuilder::new(ui)
                    .id_salt("deep_cal_fleet_health_table")
                    .striped(true)
                    .resizable(true)
                    .max_scroll_height(200.0)
                    .column(Column::initial(65.0))
                    .column(Column::initial(180.0).at_least(110.0))
                    .column(Column::initial(70.0))
                    .column(Column::initial(85.0))
                    .column(Column::initial(105.0))
                    .column(Column::initial(95.0))
                    .column(Column::initial(110.0))
                    .column(Column::initial(65.0))
                    .column(Column::initial(85.0))
                    .header(22.0, |mut h| {
                        for title in [
                            "Rank",
                            "Instrument / S/N",
                            "Snaps",
                            "Constants",
                            "Mean |Shift| [ppm]",
                            "Mean Pk-Pk",
                            "Max |Drift| [/d]",
                            "Jumps",
                            "Score",
                        ] {
                            h.col(|ui| {
                                ui.label(RichText::new(title).strong().size(12.0));
                            });
                        }
                    })
                    .body(|mut body| {
                        for (rank, u) in ranking.iter().enumerate() {
                            body.row(22.0, |mut row| {
                                row.col(|ui| {
                                    if rank == 0 {
                                        draw_pill(ui, "#1 BEST", Color32::WHITE, pal.good);
                                    } else {
                                        ui.label(RichText::new(format!("#{}", rank + 1)).strong());
                                    }
                                });
                                row.col(|ui| {
                                    let is_active = u.store_idx == self.selected_store_idx;
                                    if ui
                                        .selectable_label(is_active, &u.label)
                                        .on_hover_text("Click to load this S/N unit into the analyzer")
                                        .clicked()
                                    {
                                        switch_to_store = Some(u.store_idx);
                                    }
                                });
                                row.col(|ui| {
                                    ui.label(u.snapshot_count.to_string());
                                });
                                row.col(|ui| {
                                    ui.label(u.matched_constants.to_string());
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(format!("{:.3}", u.mean_abs_shift_ppm))
                                            .monospace(),
                                    );
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(format!("{:.3}", u.mean_pk_pk_ppm))
                                            .monospace(),
                                    );
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(
                                            u.max_abs_drift_ppm_per_day
                                                .map(|d| format!("{d:.4}"))
                                                .unwrap_or_else(|| "—".into()),
                                        )
                                        .monospace(),
                                    );
                                });
                                row.col(|ui| {
                                    let col = if u.total_step_jumps == 0 {
                                        pal.good
                                    } else {
                                        pal.bad
                                    };
                                    ui.label(
                                        RichText::new(u.total_step_jumps.to_string())
                                            .color(col)
                                            .strong(),
                                    );
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(format!("{:.2}", u.health_score))
                                            .monospace()
                                            .strong(),
                                    );
                                });
                            });
                        }
                    });
                if let Some(new_idx) = switch_to_store {
                    self.selected_store_idx = new_idx;
                    self.reload_active_store();
                }
            }
        });
    }

    /// Secondary Tab 2: **Stability Audit** (Option 2 Master-Detail Constant Workbench with
    /// Sparkline Sidebar + Multi-Constant Overlay + Tabbed Spacious Plots + Bottom Table).
    fn show_stability_audit(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        let Some(report) = self.cached_report.clone() else {
            card_frame(pal).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new("No dataset loaded for Stability Audit.").color(pal.text_muted),
                );
            });
            return;
        };

        let needle = self.search_filter.trim().to_ascii_lowercase();
        let filtered: Vec<&ConstantSeriesAnalysis> = report
            .series
            .iter()
            .filter(|s| {
                (self.group_filter == "ALL" || s.function_group == self.group_filter)
                    && (needle.is_empty() || s.constant_name.to_ascii_lowercase().contains(&needle))
            })
            .collect();

        // Master-Detail horizontal split: Left Sparkline Sidebar (~285px) + Right Spacious Charts
        ui.horizontal_top(|ui| {
            // Left: Sparkline Constant Sidebar with Multi-Constant Checkboxes
            let sidebar_w = 285.0_f32.min(ui.available_width() * 0.34).max(220.0);
            ui.vertical(|ui| {
                ui.set_width(sidebar_w);
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("Constants & Sparklines")
                            .strong()
                            .size(13.5),
                    );
                    ui.add_space(4.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut self.search_filter)
                            .hint_text("Filter constants...")
                            .desired_width(ui.available_width()),
                    );
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        for g in [
                            "ALL", "REF", "DCV", "DCI", "ACV", "ACI", "OHM", "WBV", "OTHER",
                        ] {
                            ui.selectable_value(&mut self.group_filter, g.to_string(), g);
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal_wrapped(|ui| {
                        if ui.small_button("Top 5 Drifters").clicked() {
                            self.select_top_drifters(5);
                        }
                        if ui.small_button("All Filtered").clicked() {
                            for s in &filtered {
                                self.selected_constants.insert(s.constant_name.clone());
                            }
                            if self.selected_constant.is_none() {
                                self.selected_constant =
                                    self.selected_constants.iter().next().cloned();
                            }
                        }
                        if ui.small_button("Clear").clicked() {
                            self.selected_constants.clear();
                            self.selected_constant = None;
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .id_salt("stability_sparkline_sidebar")
                        .max_height(470.0)
                        .show(ui, |ui| {
                            for s in &filtered {
                                let mut checked =
                                    self.selected_constants.contains(&s.constant_name);
                                let status_col = if !s.step_jumps.is_empty() {
                                    pal.bad
                                } else if s.latest_shift_ppm.abs() > 5.0 {
                                    Color32::from_rgb(217, 119, 6)
                                } else {
                                    pal.good
                                };
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut checked, "").changed() {
                                        self.toggle_constant_selection(&s.constant_name);
                                    }
                                    let is_focus = self.selected_constant.as_deref()
                                        == Some(&s.constant_name);
                                    let multi_sel =
                                        ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                                    if ui
                                        .selectable_label(
                                            is_focus,
                                            RichText::new(&s.constant_name).size(11.8),
                                        )
                                        .clicked()
                                    {
                                        self.focus_constant(&s.constant_name, multi_sel);
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{:+.2}",
                                                    s.latest_shift_ppm
                                                ))
                                                .monospace()
                                                .size(11.0)
                                                .color(status_col),
                                            );
                                            let spark_pts: Vec<f64> =
                                                s.points.iter().map(|p| p.shift_ppm).collect();
                                            draw_inline_sparkline(
                                                ui,
                                                &spark_pts,
                                                status_col,
                                                48.0,
                                                14.0,
                                            );
                                        },
                                    );
                                });
                            }
                        });
                });
            });

            ui.add_space(6.0);

            // Right: Spacious Tabbed Plot Workspace + Bottom Analytics Table
            ui.vertical(|ui| {
                card_frame(pal).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.stability_plot_tab, 0, "Drift Timeline");
                        ui.selectable_value(&mut self.stability_plot_tab, 1, "Thermal Correlation");
                        ui.selectable_value(
                            &mut self.stability_plot_tab,
                            2,
                            "Forecast (30/90/180/365d)",
                        );
                        ui.selectable_value(
                            &mut self.stability_plot_tab,
                            3,
                            format!("Step-Jump Alerts ({})", report.total_step_jumps),
                        );
                    });
                    ui.add_space(6.0);

                    let plotted_series: Vec<&ConstantSeriesAnalysis> =
                        if !self.selected_constants.is_empty() {
                            let matched: Vec<_> = filtered
                                .iter()
                                .copied()
                                .filter(|s| self.selected_constants.contains(&s.constant_name))
                                .collect();
                            if matched.is_empty() {
                                filtered.iter().copied().take(8).collect()
                            } else {
                                matched
                            }
                        } else {
                            filtered.iter().copied().take(8).collect()
                        };

                    match self.stability_plot_tab {
                        0 => {
                            let mut trend_legend: Vec<(LegendGlyph, String)> = vec![(
                                LegendGlyph::DashedLine(pal.text_muted),
                                "0 ppm".to_string(),
                            )];
                            let mut has_step_jumps = false;
                            let trend_h = resizable_chart_height(
                                ui,
                                "deep_cal_historical_trends_plot",
                                300.0,
                                150.0,
                                720.0,
                            );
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
                                        let col = TRACE_PALETTE[idx % TRACE_PALETTE.len()];
                                        trend_legend.push((
                                            LegendGlyph::SolidLine(col),
                                            s.constant_name.clone(),
                                        ));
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
                                trend_legend.push((
                                    LegendGlyph::FilledDiamond(pal.bad),
                                    "Step-Jump".to_string(),
                                ));
                            }
                            {
                                let entries: Vec<(LegendGlyph, &str)> = trend_legend
                                    .iter()
                                    .map(|(g, s)| (*g, s.as_str()))
                                    .collect();
                                ui.add_space(3.0);
                                draw_external_legend(ui, pal, &entries);
                            }
                            resizable_chart_handle(
                                ui,
                                "deep_cal_historical_trends_plot",
                                300.0,
                                150.0,
                                720.0,
                                pal,
                            );
                        }
                        1 => {
                            // Multi-constant Thermal Correlation scatter overlay
                            let mut thermal_legend: Vec<(LegendGlyph, String)> = Vec::new();
                            let thermal_h = resizable_chart_height(
                                ui,
                                "deep_cal_thermal_scatter",
                                280.0,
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
                                    for (idx, s) in plotted_series.iter().enumerate() {
                                        let col = TRACE_PALETTE[idx % TRACE_PALETTE.len()];
                                        let temp_pts: Vec<[f64; 2]> = s
                                            .points
                                            .iter()
                                            .filter_map(|p| {
                                                p.cal_temp_c.map(|t| [t, p.shift_ppm])
                                            })
                                            .collect();
                                        let tc_lbl = s
                                            .tempco_ppm_per_c
                                            .map(|v| format!(" ({v:+.3} ppm/°C)"))
                                            .unwrap_or_default();
                                        thermal_legend.push((
                                            LegendGlyph::FilledCircle(col),
                                            format!("{}{}", s.constant_name, tc_lbl),
                                        ));
                                        plot_ui.points(
                                            Points::new(temp_pts)
                                                .name(format!("{}{}", s.constant_name, tc_lbl))
                                                .radius(4.5_f32)
                                                .color(col),
                                        );
                                    }
                                });
                            {
                                let entries: Vec<(LegendGlyph, &str)> = thermal_legend
                                    .iter()
                                    .map(|(g, s)| (*g, s.as_str()))
                                    .collect();
                                ui.add_space(3.0);
                                draw_external_legend(ui, pal, &entries);
                            }
                            resizable_chart_handle(
                                ui,
                                "deep_cal_thermal_scatter",
                                280.0,
                                140.0,
                                640.0,
                                pal,
                            );
                        }
                        2 => {
                            // Multi-constant 30d / 90d / 180d / 365d Forecast Comparison
                            let mut fcst_bars = Vec::new();
                            let mut legend_entries: Vec<(LegendGlyph, String)> = Vec::new();
                            for (idx, s) in plotted_series.iter().enumerate() {
                                let col = TRACE_PALETTE[idx % TRACE_PALETTE.len()];
                                legend_entries
                                    .push((LegendGlyph::SolidLine(col), s.constant_name.clone()));
                                let base_x = (idx as f64) * 5.0;
                                for (k, (horizon, val)) in [
                                    ("30d", s.forecast_30d_ppm),
                                    ("90d", s.forecast_90d_ppm),
                                    ("180d", s.forecast_180d_ppm),
                                    ("365d", s.forecast_365d_ppm),
                                ]
                                .into_iter()
                                .enumerate()
                                {
                                    if let Some(v) = val {
                                        fcst_bars.push(
                                            Bar::new(base_x + (k as f64) * 0.9, v)
                                                .name(format!("{} {horizon}", s.constant_name))
                                                .fill(col)
                                                .width(0.75),
                                        );
                                    }
                                }
                            }
                            let fcst_h = resizable_chart_height(
                                ui,
                                "deep_cal_forecast_bars",
                                270.0,
                                140.0,
                                640.0,
                            );
                            egui_plot::Plot::new("deep_cal_forecast_bars")
                                .height(fcst_h)
                                .y_grid_spacer(bounded_dynamic_y_grid_spacer(fcst_h, None))
                                .y_axis_formatter(bounded_dynamic_y_axis_formatter(None))
                                .x_axis_label("Constant Horizon Group (30d / 90d / 180d / 365d)")
                                .y_axis_label("Projected Shift [ppm]")
                                .show(ui, |plot_ui| {
                                    crate::theme::apply_standalone_axis_locks(
                                        plot_ui,
                                        "deep_cal_forecast_bars",
                                    );
                                    plot_ui.bar_chart(
                                        BarChart::new(fcst_bars).name("Projected Shift [ppm]"),
                                    );
                                });
                            {
                                let entries: Vec<(LegendGlyph, &str)> = legend_entries
                                    .iter()
                                    .map(|(g, s)| (*g, s.as_str()))
                                    .collect();
                                ui.add_space(3.0);
                                draw_external_legend(ui, pal, &entries);
                            }
                            resizable_chart_handle(
                                ui,
                                "deep_cal_forecast_bars",
                                270.0,
                                140.0,
                                640.0,
                                pal,
                            );
                        }
                        _ => {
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
                                    RichText::new(
                                        "No abnormal step-jumps detected across tracked constants.",
                                    )
                                    .color(pal.good),
                                );
                            } else {
                                for (cname, grp, j) in all_jumps {
                                    ui.label(
                                        RichText::new(format!(
                                            "⚠ [{grp}] {cname} @ {}: {:+.3} -> {:+.3} ppm (Δ {:+.3} ppm, threshold {:.2} ppm)",
                                            j.timestamp_utc,
                                            j.prev_ppm,
                                            j.new_ppm,
                                            j.delta_ppm,
                                            j.threshold_ppm
                                        ))
                                        .color(pal.bad)
                                        .monospace(),
                                    );
                                }
                            }
                        }
                    }

                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "Click any constant row to focus it on the chart (Ctrl+Click to multi-select).",
                        )
                        .size(11.0)
                        .color(pal.text_muted),
                    );
                    let trends_multi_select =
                        ui.input(|i| i.modifiers.ctrl || i.modifiers.command);
                    let mut trends_clicked_constant: Option<String> = None;
                    TableBuilder::new(ui)
                        .id_salt("deep_cal_trends_table")
                        .striped(true)
                        .resizable(true)
                        .sense(egui::Sense::click())
                        .max_scroll_height(240.0)
                        .column(Column::initial(130.0).at_least(90.0))
                        .column(Column::initial(50.0))
                        .column(Column::initial(36.0))
                        .column(Column::initial(80.0))
                        .column(Column::initial(70.0))
                        .column(Column::initial(90.0))
                        .column(Column::initial(90.0))
                        .column(Column::initial(85.0))
                        .column(Column::initial(75.0))
                        .column(Column::initial(75.0))
                        .column(Column::initial(55.0))
                        .header(22.0, |mut h| {
                            for title in [
                                "Constant",
                                "Grp",
                                "N",
                                "Latest [ppm]",
                                "Pk-Pk",
                                "OLS [ppm/d]",
                                "Theil-Sen [/d]",
                                "Tempco [/°C]",
                                "30d Fcst",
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
                            for s in &filtered {
                                let is_sel =
                                    self.selected_constants.contains(&s.constant_name);
                                let is_focus = self.selected_constant.as_deref()
                                    == Some(s.constant_name.as_str());
                                body.row(20.0, |mut row| {
                                    row.set_selected(is_sel);
                                    row.col(|ui| {
                                        let txt = if is_focus {
                                            RichText::new(&s.constant_name)
                                                .strong()
                                                .color(pal.accent)
                                        } else {
                                            RichText::new(&s.constant_name)
                                        };
                                        ui.label(txt);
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
                                            RichText::new(format!("{:.3}", s.peak_to_peak_ppm))
                                                .monospace(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(fmt_opt(s.ols_slope_ppm_per_day))
                                                .monospace(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(fmt_opt(s.theil_sen_slope_ppm_per_day))
                                                .monospace(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(fmt_opt(s.tempco_ppm_per_c)).monospace(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(fmt_opt(s.forecast_30d_ppm)).monospace(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(
                                            RichText::new(fmt_opt(s.forecast_365d_ppm)).monospace(),
                                        );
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
                                    if row.response().clicked() {
                                        trends_clicked_constant = Some(s.constant_name.clone());
                                    }
                                });
                            }
                        });
                    if let Some(cname) = trends_clicked_constant {
                        self.focus_constant(&cname, trends_multi_select);
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_row(sn: &str, ts: &str, c: &str, ppm: f64) -> CalCheckHistoryRow {
        CalCheckHistoryRow {
            captured_at_utc: ts.to_string(),
            model: "Fluke 5720A".to_string(),
            serial: sn.to_string(),
            firmware: "1.3".to_string(),
            cal_date: "2026-01-01".to_string(),
            zero_date: "2026-01-01".to_string(),
            cal_days: 30,
            cal_temp_c: 23.0,
            constant_or_range: c.to_string(),
            shift_ppm_or_val: ppm,
            fault_count: 0,
        }
    }

    #[test]
    fn multi_constant_selection_and_top_drifters_work() {
        let mut panel = CalDeepAnalyzerPanel::default();
        panel.seed_demo_history();
        assert!(panel.selected_constants.len() >= 2);
        panel.toggle_constant_selection("DCV 11V");
        assert!(!panel.selected_constants.contains("DCV 11V"));
        panel.toggle_constant_selection("DCV 11V");
        assert!(panel.selected_constants.contains("DCV 11V"));
        panel.select_top_drifters(2);
        assert_eq!(panel.selected_constants.len(), 2);
        assert!(panel.selected_constants.contains("ACV 22V"));
    }

    #[test]
    fn constant_row_click_focuses_and_ctrl_click_multi_selects() {
        let mut panel = CalDeepAnalyzerPanel::default();
        panel.seed_demo_history();
        assert!(panel.selected_constants.len() >= 2);
        // Plain click focuses a single constant on the chart
        panel.focus_constant("DCV 11V", false);
        assert_eq!(panel.selected_constants.len(), 1);
        assert!(panel.selected_constants.contains("DCV 11V"));
        assert_eq!(panel.selected_constant.as_deref(), Some("DCV 11V"));
        // Ctrl+Click adds another constant to multi-select
        panel.focus_constant("ACV 22V", true);
        assert_eq!(panel.selected_constants.len(), 2);
        assert!(panel.selected_constants.contains("DCV 11V"));
        assert!(panel.selected_constants.contains("ACV 22V"));
        assert_eq!(panel.selected_constant.as_deref(), Some("ACV 22V"));
        // Plain click on another constant switches focus cleanly
        panel.focus_constant("ACV 22V", false);
        assert_eq!(panel.selected_constants.len(), 1);
        assert!(panel.selected_constants.contains("ACV 22V"));
    }

    #[test]
    fn fleet_health_ranking_identifies_best_serial_unit() {
        let rep_a = analyze_calcheck_history(
            "Fluke 5720A",
            "SN0001",
            "CalCheck",
            &[
                mk_row("SN0001", "2026-01-01T00:00:00Z", "DCV 11V", 0.15),
                mk_row("SN0001", "2026-02-01T00:00:00Z", "DCV 11V", 0.18),
            ],
        );
        let rep_b = analyze_calcheck_history(
            "Fluke 5720A",
            "SN0002",
            "CalCheck",
            &[
                mk_row("SN0002", "2026-01-01T00:00:00Z", "DCV 11V", 2.50),
                mk_row("SN0002", "2026-02-01T00:00:00Z", "DCV 11V", 4.10),
            ],
        );
        let reports = vec![
            (0, "Fluke 5720A SN0001".to_string(), rep_a),
            (1, "Fluke 5720A SN0002".to_string(), rep_b),
        ];
        let mut sel = BTreeSet::new();
        sel.insert("DCV 11V".to_string());
        let ranked = compute_fleet_health_ranking(&reports, &sel);
        assert_eq!(ranked.len(), 2);
        assert_eq!(ranked[0].serial, "SN0001");
        assert!(ranked[0].health_score < ranked[1].health_score);
    }
}
