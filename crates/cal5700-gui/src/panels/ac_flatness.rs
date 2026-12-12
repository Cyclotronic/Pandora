//! Workspace 7: Dedicated 2D (`Amplitude × Frequency`) DUT AC Flatness Sweep (`#10`).
//! Supports Fluke 5790A AC Measurement Standard and HP 3458A Reference DMM, 4 selectable
//! XY scatter deviation modes (2D Freq×Amp Color Scatter, Deviation ppm/% vs Freq,
//! Flatness vs Ref Freq Δppm, and Logarithmic Gain Deviation mdB), copyable table cells,
//! and CSV / DSV / PDF report export.

use crate::theme::{card_frame, draw_pill, Palette};
use cal5700_core::{
    export_ac_flatness_records, model_display_str,
    protocol::{AcFlatnessFreqScale, Meter5790AInputChoice},
    recompute_ac_flatness_relative_metrics, write_ac_flatness_pdf_report, AcFlatnessPointRecord,
    AcFlatnessSweepConfig, EngineChannels, EngineCommand, LinearityPreAcal, LinearityRefMeter,
    RangePointResult, RunConfiguration,
};
use cal5700_instruments::{
    format_3458a_range_label, format_5790a_range_label, CalFunction, CalibratorLiveState,
    Fluke5790ALiveState, Meter3458ALiveState, FLUKE_5790A_RANGE_LABELS, HP3458A_ACI_RANGES_A,
    HP3458A_ACV_RANGES_V,
};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{GridInput, GridMark, HLine, Legend, Line, LineStyle, MarkerShape, Points};

fn format_freq_axis_hz(f_hz: f64) -> String {
    if f_hz >= 1.0e6 {
        let m = f_hz / 1.0e6;
        if (m - m.round()).abs() < 1e-3 {
            format!("{:.0} MHz", m.round())
        } else {
            format!("{m:.2} MHz")
        }
    } else if f_hz >= 1.0e3 {
        let k = f_hz / 1.0e3;
        if (k - k.round()).abs() < 1e-3 {
            format!("{:.0} kHz", k.round())
        } else {
            format!("{k:.2} kHz")
        }
    } else if (f_hz - f_hz.round()).abs() < 1e-2 {
        format!("{:.0} Hz", f_hz.round())
    } else {
        format!("{f_hz:.1} Hz")
    }
}

fn log10_freq_grid_spacer(input: GridInput) -> Vec<GridMark> {
    let (lo, hi) = input.bounds;
    let d_start = lo.floor() as i32 - 1;
    let d_end = hi.ceil() as i32 + 1;
    let mut marks = Vec::new();
    if (d_end - d_start) > 24 {
        return marks;
    }
    for dec in d_start..=d_end {
        let base = 10.0_f64.powi(dec);
        for mult in 1..=9 {
            let f_hz = base * (mult as f64);
            if f_hz < 1.0 {
                continue;
            }
            let x = f_hz.log10();
            if x < lo - 0.02 || x > hi + 0.02 {
                continue;
            }
            let step_size = match mult {
                1 => 1.0,
                2 | 5 => 0.5,
                _ => 0.15,
            };
            marks.push(GridMark {
                value: x,
                step_size,
            });
        }
    }
    marks
}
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

fn ac_cal_range_choices(func: &str, is_datron: bool) -> &'static [(&'static str, &'static str)] {
    match (is_datron, func) {
        (false, "ACI") => &[
            ("AUTO", "Auto Range"),
            ("AC220UA", "220 µA (AC220UA)"),
            ("AC2.2MA", "2.2 mA (AC2.2MA)"),
            ("AC22MA", "22 mA (AC22MA)"),
            ("AC220MA", "220 mA (AC220MA)"),
            ("AC2.2A", "2.2 A (AC2.2A)"),
        ],
        (false, _) => &[
            ("AUTO", "Auto Range"),
            ("AC2.2MV", "2.2 mV (AC2.2MV)"),
            ("AC22MV", "22 mV (AC22MV)"),
            ("AC220MV", "220 mV (AC220MV)"),
            ("AC2.2V", "2.2 V (AC2.2V)"),
            ("AC22V", "22 V (AC22V)"),
            ("AC220V", "220 V (AC220V)"),
            ("AC1100V", "1100 V (AC1100V)"),
        ],
        (true, "ACI") => &[
            ("AUTO", "Auto Range"),
            ("R1", "100 µA (R1)"),
            ("R2", "1 mA (R2)"),
            ("R3", "10 mA (R3)"),
            ("R4", "100 mA (R4)"),
            ("R5", "1 A (R5)"),
        ],
        (true, _) => &[
            ("AUTO", "Auto Range"),
            ("R3", "10 mV (R3)"),
            ("R4", "100 mV (R4)"),
            ("R5", "1 V (R5)"),
            ("R6", "10 V (R6)"),
            ("R7", "100 V (R7)"),
            ("R8", "1000 V (R8)"),
        ],
    }
}

fn heat_color_for_error(abs_ppm: f64, spec_ppm: Option<f64>, pal: &Palette) -> Color32 {
    let ratio = match spec_ppm.filter(|&s| s.is_finite() && s > 0.0) {
        Some(sp) => abs_ppm / sp,
        None => abs_ppm / 250.0,
    };
    if ratio <= 0.35 {
        pal.good
    } else if ratio <= 0.70 {
        pal.cyan
    } else if ratio <= 1.00 {
        pal.weak
    } else {
        pal.bad
    }
}

