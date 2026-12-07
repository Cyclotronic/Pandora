//! Calibrator Service Diagnostics (`CAL_CHK`, `*TST?`, Historical Drift Trends, Fault Queue)
//! and Automated DAC Linearity / AC Flatness Sweep Panels (`57xxCal` & `DatronCal`).

use crate::theme::{card_frame, draw_pill, draw_subtle_grid_marks, Palette};
use cal5700_core::{
    compute_best_fit_inl_ppm_fs, export_linearity_records, load_calcheck_csv,
    write_calcheck_pdf_report, CalCheckHistoryRow, CalCheckSummary, EngineChannels, EngineCommand,
    LinearityPointRecord, LinearitySweepConfig, RangePointResult, RunConfiguration,
};
use cal5700_instruments::CalibratorLiveState;
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{Bar, BarChart, HLine, Legend, Line, LineStyle, MarkerShape, Plot, Points};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn open_file_in_os(path: &Path) {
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

/// Self-contained UI panel for internal `CAL_CHK` (`CalCheck`), `*TST?` self-diagnostics,
/// `<model>_<serial>_calcheck_history.csv` drift visualization, PDF export, and Fault Queue inspection.
#[derive(Debug, Clone)]
pub struct ServiceFunctionsPanel {
    pub last_calcheck: Option<CalCheckSummary>,
    pub history_rows: Vec<CalCheckHistoryRow>,
    pub history_csv_path: Option<PathBuf>,
    pub last_self_test: Option<(i32, Vec<(u16, String)>)>,
    pub fault_queue_log: Vec<(String, u16, String)>,
    pub constant_filter: String,
    pub attach_verification_results: bool,
    pub status_banner: Option<(bool, String, Option<PathBuf>)>,
}

impl Default for ServiceFunctionsPanel {
    fn default() -> Self {
        Self {
            last_calcheck: None,
            history_rows: Vec::new(),
            history_csv_path: None,
            last_self_test: None,
            fault_queue_log: Vec::new(),
            constant_filter: String::new(),
            attach_verification_results: true,
            status_banner: None,
        }
    }
}

impl ServiceFunctionsPanel {
    /// Ingests an `EngineEvent::CalCheckCompleted` event and refreshes the CSV drift history.
    pub fn on_calcheck_completed(&mut self, summary: CalCheckSummary, output_dir: &Path) {
        let ts = summary.captured_at_utc.clone();
        for (code, expl) in &summary.faults {
            self.fault_queue_log.push((ts.clone(), *code, expl.clone()));
        }
        if let Some(ref csv_path) = summary.history_csv_path {
            if let Ok(rows) = load_calcheck_csv(csv_path) {
                self.history_rows = rows;
                self.history_csv_path = Some(csv_path.clone());
            }
        } else {
            self.load_history_from_dir(output_dir, Some(&summary.serial));
        }
        let ok = summary.faults.is_empty();
        let msg = format!(
            "CAL_CHK completed for {} SN {} ({} shift entries, {} faults)",
            summary.model,
            summary.serial,
            summary.shifts.len(),
            summary.faults.len()
        );
        let csv_p = self.history_csv_path.clone();
        self.last_calcheck = Some(summary);
        self.status_banner = Some((ok, msg, csv_p));
    }

    /// Ingests an `EngineEvent::SelfTestCompleted` event and appends any faults to the viewer.
    pub fn on_self_test_completed(&mut self, status_code: i32, faults: Vec<(u16, String)>) {
        let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
        for (code, expl) in &faults {
            self.fault_queue_log.push((ts.clone(), *code, expl.clone()));
        }
        let ok = status_code == 0 && faults.is_empty();
        let msg = if ok {
            "*TST? Self-Test PASSED (code 0, 0 faults queued).".to_string()
        } else {
            format!(
                "*TST? Self-Test reported status {status_code} ({} fault(s) drained).",
                faults.len()
            )
        };
        self.last_self_test = Some((status_code, faults));
        self.status_banner = Some((ok, msg, None));
    }

    /// Scans `dir` for `<model>_<serial>_calcheck_history.csv` and loads all rows.
    pub fn load_history_from_dir(&mut self, dir: &Path, serial_hint: Option<&str>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut candidates: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|de| de.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with("_calcheck_history.csv"))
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
                self.history_rows = rows;
                self.history_csv_path = Some(path);
            }
        }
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
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                dismiss_banner = true;
                            }
                            if let Some(ref p) = opt_path {
                                if p.exists() && ui.small_button("Open File").clicked() {
                                    open_file_in_os(p);
                                }
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }
        if dismiss_banner {
            self.status_banner = None;
        }

        // 1. Service Action Controls & KPI Strip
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
                .min_size(egui::vec2(205.0, 38.0));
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
                    RichText::new("Run *TST? Self-Test")
                        .size(14.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.good)
                .min_size(egui::vec2(175.0, 38.0));
                if ui
                    .add_enabled(!is_busy, tst_btn)
                    .on_hover_text(
                        "Places calibrator in STBY, runs full *TST? internal self-diagnostics (180 s timeout), and drains FAULT?/EXPLAIN?",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::RunSelfTest {
                        config: config.clone(),
                    });
                }

                if ui
                    .add_sized([145.0, 38.0], egui::Button::new("Load History CSV"))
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

                let can_pdf = self.last_calcheck.is_some() || !self.history_rows.is_empty();
                let pdf_btn = egui::Button::new(
                    RichText::new("Export CalCheck PDF")
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.pass)
                .min_size(egui::vec2(165.0, 38.0));
                if ui.add_enabled(can_pdf, pdf_btn).clicked() {
                    let summary = self.last_calcheck.clone().unwrap_or_else(|| {
                        let last = self.history_rows.last().unwrap();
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
                            history_csv_path: self.history_csv_path.clone(),
                        }
                    });
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let out_path = config.output_dir.join(format!(
                        "{}_{}_calcheck_{ts}.pdf",
                        summary.model, summary.serial
                    ));
                    let attached = if self.attach_verification_results && !completed_results.is_empty()
                    {
                        Some(completed_results)
                    } else {
                        None
                    };
                    match write_calcheck_pdf_report(&summary, &self.history_rows, attached, &out_path)
                    {
                        Ok(p) => {
                            self.status_banner = Some((
                                true,
                                format!("Saved CalCheck PDF report to {}", p.display()),
                                Some(p),
                            ));
                        }
                        Err(e) => {
                            self.status_banner = Some((
                                false,
                                format!("CalCheck PDF export failed: {e}"),
                                None,
                            ));
                        }
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let stby_btn = egui::Button::new(
                        RichText::new("ABORT (STBY)").strong().color(Color32::WHITE),
                    )
                    .fill(pal.hv_danger)
                    .min_size(egui::vec2(125.0, 38.0));
                    if ui.add(stby_btn).clicked() {
                        channels.trigger_emergency_standby();
                    }
                });
            });

            if let Some(ref cc) = self.last_calcheck {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    draw_pill(
                        ui,
                        &format!("{} SN {} (FW {})", cc.model, cc.serial, cc.firmware),
                        Color32::WHITE,
                        pal.accent,
                    );
                    draw_pill(
                        ui,
                        &format!("CAL_DATE: {}", cc.cal_date),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
                    draw_pill(
                        ui,
                        &format!("ZERO_DATE: {}", cc.zero_date),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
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
                });
            }
        });

        ui.add_space(10.0);

        // 2. CalCheck Drift Plot (Historical multi-run trends or latest shift bars)
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("CalCheck Constant & Range Shift Trends")
                        .size(15.5)
                        .strong(),
                );
                ui.label("Filter:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.constant_filter)
                        .hint_text("e.g. DC11V, OHM10K")
                        .desired_width(150.0),
                );
                if let Some(ref p) = self.history_csv_path {
                    ui.monospace(p.display().to_string());
                }
            });
            ui.add_space(4.0);

            let filt = self.constant_filter.trim().to_ascii_uppercase();
            Plot::new("service_calcheck_drift_plot")
                .height(210.0)
                .legend(Legend::default())
                .show_grid([true, true])
                .x_axis_label("CalCheck Run / Constant Index")
                .y_axis_label("Shift (ppm / % Spec)")
                .show(ui, |plot_ui| {
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 5.0 }),
                    );
                    if !self.history_rows.is_empty() {
                        let mut timestamps: Vec<String> = Vec::new();
                        for r in &self.history_rows {
                            if !timestamps.contains(&r.captured_at_utc) {
                                timestamps.push(r.captured_at_utc.clone());
                            }
                        }
                        if timestamps.len() >= 2 {
                            let mut by_const: BTreeMap<String, Vec<[f64; 2]>> = BTreeMap::new();
                            for r in &self.history_rows {
                                if !filt.is_empty()
                                    && !r.constant_or_range.to_ascii_uppercase().contains(&filt)
                                {
                                    continue;
                                }
                                if let Some(ti) =
                                    timestamps.iter().position(|t| t == &r.captured_at_utc)
                                {
                                    by_const
                                        .entry(r.constant_or_range.clone())
                                        .or_default()
                                        .push([(ti + 1) as f64, r.shift_ppm_or_val]);
                                }
                            }
                            for (name, pts) in by_const.into_iter().take(16) {
                                plot_ui.line(Line::new(pts.clone()).name(&name).width(2.0_f32));
                                plot_ui.points(Points::new(pts).name(name).radius(4.2_f32));
                            }
                            return;
                        }
                    }

                    if let Some(ref cc) = self.last_calcheck {
                        let bars: Vec<Bar> = cc
                            .shifts
                            .iter()
                            .filter(|s| {
                                filt.is_empty()
                                    || s.constant_or_range.to_ascii_uppercase().contains(&filt)
                            })
                            .enumerate()
                            .map(|(i, s)| {
                                Bar::new((i + 1) as f64, s.shift_ppm_or_val)
                                    .width(0.62)
                                    .name(&s.constant_or_range)
                                    .fill(pal.accent)
                            })
                            .collect();
                        if !bars.is_empty() {
                            plot_ui.bar_chart(BarChart::new(bars).name("CAL_CHK Shift"));
                        }
                    }
                });
        });

        ui.add_space(10.0);

        // 3. History Table + Fault Queue Viewer
        ui.columns(2, |cols| {
            card_frame(pal).show(&mut cols[0], |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!(
                        "CalCheck History Records ({})",
                        self.history_rows.len()
                    ))
                    .size(15.0)
                    .strong(),
                );
                ui.add_space(4.0);
                let filt = self.constant_filter.trim().to_ascii_uppercase();
                let filtered: Vec<&CalCheckHistoryRow> = self
                    .history_rows
                    .iter()
                    .filter(|r| {
                        filt.is_empty() || r.constant_or_range.to_ascii_uppercase().contains(&filt)
                    })
                    .collect();

                TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    .max_scroll_height(220.0)
                    .column(Column::initial(138.0))
                    .column(Column::initial(95.0))
                    .column(Column::initial(82.0))
                    .column(Column::initial(72.0))
                    .column(Column::remainder())
                    .header(22.0, |mut h| {
                        for c in ["Captured UTC", "Constant", "Shift", "Temp °C", "CAL_DAYS"] {
                            h.col(|ui| {
                                ui.label(RichText::new(c).strong());
                            });
                        }
                    })
                    .body(|body| {
                        body.rows(22.0, filtered.len(), |mut row| {
                            let r = filtered[row.index()];
                            row.col(|ui| {
                                ui.monospace(&r.captured_at_utc);
                            });
                            row.col(|ui| {
                                ui.monospace(&r.constant_or_range);
                            });
                            row.col(|ui| {
                                ui.monospace(format!("{:+.4}", r.shift_ppm_or_val));
                            });
                            row.col(|ui| {
                                ui.monospace(if r.cal_temp_c.is_finite() {
                                    format!("{:.2}", r.cal_temp_c)
                                } else {
                                    "—".to_string()
                                });
                            });
                            row.col(|ui| {
                                ui.monospace(r.cal_days.to_string());
                            });
                        });
                    });
            });

            card_frame(pal).show(&mut cols[1], |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Instrument Fault Queue Viewer ({})",
                            self.fault_queue_log.len()
                        ))
                        .size(15.0)
                        .strong(),
                    );
                    if let Some((code, ref f)) = self.last_self_test {
                        draw_pill(
                            ui,
                            &format!("*TST? = {code} ({} faults)", f.len()),
                            Color32::WHITE,
                            if code == 0 && f.is_empty() {
                                pal.good
                            } else {
                                pal.bad
                            },
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if !self.fault_queue_log.is_empty() && ui.small_button("Clear").clicked() {
                            self.fault_queue_log.clear();
                        }
                    });
                });
                ui.add_space(4.0);

                if self.fault_queue_log.is_empty() {
                    ui.label(
                        RichText::new("No faults queued (`FAULT?` returned `0`).")
                            .color(pal.text_muted),
                    );
                } else {
                    TableBuilder::new(ui)
                        .striped(true)
                        .resizable(true)
                        .max_scroll_height(165.0)
                        .column(Column::initial(125.0))
                        .column(Column::initial(58.0))
                        .column(Column::remainder())
                        .header(22.0, |mut h| {
                            for c in ["Timestamp", "Code", "EXPLAIN? Description"] {
                                h.col(|ui| {
                                    ui.label(RichText::new(c).strong());
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(22.0, self.fault_queue_log.len(), |mut row| {
                                let (ts, code, expl) = &self.fault_queue_log[row.index()];
                                row.col(|ui| {
                                    ui.monospace(ts);
                                });
                                row.col(|ui| {
                                    ui.label(
                                        RichText::new(code.to_string())
                                            .monospace()
                                            .strong()
                                            .color(pal.bad),
                                    );
                                });
                                row.col(|ui| {
                                    ui.label(expl);
                                });
                            });
                        });
                }

                if let Some(ref cc) = self.last_calcheck {
                    if !cc.raw_report.trim().is_empty() {
                        ui.add_space(6.0);
                        egui::CollapsingHeader::new("Raw CAL_RPT? CHECK Output")
                            .id_salt("svc_raw_cal_rpt")
                            .show(ui, |ui| {
                                egui::ScrollArea::vertical()
                                    .max_height(120.0)
                                    .show(ui, |ui| {
                                        ui.monospace(&cc.raw_report);
                                    });
                            });
                    }
                }
            });
        });
    }
}

