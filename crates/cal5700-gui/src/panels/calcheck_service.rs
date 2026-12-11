//! Calibrator Service Diagnostics (`CAL_CHK`, `*TST?`, Historical Drift Trends, Fault Queue)
//! and Automated DAC Linearity / AC Flatness Sweep Panels (`57xxCal` & `DatronCal`).

use crate::app::EndpointFormState;
use crate::theme::{card_frame, draw_pill, draw_subtle_grid_marks, Palette};
use cal5700_core::{
    compute_best_fit_inl_ppm_fs, export_linearity_records, load_calcheck_csv,
    write_calcheck_pdf_report, write_linearity_pdf_report, CalCheckHistoryRow, CalCheckSummary,
    EngineChannels, EngineCommand, LinearityAuxMeter, LinearityPointRecord, LinearityPreAcal,
    LinearitySweepConfig, RangePointResult, RunConfiguration,
};
use cal5700_instruments::{CalibratorLiveState, Meter3458ALiveState};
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
        let label = if summary.report_title.trim().is_empty() {
            "CAL_CHK"
        } else {
            summary.report_title.trim()
        };
        let msg = format!(
            "{label} completed for {} SN {} ({} entries, {} faults)",
            summary.model,
            summary.serial,
            summary.shifts.len(),
            summary.faults.len()
        );
        let link_p = summary
            .report_txt_path
            .clone()
            .or_else(|| self.history_csv_path.clone());
        self.last_calcheck = Some(summary);
        self.status_banner = Some((ok, msg, link_p));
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
                        if let Some(ref p) = opt_path {
                            if p.exists() && ui.small_button("Open File").clicked() {
                                open_file_in_os(p);
                            }
                        }
                        if ui.small_button("Dismiss").clicked() {
                            dismiss_banner = true;
                        }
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

                let rpt_chk_btn = egui::Button::new(
                    RichText::new("Read CAL_RPT? CHECK")
                        .size(13.2)
                        .strong(),
                )
                .min_size(egui::vec2(162.0, 38.0));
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
                .min_size(egui::vec2(150.0, 38.0));
                if ui
                    .add_enabled(!is_busy, rpt_cal_btn)
                    .on_hover_text(
                        "Reads the stored active calibration constants report (`CAL_RPT? CAL`) from calibrator NVM and saves `.txt`",
                    )
                    .clicked()
                {
                    let _ = channels.cmd_tx.send(EngineCommand::ReadCalReport {
                        config: config.clone(),
                        check_set: false,
                    });
                }

                let zero_btn = egui::Button::new(
                    RichText::new("Run CAL_ZERO (Zero Adjust)")
                        .size(13.4)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.weak)
                .min_size(egui::vec2(198.0, 38.0));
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
                            report_title: String::new(),
                            report_txt_path: None,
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

                let stby_btn = egui::Button::new(
                    RichText::new("ABORT (STBY)").strong().color(Color32::WHITE),
                )
                .fill(pal.hv_danger)
                .min_size(egui::vec2(125.0, 38.0));
                if ui.add(stby_btn).clicked() {
                    channels.trigger_emergency_standby();
                }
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
            crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                Plot::new("service_calcheck_drift_plot")
                    .height(210.0)
                    .legend(Legend::default())
                    .show_grid([false, false])
                    .x_axis_label("CalCheck Run / Constant Index")
                    .y_axis_label("Shift (ppm / % Spec)")
                    .show(ui, |plot_ui| {
                        draw_subtle_grid_marks(plot_ui);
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
                        let hdr = if cc.report_title.trim().is_empty() {
                            "Raw CAL_RPT? Output".to_string()
                        } else {
                            format!("Raw Output — {}", cc.report_title.trim())
                        };
                        egui::CollapsingHeader::new(hdr)
                            .id_salt("svc_raw_cal_rpt")
                            .default_open(true)
                            .show(ui, |ui| {
                                if let Some(ref tp) = cc.report_txt_path {
                                    ui.horizontal(|ui| {
                                        ui.monospace(tp.display().to_string());
                                        if tp.exists() && ui.small_button("Open .txt").clicked() {
                                            open_file_in_os(tp);
                                        }
                                    });
                                }
                                egui::ScrollArea::vertical()
                                    .max_height(140.0)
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

type SuncalPendingSlot = std::sync::Arc<
    std::sync::Mutex<Option<Result<cal5700_core::gum_mc::SuncalHostArtifacts, String>>>,
>;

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
    pub selected_record_idx: Option<usize>,
    pub suncal_reports: std::collections::BTreeMap<usize, (PathBuf, PathBuf)>,
    pub suncal_pending: Option<(usize, SuncalPendingSlot)>,
    pub last_table_panel_rect: Option<egui::Rect>,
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
            selected_record_idx: None,
            suncal_reports: std::collections::BTreeMap::new(),
            suncal_pending: None,
            last_table_panel_rect: None,
        }
    }
}

fn range_presets_for(
    func: &str,
    is_datron: bool,
) -> &'static [(&'static str, &'static str, f64, &'static str)] {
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
            ("10 mV (R3)", "R3", 0.01, "V"),
            ("100 mV (R4)", "R4", 0.1, "V"),
            ("1 V (R5)", "R5", 1.0, "V"),
            ("10 V (R6)", "R6", 10.0, "V"),
            ("100 V (R7)", "R7", 100.0, "V"),
            ("700 V / 1 kV (R8)", "R8", 700.0, "V"),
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
    pub fn on_point_completed(&mut self, record: LinearityPointRecord) {
        self.records.push(record);
        compute_best_fit_inl_ppm_fs(&mut self.records, self.sweep.full_scale_value);
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    pub fn on_sweep_completed(&mut self, mut records: Vec<LinearityPointRecord>, aborted: bool) {
        compute_best_fit_inl_ppm_fs(&mut records, self.sweep.full_scale_value);
        self.records = records;
        self.running = false;
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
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
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show_linearity_only(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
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
            is_busy,
            campaign_paused,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        pal: &Palette,
        config: &RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
        is_busy: bool,
        campaign_paused: bool,
    ) {
        let is_datron = config.calibrator_family.is_datron();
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
                            if p.exists() && ui.small_button("Open File").clicked() {
                                open_file_in_os(p);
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
            self.status_banner = None;
        }

        // 1. Compact Sweep Configuration & Multi-Meter Fleet Bar
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Sense / Source Function:").strong());
                for f in ["DCV", "ACV", "DCI", "ACI"] {
                    let active = self.sweep.function.eq_ignore_ascii_case(f);
                    if ui.selectable_label(active, f).clicked() {
                        self.apply_function_defaults(f, is_datron);
                        let cal_fn = match self.sweep.function.to_ascii_uppercase().as_str() {
                            "ACV" => cal5700_instruments::CalFunction::AcVolts,
                            "DCI" => cal5700_instruments::CalFunction::DcCurrent,
                            "ACI" => cal5700_instruments::CalFunction::AcCurrent,
                            _ => cal5700_instruments::CalFunction::DcVolts,
                        };
                        self.sweep.source_digits =
                            cal5700_instruments::units::default_source_digits(
                                is_datron,
                                cal_fn,
                                &self.sweep.range_token,
                            );
                    }
                }
                ui.separator();
                ui.label(RichText::new("Range:").strong());
                let presets = range_presets_for(&self.sweep.function, is_datron);
                let cur_range_lbl = presets
                    .iter()
                    .find(|(_, tok, _, _)| *tok == self.sweep.range_token)
                    .map(|(lbl, _, _, _)| (*lbl).to_string())
                    .unwrap_or_else(|| format!("{} ({} {})", self.sweep.range_token, self.sweep.full_scale_value, self.sweep.unit));
                egui::ComboBox::from_id_salt("linearity_range_dropdown")
                    .selected_text(cur_range_lbl)
                    .width(175.0)
                    .show_ui(ui, |ui| {
                        for &(lbl, tok, fs_v, u_str) in presets {
                            let selected = self.sweep.range_token == tok;
                            if ui.selectable_label(selected, lbl).clicked() {
                                self.sweep.range_token = tok.to_string();
                                self.sweep.full_scale_value = fs_v;
                                self.sweep.unit = u_str.to_string();
                                let cal_fn = match self.sweep.function.to_ascii_uppercase().as_str() {
                                    "ACV" => cal5700_instruments::CalFunction::AcVolts,
                                    "DCI" => cal5700_instruments::CalFunction::DcCurrent,
                                    "ACI" => cal5700_instruments::CalFunction::AcCurrent,
                                    _ => cal5700_instruments::CalFunction::DcVolts,
                                };
                                self.sweep.source_digits =
                                    cal5700_instruments::units::default_source_digits(
                                        is_datron,
                                        cal_fn,
                                        &self.sweep.range_token,
                                    );
                                self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                            }
                        }
                    });
                ui.checkbox(
                    &mut self.sweep.range_lock,
                    if is_datron { "Fixed Range" } else { "Range Lock" },
                );
                ui.separator();
                ui.label("DMM Range (Locked):");
                let cur_dmm = self.sweep.dmm_range_override.map(|v| format!("{v} {}", self.sweep.unit)).unwrap_or_else(|| "Auto-lock from FS".to_string());
                egui::ComboBox::from_id_salt("lin_dmm_rng_ovr")
                    .selected_text(cur_dmm)
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.sweep.dmm_range_override, None, "Auto-lock from FS");
                        if self.sweep.function == "DCV" {
                            for v in [0.1, 1.0, 10.0, 100.0, 1000.0] {
                                ui.selectable_value(&mut self.sweep.dmm_range_override, Some(v), format!("{v} V"));
                            }
                        } else if self.sweep.function == "ACV" {
                            for v in [0.1, 1.0, 10.0, 100.0, 700.0] {
                                ui.selectable_value(&mut self.sweep.dmm_range_override, Some(v), format!("{v} V"));
                            }
                        } else {
                            for v in [1e-4, 1e-3, 0.01, 0.1, 1.0] {
                                ui.selectable_value(&mut self.sweep.dmm_range_override, Some(v), format!("{v} A"));
                            }
                        }
                    });
                ui.separator();
                ui.label("Source Digits:");
                egui::ComboBox::from_id_salt("lin_src_dig")
                    .selected_text(format!("{:.1}", self.sweep.source_digits))
                    .width(55.0)
                    .show_ui(ui, |ui| {
                        for d in [4.5_f32, 5.5, 6.5, 7.5, 8.5] {
                            ui.selectable_value(&mut self.sweep.source_digits, d, format!("{d:.1}"));
                        }
                    });
                ui.separator();
                ui.label("FS:");
                let max_fs = match self.sweep.function.as_str() {
                    "ACV" => 700.0,
                    "DCI" | "ACI" => 1.05,
                    _ => 1000.0,
                };
                if self.sweep.full_scale_value > max_fs {
                    self.sweep.full_scale_value = max_fs;
                }
                ui.add(
                    egui::DragValue::new(&mut self.sweep.full_scale_value)
                        .speed(0.1)
                        .range(1e-6..=max_fs)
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

                ui.separator();
                ui.label("Pre-Sweep ACAL:");
                egui::ComboBox::from_id_salt("lin_pre_acal")
                    .selected_text(self.sweep.pre_acal.label())
                    .width(98.0)
                    .show_ui(ui, |ui| {
                        for mode in [LinearityPreAcal::Off, LinearityPreAcal::Dcv, LinearityPreAcal::All] {
                            ui.selectable_value(&mut self.sweep.pre_acal, mode, mode.label());
                        }
                    });

                let aux_en = self.sweep.aux_meters.iter().filter(|m| m.enabled).count();
                let fleet_lbl = format!("Meters ({} active) v", 1 + aux_en);
                if ui
                    .selectable_label(self.show_aux_meters_drawer, fleet_lbl)
                    .on_hover_text("Configure up to 8 HP 3458A DMMs in parallel (1 Primary + up to 7 Auxiliary meters)")
                    .clicked()
                {
                    self.show_aux_meters_drawer = !self.show_aux_meters_drawer;
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Span:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.start_pct_fs)
                        .speed(1.0)
                        .range(-110.0..=110.0)
                        .fixed_decimals(1)
                        .suffix("% FS"),
                );
                ui.label("..");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.stop_pct_fs)
                        .speed(1.0)
                        .range(-110.0..=110.0)
                        .fixed_decimals(1)
                        .suffix("% FS"),
                );
                ui.label("Steps:");
                ui.add(egui::DragValue::new(&mut self.sweep.step_count).range(3..=401));
                ui.selectable_value(&mut self.sweep.randomized_order, false, "Sequential");
                ui.selectable_value(&mut self.sweep.randomized_order, true, "Randomized");

                ui.separator();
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
                        .fixed_decimals(2),
                );
                ui.label("Samples:");
                let samples_resp =
                    ui.add(egui::DragValue::new(&mut self.sweep.samples_per_step).range(1..=1_000_000));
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

                let start_btn = egui::Button::new(
                    RichText::new("Start Sweep")
                        .size(13.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.good)
                .min_size(egui::vec2(114.0, 28.0));
                if ui
                    .add_enabled(!is_busy && !self.running, start_btn)
                    .clicked()
                {
                    for (m, form) in self.sweep.aux_meters.iter_mut().zip(self.aux_forms.iter()) {
                        m.endpoint = form.to_endpoint();
                    }
                    self.records.clear();
                    self.selected_record_idx = None;
                    self.suncal_reports.clear();
                    self.suncal_pending = None;
                    self.running = true;
                    let _ = channels.cmd_tx.send(EngineCommand::StartLinearitySweep {
                        config: config.clone(),
                        sweep: self.sweep.clone(),
                    });
                }

                if ui
                    .add_enabled(!self.records.is_empty(), egui::Button::new(".csv"))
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

                if ui
                    .add_enabled(!self.records.is_empty(), egui::Button::new(".dsv"))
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
                    .add_enabled(!self.records.is_empty(), egui::Button::new("Export PDF"))
                    .on_hover_text("Generate Landscape A4 PDF with full-page light-theme vector INL chart, ±1σ error bars, and full recorded table")
                    .clicked()
                {
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let path = config.output_dir.join(format!(
                        "linearity_{}_{}_{ts}.pdf",
                        self.sweep.function, self.sweep.range_token
                    ));
                    let cal_id = calibrator_state
                        .map(|c| format!("{:?} SN {}", c.model, c.serial))
                        .unwrap_or_else(|| {
                            if is_datron {
                                "Datron 4708/4808".to_string()
                            } else {
                                "Fluke 57xx Calibrator".to_string()
                            }
                        });
                    let mtr_id = meter_state
                        .map(|m| m.id_string.clone())
                        .unwrap_or_else(|| "HP 3458A".to_string());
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

                let stby_btn = egui::Button::new(
                    RichText::new("ABORT (STBY)").strong().color(Color32::WHITE),
                )
                .fill(pal.hv_danger)
                .min_size(egui::vec2(106.0, 28.0));
                if ui.add(stby_btn).clicked() {
                    self.running = false;
                    channels.trigger_emergency_standby();
                }
                if ui.button(if campaign_paused { "▶ RESUME" } else { "⏸ PAUSE" }).clicked() {
                    channels.set_paused(!campaign_paused);
                }
            });

            if self.show_aux_meters_drawer {
                ui.add_space(6.0);
                ui.separator();
                while self.aux_forms.len() < self.sweep.aux_meters.len() {
                    let ep = &self.sweep.aux_meters[self.aux_forms.len()].endpoint;
                    self.aux_forms.push(EndpointFormState::from_endpoint(ep));
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Parallel Multi-Meter Fleet: Primary 3458A [{}] + up to 7 Auxiliary 3458As",
                            config.meter_endpoint.bus_summary()
                        ))
                        .size(12.2)
                        .strong()
                        .color(pal.text_secondary),
                    );
                    if self.sweep.aux_meters.len() < 7
                        && ui.small_button("+ Add Auxiliary 3458A").clicked()
                    {
                        let idx = self.sweep.aux_meters.len() + 2;
                        let mut form = EndpointFormState::from_endpoint(&config.meter_endpoint);
                        form.prologix_pad = (21 + idx as u8).min(30);
                        form.vxi11_pad = (21 + idx as u8).min(30);
                        let ep = form.to_endpoint();
                        self.aux_forms.push(form);
                        self.sweep.aux_meters.push(LinearityAuxMeter {
                            enabled: true,
                            label: format!("3458A #{idx}"),
                            endpoint: ep,
                            nplc: self.sweep.nplc,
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
                        let cur_b = f.backend_idx.min(4);
                        egui::ComboBox::from_id_salt(format!("aux_m_bk_{i}"))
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
                                ui.weak("Sim 3458A");
                            }
                        }
                        ui.label("NPLC:");
                        ui.add(
                            egui::DragValue::new(&mut m.nplc)
                                .speed(0.5)
                                .range(0.001..=1000.0)
                                .fixed_decimals(2),
                        );
                        egui::ComboBox::from_id_salt(format!("aux_m_acal_{i}"))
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
                        if ui.small_button("Remove").clicked() {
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
                    RichText::new("DUT Linearity (Best-Fit INL) & AC Flatness")
                        .size(14.5)
                        .strong(),
                );
                if ui
                    .selectable_value(
                        &mut self.plot_raw_error_instead_of_inl,
                        false,
                        "Best-Fit INL (ppm FS)",
                    )
                    .changed()
                    || ui
                        .selectable_value(
                            &mut self.plot_raw_error_instead_of_inl,
                            true,
                            "Raw Error (ppm FS)",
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
                egui::ComboBox::from_id_salt("lin_smooth_win")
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
                    .small_button("Auto-Fit")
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

            let mut sorted_pts: Vec<&LinearityPointRecord> = self.records.iter().collect();
            sorted_pts.sort_by(|a, b| a.nominal.total_cmp(&b.nominal));

            let fs = self.sweep.full_scale_value.abs().max(1e-9);
            let x_of = |r: &LinearityPointRecord| -> f64 {
                if self.plot_x_pct_fs {
                    r.pct_full_scale
                } else {
                    r.nominal
                }
            };

            let mut x_min_nom = if self.plot_x_pct_fs {
                self.sweep.start_pct_fs.min(self.sweep.stop_pct_fs)
            } else {
                (self.sweep.start_pct_fs.min(self.sweep.stop_pct_fs) / 100.0) * fs
            };
            let mut x_max_nom = if self.plot_x_pct_fs {
                self.sweep.start_pct_fs.max(self.sweep.stop_pct_fs)
            } else {
                (self.sweep.start_pct_fs.max(self.sweep.stop_pct_fs) / 100.0) * fs
            };
            for r in &sorted_pts {
                let xv = x_of(r);
                x_min_nom = x_min_nom.min(xv);
                x_max_nom = x_max_nom.max(xv);
            }
            let x_span = (x_max_nom - x_min_nom).abs().max(1e-6);
            let x_lo_bound = x_min_nom - x_span * 0.03;
            let x_hi_bound = x_max_nom + x_span * 0.03;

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
            // Exact [min_datapoint - 10%, max_datapoint + 10%] vertical bounds without jumping when ±1σ is unchecked
            let y_pad = ((y_hi - y_lo).abs() * 0.10).max(0.015);
            let (fit_y0, fit_y1) = if self.custom_y_bounds && self.y_max_ppm > self.y_min_ppm {
                (self.y_min_ppm, self.y_max_ppm)
            } else {
                (y_lo - y_pad, y_hi + y_pad)
            };

            let lin_plot_nonce = self.reset_bounds_nonce
                ^ ((self.plot_x_pct_fs as u64) << 16)
                ^ ((self.show_error_bars as u64) << 17)
                ^ ((self.plot_raw_error_instead_of_inl as u64) << 18)
                ^ ((self.sweep.smoothing_window as u64) << 20);

            let plot_h = (ui.available_height() - 4.0).max(165.0);
            let x_lbl = if self.plot_x_pct_fs {
                "Nominal Setpoint (% Full Scale)".to_string()
            } else {
                format!("Nominal Setpoint ({})", self.sweep.unit)
            };
            let primary_name = meter_state
                .map(|m| m.id_string.clone())
                .unwrap_or_else(|| "Primary 3458A".to_string());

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
            crate::theme::interactive_plot("linearity_inl_sweep_plot", lin_plot_nonce)
                .height(plot_h)
                .legend(
                    Legend::default()
                        .position(egui_plot::Corner::LeftTop)
                        .background_alpha(0.72),
                )
                .grid_spacing(13.0..=28.0)
                .y_grid_spacer(crate::panels::plots::spec_aware_y_grid_spacer(None))
                .y_axis_formatter(crate::panels::plots::spec_aware_y_axis_formatter(None))
                .y_axis_min_width(52.0)
                .x_axis_label(x_lbl)
                .y_axis_label(if self.plot_raw_error_instead_of_inl {
                    "Error (ppm FS)"
                } else {
                    "INL (ppm FS)"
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
                        for r in &sorted_pts {
                            if let Some(ar) = r.aux_readings.get(ai) {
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
                });
            });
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
                    .strong(),
                );
                if let Some(sel_rec) = self
                    .selected_record_idx
                    .and_then(|i| self.records.get(i))
                    .or_else(|| self.records.last())
                    .cloned()
                {
                    ui.separator();
                    let fs = self.sweep.full_scale_value.abs().max(1e-9);
                    let ref_ppm_fs = match config.effective_meter_ref_tier() {
                        cal5700_core::manual_specs::Meter3458ARefTier::Hfl => 0.15,
                        cal5700_core::manual_specs::Meter3458ARefTier::Opt002 => 0.25,
                        cal5700_core::manual_specs::Meter3458ARefTier::Standard => 0.50,
                    };
                    if ui
                        .small_button(format!("Suncal (.yaml, Step #{})", sel_rec.step_index + 1))
                        .on_hover_text("Export this captured INL step to a Sandia Suncal .yaml project file")
                        .clicked()
                    {
                        let ts = Utc::now().format("%Y%m%d_%H%M%S");
                        let yaml_req = config.output_dir.join(format!(
                            "suncal_inl_step{:03}_{ts}.yaml",
                            sel_rec.step_index + 1
                        ));
                        match cal5700_core::gum_mc::export_linearity_suncal_yaml(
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
                            ))
                            .small(),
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
                            let res = cal5700_core::gum_mc::run_host_suncal_linearity_pdf(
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
            ui.add_space(4.0);

            let mut deferred_open_pdf: Option<PathBuf> = None;
            let tbl_h = (ui.available_height() - 4.0).max(80.0);
            ui.scope(|ui| {
                ui.style_mut().interaction.selectable_labels = false;
                TableBuilder::new(ui)
                .id_salt("linearity_sweep_records_tbl")
                .sense(egui::Sense::click())
                .striped(true)
                .resizable(true)
                .max_scroll_height(tbl_h)
                .column(Column::initial(38.0))
                .column(Column::initial(40.0))
                .column(Column::initial(62.0))
                .column(Column::initial(108.0))
                .column(Column::initial(120.0))
                .column(Column::initial(84.0))
                .column(Column::initial(84.0))
                .column(Column::initial(78.0))
                .column(Column::initial(62.0))
                .column(Column::remainder().at_least(210.0))
                .header(22.0, |mut h| {
                    for c in [
                        "Step",
                        "Ord",
                        "% FS",
                        "Nominal",
                        "Measured Mean",
                        "Raw (ppm FS)",
                        "INL (ppm FS)",
                        "1σ (ppm FS)",
                        "DMM °C",
                        "Kept / Lab THP",
                    ] {
                        h.col(|ui| {
                            ui.label(RichText::new(c).size(12.0).strong());
                        });
                    }
                })
                .body(|body| {
                    body.rows(22.0, self.records.len(), |mut row| {
                        let r_idx = row.index();
                        let r = &self.records[r_idx];
                        row.set_selected(self.selected_record_idx == Some(r_idx));
                        row.col(|ui| {
                            ui.monospace((r.step_index + 1).to_string());
                        });
                        row.col(|ui| {
                            ui.monospace((r.sweep_order_index + 1).to_string());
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
                            ui.monospace(format!("±{:.3}", r.stdev_ppm_fs));
                        });
                        row.col(|ui| {
                            ui.monospace(
                                r.meter_temp_c
                                    .map(|t| format!("{t:.2}"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                        row.col(|ui| {
                            let env_str = match (r.env_temp_c, r.env_rh_pct, r.env_pressure_hpa) {
                                (Some(et), Some(rh), Some(pr)) => {
                                    format!(
                                        "n={} • {et:.2}°C • {rh:.1}%RH • {pr:.1}hPa",
                                        r.kept_samples
                                    )
                                }
                                (Some(et), Some(rh), None) => {
                                    format!("n={} • {et:.2}°C • {rh:.1}%RH", r.kept_samples)
                                }
                                (Some(et), None, _) => {
                                    format!("n={} • Lab {et:.2}°C", r.kept_samples)
                                }
                                _ if !r.aux_readings.is_empty() => {
                                    format!(
                                        "n={} (+{} aux DMMs)",
                                        r.kept_samples,
                                        r.aux_readings.len()
                                    )
                                }
                                _ => format!("n={}", r.kept_samples),
                            };
                            ui.horizontal(|ui| {
                                if let Some((yaml_p, pdf_p)) = self.suncal_reports.get(&r.step_index)
                                {
                                    if pdf_p.exists()
                                        && ui
                                            .add(egui::Link::new(
                                                RichText::new("[📄 Suncal PDF]")
                                                    .size(11.5)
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
                                ui.monospace(env_str);
                            });
                        });
                        if row.response().clicked() {
                            self.selected_record_idx = Some(r_idx);
                        }
                    });
                });
            });
            if let Some(pdf_p) = deferred_open_pdf {
                crate::app::Cal5700App::open_file_with_os_default(&pdf_p);
            }
        });
    }
}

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
        config: &RunConfiguration,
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
                    RichText::new("2. DUT Linearity / AC Flatness Sweep")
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
        config: &RunConfiguration,
        channels: &EngineChannels,
        calibrator_state: Option<&CalibratorLiveState>,
        meter_state: Option<&Meter3458ALiveState>,
        is_busy: bool,
        campaign_paused: bool,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("DUT Linearity & AC Flatness Sweep")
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
            is_busy,
            campaign_paused,
        );
    }
}