#[derive(Debug, Clone)]
pub struct AcFlatnessPanel {
    pub sweep: AcFlatnessSweepConfig,
    pub records: Vec<AcFlatnessPointRecord>,
    pub running: bool,
    /// `0` = 2D Freq×Amp Color Scatter, `1` = Deviation (ppm/%) vs Freq,
    /// `2` = Flatness vs Ref Freq (Δppm), `3` = Gain Deviation (mdB).
    pub plot_mode: usize,
    pub force_pct_units: bool,
    pub show_error_bars: bool,
    pub reset_bounds_nonce: u64,
    pub selected_record_idx: Option<usize>,
    pub status_banner: Option<(bool, String, Option<PathBuf>)>,
    pub last_table_panel_rect: Option<egui::Rect>,
}

impl Default for AcFlatnessPanel {
    fn default() -> Self {
        Self {
            sweep: AcFlatnessSweepConfig::default(),
            records: Vec::new(),
            running: false,
            plot_mode: 1,
            force_pct_units: false,
            show_error_bars: true,
            reset_bounds_nonce: 0,
            selected_record_idx: None,
            status_banner: None,
            last_table_panel_rect: None,
        }
    }
}

impl AcFlatnessPanel {
    pub fn on_point_completed(&mut self, record: AcFlatnessPointRecord) {
        self.records.push(record);
        recompute_ac_flatness_relative_metrics(&mut self.records, self.sweep.ref_freq_hz);
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    pub fn on_sweep_completed(&mut self, mut records: Vec<AcFlatnessPointRecord>, aborted: bool) {
        recompute_ac_flatness_relative_metrics(&mut records, self.sweep.ref_freq_hz);
        self.records = records;
        self.running = false;
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
        self.status_banner = Some((
            !aborted,
            if aborted {
                format!(
                    "AC Flatness sweep aborted ({} points captured).",
                    self.records.len()
                )
            } else {
                format!(
                    "AC Flatness sweep completed ({} points).",
                    self.records.len()
                )
            },
            None,
        ));
    }

    fn apply_function_defaults(&mut self, func: &str) {
        self.sweep.function = func.to_string();
        self.sweep.range_token = "AUTO".to_string();
        self.sweep.range_lock = false;
        self.sweep.dmm_range_override = None;
        if func == "ACI" {
            self.sweep.unit = "A".to_string();
            self.sweep.amp_start = 0.01;
            self.sweep.amp_stop = 0.1;
            self.sweep.amp_step = 0.045;
            self.sweep.freq_start_hz = 100.0;
            self.sweep.freq_stop_hz = 5_000.0;
            self.sweep.freq_step_hz = 1_000.0;
            self.sweep.ref_freq_hz = 1_000.0;
        } else {
            self.sweep.unit = "V".to_string();
            self.sweep.amp_start = 1.0;
            self.sweep.amp_stop = 10.0;
            self.sweep.amp_step = 3.0;
            self.sweep.freq_start_hz = 100.0;
            self.sweep.freq_stop_hz = 10_000.0;
            self.sweep.freq_step_hz = 1_000.0;
            self.sweep.ref_freq_hz = 1_000.0;
        }
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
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
        meter_5790a_state: Option<&Fluke5790ALiveState>,
        is_busy: bool,
        campaign_paused: bool,
    ) {
        let is_datron = config.calibrator_family.is_datron();

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new("DUT 2D AC Flatness Sweep (Amplitude × Frequency)")
                    .size(21.0)
                    .strong(),
            );
            let amps = self.sweep.generate_amplitudes();
            let freqs = self.sweep.planned_frequencies_hz();
            draw_pill(
                ui,
                &format!(
                    "{} amp × {} freq = {} total pts",
                    amps.len(),
                    freqs.len(),
                    amps.len() * freqs.len()
                ),
                Color32::WHITE,
                pal.accent,
            );
        });
        ui.add_space(4.0);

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
                        draw_pill(ui, "AC FLATNESS", Color32::WHITE, border);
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

        // 1. Parameter & Action Control Card
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Function:").strong());
                for f in ["ACV", "ACI"] {
                    let active = self.sweep.function.eq_ignore_ascii_case(f);
                    if ui.selectable_label(active, f).clicked() && !active {
                        self.apply_function_defaults(f);
                    }
                }
                ui.separator();

                ui.label(RichText::new("Reference Meter:").strong());
                for rm in LinearityRefMeter::ALL {
                    let active = self.sweep.ref_meter == rm;
                    if ui.selectable_label(active, rm.label()).clicked() && !active {
                        self.sweep.ref_meter = rm;
                        self.sweep.dmm_range_override = None;
                    }
                }
                ui.separator();

                ui.label("Meter Range:");
                let cal_fn = if self.sweep.function == "ACI" {
                    CalFunction::AcCurrent
                } else {
                    CalFunction::AcVolts
                };
                let sel_mtr_rng = match (self.sweep.ref_meter, self.sweep.dmm_range_override) {
                    (_, None) => "Auto".to_string(),
                    (LinearityRefMeter::Fluke5790A, Some(v)) => format_5790a_range_label(v),
                    (LinearityRefMeter::Hp3458A, Some(v)) => format_3458a_range_label(cal_fn, v),
                };
                egui::ComboBox::from_id_salt("ac_flat_mtr_range")
                    .selected_text(sel_mtr_rng)
                    .width(105.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.sweep.dmm_range_override, None, "Auto");
                        match self.sweep.ref_meter {
                            LinearityRefMeter::Fluke5790A => {
                                for &(rv, rlbl) in FLUKE_5790A_RANGE_LABELS {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Hp3458A => {
                                let tbl = if self.sweep.function == "ACI" {
                                    HP3458A_ACI_RANGES_A
                                } else {
                                    HP3458A_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                        }
                    });

                if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                    ui.separator();
                    egui::ComboBox::from_id_salt("ac_flat_5790a_in")
                        .selected_text(self.sweep.meter_5790a_input.label())
                        .width(90.0)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut self.sweep.meter_5790a_input,
                                Meter5790AInputChoice::Input1,
                                "INPUT 1",
                            );
                            ui.selectable_value(
                                &mut self.sweep.meter_5790a_input,
                                Meter5790AInputChoice::Input2,
                                "INPUT 2",
                            );
                        });
                    ui.checkbox(&mut self.sweep.meter_5790a_ext_guard, "Guard");
                    ui.checkbox(&mut self.sweep.meter_5790a_hires, "HIRES");
                } else {
                    ui.separator();
                    ui.label("Pre-ACAL:");
                    egui::ComboBox::from_id_salt("ac_flat_pre_acal")
                        .selected_text(self.sweep.pre_acal.label())
                        .width(92.0)
                        .show_ui(ui, |ui| {
                            for m in LinearityPreAcal::ALL {
                                ui.selectable_value(&mut self.sweep.pre_acal, m, m.label());
                            }
                        });
                }

                ui.separator();
                ui.label("Calibrator Range:");
                let choices = ac_cal_range_choices(&self.sweep.function, is_datron);
                let cur_cal_lbl = choices
                    .iter()
                    .find(|(tok, _)| *tok == self.sweep.range_token)
                    .map(|(_, lbl)| (*lbl).to_string())
                    .unwrap_or_else(|| self.sweep.range_token.clone());
                egui::ComboBox::from_id_salt("ac_flat_cal_range")
                    .selected_text(cur_cal_lbl)
                    .width(155.0)
                    .show_ui(ui, |ui| {
                        for &(tok, lbl) in choices {
                            if ui
                                .selectable_label(self.sweep.range_token == tok, lbl)
                                .clicked()
                            {
                                self.sweep.range_token = tok.to_string();
                                self.sweep.range_lock = tok != "AUTO";
                            }
                        }
                    });
            });

            ui.add_space(4.0);
            let max_amp = if self.sweep.function == "ACI" {
                2.2
            } else if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                1000.0
            } else {
                700.0
            };
            let u_sym = self.sweep.unit.clone();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Amplitude:").strong());
                ui.label("Start A:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.amp_start)
                        .speed(0.05)
                        .range(1e-5..=max_amp)
                        .max_decimals(5)
                        .suffix(format!(" {u_sym}")),
                );
                ui.label("Stop B:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.amp_stop)
                        .speed(0.05)
                        .range(1e-5..=max_amp)
                        .max_decimals(5)
                        .suffix(format!(" {u_sym}")),
                );
                ui.label("Step X:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.amp_step)
                        .speed(0.05)
                        .range(1e-5..=max_amp)
                        .max_decimals(5)
                        .suffix(format!(" {u_sym}")),
                );

                ui.separator();
                ui.label(RichText::new("Frequency Scale:").strong());
                for sc in AcFlatnessFreqScale::ALL {
                    if ui
                        .selectable_value(&mut self.sweep.freq_scale, sc, sc.label())
                        .changed()
                    {
                        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                    }
                }
                ui.label("Start C:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.freq_start_hz)
                        .speed(10.0)
                        .range(10.0..=1_200_000.0)
                        .max_decimals(1)
                        .suffix(" Hz"),
                );
                ui.label("Stop D:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.freq_stop_hz)
                        .speed(50.0)
                        .range(10.0..=1_200_000.0)
                        .max_decimals(1)
                        .suffix(" Hz"),
                );
                if self.sweep.freq_scale == AcFlatnessFreqScale::Logarithmic {
                    ui.label("Log Points:");
                    ui.add(
                        egui::DragValue::new(&mut self.sweep.freq_log_points)
                            .speed(1.0)
                            .range(2..=200)
                            .suffix(" pts"),
                    );
                } else {
                    ui.label("Step Y:");
                    ui.add(
                        egui::DragValue::new(&mut self.sweep.freq_step_hz)
                            .speed(25.0)
                            .range(1.0..=1_000_000.0)
                            .max_decimals(1)
                            .suffix(" Hz"),
                    );
                }
                ui.label("Ref Freq:");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.ref_freq_hz)
                            .speed(10.0)
                            .range(10.0..=1_000_000.0)
                            .max_decimals(1)
                            .suffix(" Hz"),
                    )
                    .changed()
                {
                    recompute_ac_flatness_relative_metrics(
                        &mut self.records,
                        self.sweep.ref_freq_hz,
                    );
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Soak:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.soak_secs)
                        .speed(0.5)
                        .range(0.0..=600.0)
                        .fixed_decimals(1)
                        .suffix(" s"),
                );
                ui.label("Samples:");
                let s_resp = ui.add(
                    egui::DragValue::new(&mut self.sweep.samples_per_step).range(1..=100_000),
                );
                let max_rej = self.sweep.samples_per_step.saturating_sub(1);
                if !s_resp.has_focus() && self.sweep.reject_first_samples > max_rej {
                    self.sweep.reject_first_samples = max_rej;
                }
                ui.label("Reject:");
                ui.add_enabled(
                    max_rej > 0,
                    egui::DragValue::new(&mut self.sweep.reject_first_samples).range(0..=max_rej),
                );
                ui.label("NPLC:");
                ui.add(
                    egui::DragValue::new(&mut self.sweep.nplc)
                        .speed(0.5)
                        .range(0.01..=1000.0)
                        .fixed_decimals(2),
                );

                ui.separator();
                let start_btn = egui::Button::new(
                    RichText::new("Start AC Flatness Sweep")
                        .size(14.0)
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(pal.good)
                .min_size(egui::vec2(215.0, 40.0));
                if ui
                    .add_enabled(!is_busy && !self.running, start_btn)
                    .clicked()
                {
                    self.records.clear();
                    self.selected_record_idx = None;
                    self.running = true;
                    let _ = channels.cmd_tx.send(EngineCommand::StartAcFlatnessSweep {
                        config: config.clone(),
                        sweep: self.sweep.clone(),
                    });
                }

                let can_pause = is_busy || self.running || campaign_paused;
                let pause_lbl = if campaign_paused {
                    "▶ Resume"
                } else {
                    "⏸ Pause"
                };
                let pause_fill = if campaign_paused {
                    pal.weak
                } else if can_pause {
                    Color32::from_rgb(180, 83, 9)
                } else {
                    pal.card_alt_bg
                };
                let pause_fg = if can_pause {
                    Color32::WHITE
                } else {
                    pal.text_muted
                };
                let pause_btn = egui::Button::new(
                    RichText::new(pause_lbl)
                        .size(14.0)
                        .strong()
                        .color(pause_fg),
                )
                .fill(pause_fill)
                .min_size(egui::vec2(148.0, 40.0));
                if ui
                    .add_enabled(can_pause, pause_btn)
                    .on_hover_text(
                        "Finishes the current (Amplitude, Frequency) point cleanly and pauses until Resume is clicked",
                    )
                    .clicked()
                {
                    channels.set_paused(!campaign_paused);
                }

                let is_sweep_running = is_busy || self.running || campaign_paused;
                let stby_btn = egui::Button::new(
                    RichText::new("Stop & Standby")
                        .size(14.0)
                        .strong()
                        .color(if is_sweep_running {
                            Color32::WHITE
                        } else {
                            pal.text_muted
                        }),
                )
                .fill(if is_sweep_running {
                    pal.hv_danger
                } else {
                    pal.card_alt_bg
                })
                .min_size(egui::vec2(160.0, 40.0));
                if ui
                    .add_enabled(is_sweep_running, stby_btn)
                    .on_hover_text("Aborts the active AC flatness sweep and places the calibrator in Standby")
                    .clicked()
                {
                    self.running = false;
                    channels.trigger_emergency_standby();
                }

                if ui
                    .add_enabled(
                        !self.records.is_empty(),
                        egui::Button::new("Export CSV").min_size(egui::vec2(96.0, 38.0)),
                    )
                    .clicked()
                {
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let path = config.output_dir.join(format!(
                        "ac_flatness_{}_{}_{ts}.csv",
                        self.sweep.function, self.sweep.range_token
                    ));
                    match export_ac_flatness_records(&self.records, &path, false) {
                        Ok(()) => {
                            self.status_banner = Some((
                                true,
                                format!("Exported AC Flatness CSV -> {}", path.display()),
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
                    .add_enabled(
                        !self.records.is_empty(),
                        egui::Button::new("Export DSV").min_size(egui::vec2(96.0, 38.0)),
                    )
                    .clicked()
                {
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let path = config.output_dir.join(format!(
                        "ac_flatness_{}_{}_{ts}.dsv",
                        self.sweep.function, self.sweep.range_token
                    ));
                    match export_ac_flatness_records(&self.records, &path, true) {
                        Ok(()) => {
                            self.status_banner = Some((
                                true,
                                format!("Exported semicolon DSV -> {}", path.display()),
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
                    .add_enabled(
                        !self.records.is_empty(),
                        egui::Button::new(
                            RichText::new("Save PDF Report")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.accent)
                        .min_size(egui::vec2(138.0, 38.0)),
                    )
                    .clicked()
                {
                    let ts = Utc::now().format("%Y%m%d_%H%M%S");
                    let path = config.output_dir.join(format!(
                        "ac_flatness_{}_{}_{ts}.pdf",
                        self.sweep.function, self.sweep.range_token
                    ));
                    let mut cal_id = calibrator_state
                        .map(|c| format!("{} SN {}", model_display_str(c.model), c.serial))
                        .unwrap_or_else(|| config.calibrator_family.label().to_string());
                    if !config.user_tags.calibrator.trim().is_empty() {
                        cal_id.push_str(&format!(" [{}]", config.user_tags.calibrator.trim()));
                    }
                    let mut mtr_id = match self.sweep.ref_meter {
                        LinearityRefMeter::Fluke5790A => meter_5790a_state
                            .map(|f| format!("Fluke 5790A SN {}", f.serial))
                            .unwrap_or_else(|| "Fluke 5790A".to_string()),
                        LinearityRefMeter::Hp3458A => meter_state
                            .map(|m| m.id_string.clone())
                            .unwrap_or_else(|| "HP 3458A".to_string()),
                    };
                    let mtr_tag = match self.sweep.ref_meter {
                        LinearityRefMeter::Fluke5790A => config.user_tags.meter_5790a.trim(),
                        LinearityRefMeter::Hp3458A => config.user_tags.meter_3458a.trim(),
                    };
                    if !mtr_tag.is_empty() {
                        mtr_id.push_str(&format!(" [{mtr_tag}]"));
                    }
                    match write_ac_flatness_pdf_report(
                        &self.sweep,
                        &self.records,
                        &cal_id,
                        &mtr_id,
                        &path,
                    ) {
                        Ok(p) => {
                            self.status_banner = Some((
                                true,
                                format!("Saved AC Flatness PDF report -> {}", p.display()),
                                Some(p),
                            ));
                        }
                        Err(e) => {
                            self.status_banner =
                                Some((false, format!("PDF export failed: {e}"), None));
                        }
                    }
                }
            });
        });

        ui.add_space(6.0);

        // 2 & 3. Full-Viewport Resizable Scatter Plot + Results Table Split
        let avail_total_h = ui.available_height().max(300.0);
        let default_chart_h = (avail_total_h * 0.60).clamp(220.0, 720.0);

        egui::TopBottomPanel::top("ac_flatness_full_viewport_chart_split")
            .resizable(true)
            .default_height(default_chart_h)
            .height_range(190.0..=(avail_total_h - 115.0).max(200.0))
            .frame(Frame::NONE.inner_margin(Margin {
                left: 0,
                right: 0,
                top: 0,
                bottom: 5,
            }))
            .show_inside(ui, |ui| {
                self.show_scatter_plot_card(ui, pal);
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
                self.show_results_table_card(ui, pal);
            });
    }

    fn show_scatter_plot_card(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("View:").strong());
                for (m_idx, m_lbl) in [
                    (0usize, "1. 2D Freq × Amp Color Scatter"),
                    (1, "2. Deviation (ppm / %) vs Freq"),
                    (2, "3. Flatness vs Ref Freq (Δppm)"),
                    (3, "4. Gain Deviation (mdB)"),
                ] {
                    if ui
                        .selectable_value(&mut self.plot_mode, m_idx, m_lbl)
                        .changed()
                    {
                        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                    }
                }
                if self.plot_mode == 1 {
                    ui.separator();
                    if ui.checkbox(&mut self.force_pct_units, "Use %").changed() {
                        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                    }
                }
                if self.plot_mode != 0 {
                    ui.separator();
                    if ui.checkbox(&mut self.show_error_bars, "±1σ Bars").changed() {
                        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                    }
                }
                if ui.small_button("Auto-Fit").clicked() {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                if self.plot_mode == 0 {
                    ui.separator();
                    draw_pill(ui, "≤35% Spec", Color32::WHITE, pal.good);
                    draw_pill(ui, "≤70% Spec", Color32::WHITE, pal.cyan);
                    draw_pill(ui, "≤100% Spec", Color32::WHITE, pal.weak);
                    draw_pill(ui, ">Spec", Color32::WHITE, pal.bad);
                }
            });
            ui.add_space(4.0);

            let max_abs_ppm = self
                .records
                .iter()
                .map(|r| r.error_ppm.abs())
                .fold(0.0_f64, f64::max);
            let use_pct = self.force_pct_units || max_abs_ppm > 500.0;

            let is_log_x = self.sweep.freq_scale == AcFlatnessFreqScale::Logarithmic;
            let x_coord = |f_hz: f64| -> f64 {
                if is_log_x {
                    f_hz.max(1.0).log10()
                } else {
                    f_hz
                }
            };
            let mut f_lo = self
                .sweep
                .freq_start_hz
                .min(self.sweep.freq_stop_hz)
                .max(1.0);
            let mut f_hi = self
                .sweep
                .freq_start_hz
                .max(self.sweep.freq_stop_hz)
                .max(f_lo + 10.0);
            for r in &self.records {
                f_lo = f_lo.min(r.programmed_freq_hz.max(1.0));
                f_hi = f_hi.max(r.programmed_freq_hz.max(1.0));
            }
            let x_bounds = if is_log_x {
                let lx_lo = f_lo.log10();
                let lx_hi = f_hi.log10().max(lx_lo + 0.1);
                let lx_pad = ((lx_hi - lx_lo).abs() * 0.06).max(0.05);
                (lx_lo - lx_pad, lx_hi + lx_pad)
            } else {
                let f_pad = ((f_hi - f_lo).abs() * 0.05).max(10.0);
                ((f_lo - f_pad).max(0.0), f_hi + f_pad)
            };

            let trace_palette = [
                Color32::from_rgb(56, 189, 248),
                Color32::from_rgb(52, 211, 153),
                Color32::from_rgb(251, 191, 36),
                Color32::from_rgb(167, 139, 250),
                Color32::from_rgb(251, 113, 133),
                Color32::from_rgb(45, 212, 191),
                Color32::from_rgb(163, 230, 53),
                Color32::from_rgb(244, 114, 182),
            ];

            let y_lbl = match self.plot_mode {
                0 => format!("Programmed Amplitude ({})", self.sweep.unit),
                1 => {
                    if use_pct {
                        "Deviation (%)".to_string()
                    } else {
                        "Deviation (ppm)".to_string()
                    }
                }
                2 => format!(
                    "AC Flatness vs {:.0} Hz Ref (Δppm)",
                    self.sweep.ref_freq_hz
                ),
                _ => "Logarithmic Gain Deviation (mdB, 0.001 dB)".to_string(),
            };

            let y_val_of = |r: &AcFlatnessPointRecord| -> f64 {
                match self.plot_mode {
                    0 => r.programmed_amplitude,
                    1 => {
                        if use_pct {
                            r.error_pct
                        } else {
                            r.error_ppm
                        }
                    }
                    2 => r.flatness_vs_ref_ppm.unwrap_or(0.0),
                    _ => r.error_db * 1_000.0,
                }
            };

            let mut y_lo = f64::INFINITY;
            let mut y_hi = f64::NEG_INFINITY;
            for r in &self.records {
                let y = y_val_of(r);
                let sig = if self.plot_mode == 0 || !self.show_error_bars {
                    0.0
                } else if self.plot_mode == 1 && use_pct {
                    r.stdev_ppm / 10_000.0
                } else if self.plot_mode == 3 {
                    // 1 ppm ~= 0.008686 mdB
                    r.stdev_ppm * 0.008_685_89
                } else {
                    r.stdev_ppm
                };
                y_lo = y_lo.min(y - sig);
                y_hi = y_hi.max(y + sig);
            }
            if !y_lo.is_finite() || !y_hi.is_finite() {
                if self.plot_mode == 0 {
                    y_lo = self.sweep.amp_start.min(self.sweep.amp_stop);
                    y_hi = self.sweep.amp_start.max(self.sweep.amp_stop);
                } else {
                    y_lo = -20.0;
                    y_hi = 20.0;
                }
            }
            let y_pad = ((y_hi - y_lo).abs() * 0.12).max(if self.plot_mode == 0 {
                0.05
            } else if use_pct && self.plot_mode == 1 {
                0.005
            } else {
                1.0
            });
            let y_bounds = (y_lo - y_pad, y_hi + y_pad);

            let nonce = self.reset_bounds_nonce
                ^ ((self.plot_mode as u64) << 16)
                ^ ((use_pct as u64) << 20)
                ^ ((self.show_error_bars as u64) << 21)
                ^ ((is_log_x as u64) << 22);

            let plot_h = (ui.available_height() - 4.0).max(145.0);
            let records_for_hover = self.records.clone();
            let mode_for_hover = self.plot_mode;

            crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                let x_axis_title = if is_log_x {
                    "Programmed Frequency (Log10 Scale: Hz / kHz / MHz)"
                } else {
                    "Programmed Frequency (Hz)"
                };
                let mut plot = crate::theme::interactive_plot("ac_flatness_xy_plot", nonce)
                    .height(plot_h)
                    .grid_spacing(14.0..=30.0)
                    .y_grid_spacer(crate::panels::plots::spec_aware_y_grid_spacer(None))
                    .y_axis_formatter(crate::panels::plots::spec_aware_y_axis_formatter(None))
                    .y_axis_min_width(54.0)
                    .x_axis_label(x_axis_title)
                    .y_axis_label(y_lbl);
                if is_log_x {
                    plot = plot
                        .x_grid_spacer(log10_freq_grid_spacer)
                        .x_axis_formatter(|mark, _range| {
                            if mark.step_size < 0.4 {
                                return String::new();
                            }
                            let f_hz = 10.0_f64.powf(mark.value);
                            format_freq_axis_hz(f_hz)
                        });
                } else {
                    plot = plot.x_axis_formatter(|mark, _range| {
                        format_freq_axis_hz(mark.value.max(0.0))
                    });
                }
                plot = plot.label_formatter(move |name, pt| {
                    let cursor_freq_hz = if is_log_x {
                        10.0_f64.powf(pt.x)
                    } else {
                        pt.x
                    };
                    let nearest = records_for_hover.iter().min_by(|a, b| {
                        let ay = match mode_for_hover {
                            0 => a.programmed_amplitude,
                            1 => {
                                if use_pct {
                                    a.error_pct
                                } else {
                                    a.error_ppm
                                }
                            }
                            2 => a.flatness_vs_ref_ppm.unwrap_or(0.0),
                            _ => a.error_db * 1_000.0,
                        };
                        let by = match mode_for_hover {
                            0 => b.programmed_amplitude,
                            1 => {
                                if use_pct {
                                    b.error_pct
                                } else {
                                    b.error_ppm
                                }
                            }
                            2 => b.flatness_vs_ref_ppm.unwrap_or(0.0),
                            _ => b.error_db * 1_000.0,
                        };
                        let (ax, bx, x_norm) = if is_log_x {
                            (
                                a.programmed_freq_hz.max(1.0).log10(),
                                b.programmed_freq_hz.max(1.0).log10(),
                                0.25,
                            )
                        } else {
                            (
                                a.programmed_freq_hz,
                                b.programmed_freq_hz,
                                pt.x.abs().max(1.0),
                            )
                        };
                        let da = ((ax - pt.x) / x_norm).powi(2)
                            + ((ay - pt.y) / pt.y.abs().max(1e-3)).powi(2);
                        let db = ((bx - pt.x) / x_norm).powi(2)
                            + ((by - pt.y) / pt.y.abs().max(1e-3)).powi(2);
                        da.total_cmp(&db)
                    });
                    if let Some(r) = nearest {
                        let dev_str = RangePointResult::format_rel_ppm_or_pct(
                            r.error_ppm,
                            true,
                            false,
                        );
                        let flat_str = r
                            .flatness_vs_ref_ppm
                            .map(|fl| RangePointResult::format_rel_ppm_or_pct(fl, true, false))
                            .unwrap_or_else(|| "—".to_string());
                        format!(
                            "{}{:.6} {} @ {} (cursor: {})\nMeas: {:.8} {}\nDev: {} ({:+.3} mdB)\nΔFlatness vs Ref: {}",
                            if name.is_empty() {
                                String::new()
                            } else {
                                format!("{name}\n")
                            },
                            r.programmed_amplitude,
                            r.unit,
                            format_freq_axis_hz(r.programmed_freq_hz),
                            format_freq_axis_hz(cursor_freq_hz),
                            r.measured_mean,
                            r.unit,
                            dev_str,
                            r.error_db * 1_000.0,
                            flat_str
                        )
                    } else {
                        format!(
                            "f = {}, y = {:+.4}",
                            format_freq_axis_hz(cursor_freq_hz),
                            pt.y
                        )
                    }
                });
                if self.plot_mode != 0 {
                    plot = plot.legend(
                        Legend::default()
                            .position(egui_plot::Corner::LeftTop)
                            .background_alpha(0.72),
                    );
                }

                plot.show(ui, |plot_ui| {
                    crate::theme::apply_plot_zoom_and_preset_bounds(
                        plot_ui,
                        "ac_flatness_xy_plot",
                        nonce,
                        x_bounds,
                        y_bounds,
                        Some(x_bounds),
                        Some(y_bounds),
                    );
                    if self.plot_mode != 0 {
                        plot_ui.hline(
                            HLine::new(0.0)
                                .color(pal.border_strong)
                                .style(LineStyle::Dashed { length: 5.0 }),
                        );
                    }

                    if self.plot_mode == 0 {
                        for r in &self.records {
                            let col =
                                heat_color_for_error(r.error_ppm.abs(), r.uut_spec_ppm, pal);
                            let rad = (5.0 + (r.error_ppm.abs().log10().max(0.0) as f32) * 1.4)
                                .clamp(5.0, 9.5);
                            plot_ui.points(
                                Points::new(vec![[
                                    x_coord(r.programmed_freq_hz),
                                    r.programmed_amplitude,
                                ]])
                                .color(col)
                                .radius(rad)
                                .shape(MarkerShape::Circle),
                            );
                        }
                    } else {
                        let b = plot_ui.plot_bounds();
                        let span_x = (b.max()[0] - b.min()[0])
                            .abs()
                            .max(if is_log_x { 0.05 } else { 10.0 });
                        let cap_dx =
                            (span_x / (plot_ui.response().rect.width().max(120.0) as f64)) * 3.0;

                        let mut by_amp: BTreeMap<usize, Vec<&AcFlatnessPointRecord>> =
                            BTreeMap::new();
                        for r in &self.records {
                            by_amp.entry(r.amp_index).or_default().push(r);
                        }
                        for (amp_idx, mut grp) in by_amp {
                            grp.sort_by(|a, b| {
                                a.programmed_freq_hz.total_cmp(&b.programmed_freq_hz)
                            });
                            let col = trace_palette[amp_idx % trace_palette.len()];
                            let bar_col = col.gamma_multiply(0.58);
                            let amp_lbl = grp
                                .first()
                                .map(|r| {
                                    format!(
                                        "{} {}",
                                        cal5700_instruments::units::format_trimmed_value(
                                            r.programmed_amplitude,
                                            5
                                        ),
                                        r.unit
                                    )
                                })
                                .unwrap_or_else(|| format!("Amp #{}", amp_idx + 1));

                            let series: Vec<[f64; 2]> = grp
                                .iter()
                                .map(|r| [x_coord(r.programmed_freq_hz), y_val_of(r)])
                                .collect();

                            if self.show_error_bars {
                                for r in &grp {
                                    let xv = x_coord(r.programmed_freq_hz);
                                    let yv = y_val_of(r);
                                    let sig = if self.plot_mode == 1 && use_pct {
                                        r.stdev_ppm / 10_000.0
                                    } else if self.plot_mode == 3 {
                                        r.stdev_ppm * 0.008_685_89
                                    } else {
                                        r.stdev_ppm
                                    };
                                    if sig > 0.0 {
                                        plot_ui.line(
                                            Line::new(vec![[xv, yv - sig], [xv, yv + sig]])
                                                .color(bar_col)
                                                .width(1.2_f32),
                                        );
                                        plot_ui.line(
                                            Line::new(vec![
                                                [xv - cap_dx, yv - sig],
                                                [xv + cap_dx, yv - sig],
                                            ])
                                            .color(bar_col)
                                            .width(1.2_f32),
                                        );
                                        plot_ui.line(
                                            Line::new(vec![
                                                [xv - cap_dx, yv + sig],
                                                [xv + cap_dx, yv + sig],
                                            ])
                                            .color(bar_col)
                                            .width(1.2_f32),
                                        );
                                    }
                                }
                            }

                            plot_ui.line(
                                Line::new(series.clone())
                                    .name(&amp_lbl)
                                    .color(col)
                                    .width(2.0_f32),
                            );
                            plot_ui.points(
                                Points::new(series)
                                    .name(format!("{amp_lbl} Pts"))
                                    .color(col)
                                    .radius(4.8_f32)
                                    .shape(MarkerShape::Diamond),
                            );
                        }
                    }
                });
            });
        });
    }

    fn show_results_table_card(&mut self, ui: &mut egui::Ui, pal: &Palette) {
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "AC Flatness Results ({} points) — Click any row to select • Right-click to copy",
                        self.records.len()
                    ))
                    .size(13.5)
                    .strong(),
                );
            });
            ui.add_space(4.0);

            if self.records.is_empty() {
                ui.label(
                    RichText::new(
                        "No 2D AC Flatness points recorded yet. Configure Amplitude & Frequency steps above and click 'Start AC Flatness Sweep'.",
                    )
                    .color(pal.text_muted),
                );
                return;
            }

            let tbl_h = (ui.available_height() - 4.0).max(80.0);
            let mut next_sel: Option<usize> = None;
            egui::ScrollArea::horizontal()
                .id_salt("ac_flatness_tbl_hscroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    TableBuilder::new(ui)
                        .id_salt("ac_flatness_records_tbl")
                        .striped(true)
                        .resizable(true)
                        .sense(egui::Sense::click())
                        .max_scroll_height(tbl_h)
                        .column(Column::initial(42.0))
                        .column(Column::initial(84.0))
                        .column(Column::initial(106.0))
                        .column(Column::initial(98.0))
                        .column(Column::initial(126.0))
                        .column(Column::initial(98.0))
                        .column(Column::initial(104.0))
                        .column(Column::initial(88.0))
                        .column(Column::initial(84.0))
                        .column(Column::remainder().at_least(170.0))
                        .header(22.0, |mut h| {
                            for c in [
                                "#",
                                "Cal Range",
                                "Amplitude",
                                "Freq (Hz)",
                                "Measured Mean",
                                "Deviation",
                                "ΔFlat vs Ref",
                                "Gain (mdB)",
                                "±1σ",
                                "Kept / THP",
                            ] {
                                h.col(|ui| {
                                    ui.label(RichText::new(c).size(12.0).strong());
                                });
                            }
                        })
                        .body(|body| {
                            body.rows(22.0, self.records.len(), |mut row| {
                                let idx = row.index();
                                let r = &self.records[idx];
                                let is_sel = self.selected_record_idx == Some(idx);
                                row.set_selected(is_sel);

                                let rng_str = if r.range_token == "AUTO" {
                                    "Auto".to_string()
                                } else {
                                    cal5700_instruments::units::human_calibrator_range_label(
                                        &r.range_token,
                                    )
                                };
                                let amp_str = format!(
                                    "{} {}",
                                    cal5700_instruments::units::format_trimmed_value(
                                        r.programmed_amplitude,
                                        6
                                    ),
                                    r.unit
                                );
                                let freq_str = crate::formatting::format_frequency(r.programmed_freq_hz);
                                let meas_str = format!("{:.8} {}", r.measured_mean, r.unit);
                                let dev_str = RangePointResult::format_rel_ppm_or_pct(
                                    r.error_ppm,
                                    true,
                                    false,
                                );
                                let flat_str = r
                                    .flatness_vs_ref_ppm
                                    .map(|fl| RangePointResult::format_rel_ppm_or_pct(fl, true, false))
                                    .unwrap_or_else(|| "—".to_string());
                                let mdb_str = format!("{:+.3} mdB", r.error_db * 1_000.0);
                                let sig_str = RangePointResult::format_rel_ppm_or_pct(
                                    r.stdev_ppm,
                                    false,
                                    false,
                                );
                                let env_str = match (r.env_temp_c, r.env_rh_pct) {
                                    (Some(t), Some(rh)) => {
                                        format!("n={} • {t:.2}°C • {rh:.1}%RH", r.kept_samples)
                                    }
                                    _ => format!("n={}", r.kept_samples),
                                };
                                let row_tsv = format!(
                                    "#{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
                                    r.point_index + 1,
                                    rng_str,
                                    amp_str,
                                    freq_str,
                                    meas_str,
                                    dev_str,
                                    flat_str,
                                    mdb_str,
                                    sig_str
                                );

                                row.col(|ui| {
                                    if ui
                                        .selectable_label(is_sel, format!("{}", r.point_index + 1))
                                        .clicked()
                                    {
                                        next_sel = Some(idx);
                                    }
                                });
                                for cell_txt in [
                                    &rng_str, &amp_str, &freq_str, &meas_str, &dev_str, &flat_str,
                                    &mdb_str, &sig_str, &env_str,
                                ] {
                                    row.col(|ui| {
                                        let resp = ui
                                            .add(
                                                egui::Label::new(
                                                    RichText::new(cell_txt).monospace(),
                                                )
                                                .sense(egui::Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                                        if resp.clicked() {
                                            next_sel = Some(idx);
                                        }
                                        let c_val = cell_txt.clone();
                                        let r_tsv = row_tsv.clone();
                                        resp.context_menu(|ui| {
                                            if ui.button("Select Row").clicked() {
                                                next_sel = Some(idx);
                                                ui.close_menu();
                                            }
                                            if ui.button("Copy Value").clicked() {
                                                ui.ctx().copy_text(c_val.clone());
                                                ui.close_menu();
                                            }
                                            if ui.button("Copy Row (TSV)").clicked() {
                                                ui.ctx().copy_text(r_tsv.clone());
                                                ui.close_menu();
                                            }
                                        });
                                    });
                                }
                                if row.response().clicked() {
                                    next_sel = Some(idx);
                                }
                            });
                        });
                });
            if let Some(s) = next_sel {
                self.selected_record_idx = Some(s);
            }
        });
    }
}