/// Self-contained UI panel for DAC INL Linearity (`-FS..+FS`) and AC Flatness sweeps,
/// supporting Sequential vs Randomized point order, Range Lock, Soak delay, `1..=1_000_000`
/// samples with `Reject First X`, live best-fit INL `egui_plot`, and `.csv` / `.dsv` export.
#[derive(Debug, Clone, Default)]
pub struct LinearitySweepPanel {
    pub sweep: LinearitySweepConfig,
    pub records: Vec<LinearityPointRecord>,
    pub running: bool,
    pub plot_raw_error_instead_of_inl: bool,
    pub status_banner: Option<(bool, String, Option<PathBuf>)>,
}

impl LinearitySweepPanel {
    pub fn on_point_completed(&mut self, record: LinearityPointRecord) {
        self.records.push(record);
        compute_best_fit_inl_ppm_fs(&mut self.records, self.sweep.full_scale_value);
    }

    pub fn on_sweep_completed(&mut self, mut records: Vec<LinearityPointRecord>, aborted: bool) {
        compute_best_fit_inl_ppm_fs(&mut records, self.sweep.full_scale_value);
        self.records = records;
        self.running = false;
        self.status_banner = Some((
            !aborted,
            if aborted {
                format!(
                    "Linearity sweep aborted ({} points captured).",
                    self.records.len()
                )
            } else {
                format!("Linearity sweep completed ({} points).", self.records.len())
            },
            None,
        ));
    }

    fn apply_function_defaults(&mut self, func: &str, is_datron: bool) {
        self.sweep.function = func.to_string();
        match func {
            "DCV" => {
                self.sweep.range_token = if is_datron { "R6" } else { "DC11V" }.to_string();
                self.sweep.full_scale_value = 10.0;
                self.sweep.unit = "V".to_string();
                self.sweep.freq_hz = 0.0;
                self.sweep.start_pct_fs = -100.0;
                self.sweep.stop_pct_fs = 100.0;
            }
            "ACV" => {
                self.sweep.range_token = if is_datron { "R6" } else { "AC22V" }.to_string();
                self.sweep.full_scale_value = 10.0;
                self.sweep.unit = "V".to_string();
                self.sweep.freq_hz = 1_000.0;
                self.sweep.start_pct_fs = 10.0;
                self.sweep.stop_pct_fs = 100.0;
            }
            "DCI" => {
                self.sweep.range_token = if is_datron { "R3" } else { "DC22MA" }.to_string();
                self.sweep.full_scale_value = 0.01;
                self.sweep.unit = "A".to_string();
                self.sweep.freq_hz = 0.0;
                self.sweep.start_pct_fs = -100.0;
                self.sweep.stop_pct_fs = 100.0;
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
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &RunConfiguration,
        channels: &EngineChannels,
        is_busy: bool,
    ) {
        let is_datron = config.calibrator_family.is_datron();
        if is_datron && self.sweep.range_token == "DC11V" {
            self.sweep.range_token = "R6".to_string();
        }
        let mut clear_banner = false;
        if let Some((ok, ref msg, ref opt_path)) = self.status_banner {
            let border = if ok { pal.good } else { pal.weak };
            Frame::NONE
                .fill(border.gamma_multiply(if pal.is_dark { 0.16 } else { 0.11 }))
                .stroke(Stroke::new(1.2_f32, border))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::symmetric(12, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, "LINEARITY SWEEP", Color32::WHITE, border);
                        ui.label(RichText::new(msg).strong().color(pal.text_primary));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Dismiss").clicked() {
                                clear_banner = true;
                            }
                            if let Some(ref p) = opt_path {
                                if p.exists() && ui.small_button("Open File").clicked() {
                                    open_file_in_os(p);
                                }
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }
        if clear_banner {
            self.status_banner = None;
        }

        // 1. Sweep Configuration & Execution Controls
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Function:").strong());
                for f in ["DCV", "ACV", "DCI", "ACI"] {
                    let active = self.sweep.function.eq_ignore_ascii_case(f);
                    if ui.selectable_label(active, f).clicked() {
                        self.apply_function_defaults(f, is_datron);
                    }
                }
                ui.separator();
                ui.label("Range Token:");
                ui.add(egui::TextEdit::singleline(&mut self.sweep.range_token).desired_width(92.0));
                ui.checkbox(
                    &mut self.sweep.range_lock,
                    if is_datron {
                        "Fixed Range (R1..R9)"
                    } else {
                        "Range Lock (RANGELCK ON)"
                    },
                );
                ui.separator();
                ui.label("Full Scale:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.full_scale_value)
                        .speed(0.1)
                        .range(1e-6..=1100.0)
                        .max_decimals(6),
                );
                ui.monospace(&self.sweep.unit);
                if self.sweep.function == "ACV" || self.sweep.function == "ACI" {
                    ui.label("Freq:");
                    ui.add(
                        egui::DragValue::new(&mut self.sweep.freq_hz)
                            .speed(10.0)
                            .range(10.0..=1_000_000.0)
                            .suffix(" Hz"),
                    );
                }
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Sweep Span:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.start_pct_fs)
                        .speed(1.0)
                        .range(-110.0..=110.0)
                        .fixed_decimals(1)
                        .suffix("% FS"),
                );
                ui.label("to");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.stop_pct_fs)
                        .speed(1.0)
                        .range(-110.0..=110.0)
                        .fixed_decimals(1)
                        .suffix("% FS"),
                );
                ui.label("Steps:");
                ui.add(egui::DragValue::new(&mut self.sweep.step_count).range(3..=401));
                let step_pct = if self.sweep.step_count > 1 {
                    (self.sweep.stop_pct_fs - self.sweep.start_pct_fs).abs()
                        / ((self.sweep.step_count - 1) as f64)
                } else {
                    0.0
                };
                ui.weak(format!("({step_pct:.2}% / step)"));

                ui.separator();
                ui.label("Order:");
                ui.selectable_value(&mut self.sweep.randomized_order, false, "Sequential");
                ui.selectable_value(&mut self.sweep.randomized_order, true, "Randomized");
            });

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Soak:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.soak_secs)
                        .speed(0.5)
                        .range(0.0..=600.0)
                        .fixed_decimals(1)
                        .suffix(" s"),
                );
                ui.label("NPLC:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.nplc)
                        .speed(0.5)
                        .range(0.001..=1000.0)
                        .fixed_decimals(3),
                );
                ui.label("Samples:");
                ui.add(egui::DragValue::new(&mut self.sweep.samples_per_step).range(1..=1_000_000));
                let max_rej = self.sweep.samples_per_step.saturating_sub(1);
                if self.sweep.reject_first_samples > max_rej {
                    self.sweep.reject_first_samples = max_rej;
                }
                ui.label("Reject First:");
                ui.add_enabled(
                    max_rej > 0,
                    egui::DragValue::new(&mut self.sweep.reject_first_samples).range(0..=max_rej),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let stby_btn = egui::Button::new(
                        RichText::new("ABORT (STBY)").strong().color(Color32::WHITE),
                    )
                    .fill(pal.hv_danger)
                    .min_size(egui::vec2(122.0, 36.0));
                    if ui.add(stby_btn).clicked() {
                        self.running = false;
                        channels.trigger_emergency_standby();
                    }

                    if ui
                        .add_enabled(!self.records.is_empty(), egui::Button::new("Export .dsv"))
                        .clicked()
                    {
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let path = config.output_dir.join(format!(
                            "linearity_{}_{}_{ts}.dsv",
                            self.sweep.function, self.sweep.range_token
                        ));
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

                    if ui
                        .add_enabled(!self.records.is_empty(), egui::Button::new("Export .csv"))
                        .clicked()
                    {
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let path = config.output_dir.join(format!(
                            "linearity_{}_{}_{ts}.csv",
                            self.sweep.function, self.sweep.range_token
                        ));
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

                    let start_btn = egui::Button::new(
                        RichText::new("Start Linearity Sweep")
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(pal.good)
                    .min_size(egui::vec2(190.0, 36.0));
                    if ui
                        .add_enabled(!is_busy && !self.running, start_btn)
                        .clicked()
                    {
                        self.records.clear();
                        self.running = true;
                        let _ = channels.cmd_tx.send(EngineCommand::StartLinearitySweep {
                            config: config.clone(),
                            sweep: self.sweep.clone(),
                        });
                    }
                });
            });
        });

        ui.add_space(10.0);

        // 2. Live Best-Fit INL / AC Flatness Plot
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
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
                    RichText::new("DAC Linearity (Best-Fit INL) & AC Flatness Curve")
                        .size(15.5)
                        .strong(),
                );
                ui.selectable_value(
                    &mut self.plot_raw_error_instead_of_inl,
                    false,
                    "Best-Fit INL (ppm FS)",
                );
                ui.selectable_value(
                    &mut self.plot_raw_error_instead_of_inl,
                    true,
                    "Raw Error / Flatness (ppm FS)",
                );
                if !self.records.is_empty() {
                    draw_pill(
                        ui,
                        &format!("Peak |INL|: {max_inl:.3} ppm FS"),
                        Color32::WHITE,
                        if max_inl <= 0.25 { pal.good } else { pal.pass },
                    );
                    draw_pill(
                        ui,
                        &format!(
                            "p-p INL: {pk_pk_inl:.3} ppm FS ({} pts)",
                            self.records.len()
                        ),
                        pal.text_primary,
                        pal.card_alt_bg,
                    );
                }
            });
            ui.add_space(4.0);

            let mut sorted_pts: Vec<&LinearityPointRecord> = self.records.iter().collect();
            sorted_pts.sort_by(|a, b| a.pct_full_scale.total_cmp(&b.pct_full_scale));

            Plot::new("linearity_inl_sweep_plot")
                .height(235.0)
                .legend(Legend::default())
                .show_grid([false, false])
                .x_axis_label("Setpoint (% Full Scale)")
                .y_axis_label(if self.plot_raw_error_instead_of_inl {
                    "Raw Error (ppm FS)"
                } else {
                    "INL Residual (ppm FS)"
                })
                .show(ui, |plot_ui| {
                    draw_subtle_grid_marks(plot_ui);
                    plot_ui.hline(
                        HLine::new(0.0)
                            .color(pal.border_strong)
                            .style(LineStyle::Dashed { length: 5.0 }),
                    );
                    let curve: Vec<[f64; 2]> = sorted_pts
                        .iter()
                        .map(|r| {
                            let y = if self.plot_raw_error_instead_of_inl {
                                r.raw_error_ppm_fs
                            } else {
                                r.inl_residual_ppm_fs
                            };
                            [r.pct_full_scale, y]
                        })
                        .collect();
                    if !curve.is_empty() {
                        plot_ui.line(
                            Line::new(curve.clone())
                                .name(format!(
                                    "{} {}",
                                    self.sweep.function, self.sweep.range_token
                                ))
                                .color(pal.good)
                                .width(2.0_f32),
                        );
                        plot_ui.points(
                            Points::new(curve)
                                .name("Sweep Points")
                                .color(pal.accent)
                                .radius(4.8_f32)
                                .shape(MarkerShape::Diamond),
                        );
                    }
                });
        });

        ui.add_space(10.0);

        // 3. Linearity Sweep Results Table
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "Sweep Measurement Records ({} / {} steps)",
                    self.records.len(),
                    self.sweep.step_count
                ))
                .size(15.0)
                .strong(),
            );
            ui.add_space(4.0);

            TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .max_scroll_height(210.0)
                .column(Column::initial(42.0))
                .column(Column::initial(52.0))
                .column(Column::initial(72.0))
                .column(Column::initial(120.0))
                .column(Column::initial(135.0))
                .column(Column::initial(95.0))
                .column(Column::initial(98.0))
                .column(Column::initial(84.0))
                .column(Column::remainder())
                .header(22.0, |mut h| {
                    for c in [
                        "Step",
                        "Order",
                        "% FS",
                        "Nominal",
                        "Measured Mean",
                        "Raw (ppm FS)",
                        "INL (ppm FS)",
                        "σ (ppm FS)",
                        "Kept / Env",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(c).strong());
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, self.records.len(), |mut row| {
                        let r = &self.records[row.index()];
                        row.col(|ui| {
                            ui.label((r.step_index + 1).to_string());
                        });
                        row.col(|ui| {
                            ui.label((r.sweep_order_index + 1).to_string());
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.1}%", r.pct_full_scale));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.7} {}", r.nominal, r.unit));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.8} {}", r.measured_mean, r.unit));
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:+.3}", r.raw_error_ppm_fs));
                        });
                        row.col(|ui| {
                            ui.label(
                                RichText::new(format!("{:+.3}", r.inl_residual_ppm_fs))
                                    .monospace()
                                    .strong()
                                    .color(pal.good),
                            );
                        });
                        row.col(|ui| {
                            ui.monospace(format!("{:.3}", r.stdev_ppm_fs));
                        });
                        row.col(|ui| {
                            let env_str = match (r.env_temp_c, r.meter_temp_c) {
                                (Some(et), _) => format!("n={} • Lab {:.2}°C", r.kept_samples, et),
                                (None, Some(mt)) => {
                                    format!("n={} • DMM {:.2}°C", r.kept_samples, mt)
                                }
                                _ => format!("n={}", r.kept_samples),
                            };
                            ui.monospace(env_str);
                        });
                    });
                });
        });
    }
}

/// Optional combined workspace view hosting both [`ServiceFunctionsPanel`] and [`LinearitySweepPanel`]
/// behind a clean sub-tab bar for 1-line integration in `app.rs`.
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
        config: &RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        completed_results: &[RangePointResult],
        is_busy: bool,
    ) {
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Service Diagnostics & Linearity")
                            .size(26.0)
                            .strong(),
                    );
                    ui.separator();
                    ui.selectable_value(
                        &mut self.active_subtab,
                        0,
                        RichText::new("1. Service Functions & CalCheck")
                            .size(14.5)
                            .strong(),
                    );
                    ui.selectable_value(
                        &mut self.active_subtab,
                        1,
                        RichText::new("2. DAC Linearity & AC Flatness Sweep")
                            .size(14.5)
                            .strong(),
                    );
                });
                ui.add_space(10.0);

                if self.active_subtab == 0 {
                    self.service.show(
                        ui,
                        pal,
                        config,
                        channels,
                        calibrator_state,
                        completed_results,
                        is_busy,
                    );
                } else {
                    self.linearity.show(ui, pal, config, channels, is_busy);
                }
            });
    }
}
