//! Workspace 7: Dedicated 2D (`Amplitude × Frequency`) DUT AC Flatness Sweep (`#10`).
//! Supports Fluke 5790A AC Measurement Standard and HP 3458A Reference DMM, 4 selectable
//! XY scatter deviation modes (2D Freq×Amp Color Scatter, Deviation ppm/% vs Freq,
//! Flatness vs Ref Freq Δppm, and Logarithmic Gain Deviation mdB), copyable table cells,
//! and CSV / DSV / PDF report export.

use crate::theme::{card_frame, draw_pill, Palette};
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{
    GridInput, GridMark, HLine, Legend, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon,
};
use pandora_core::{
    export_ac_flatness_records, model_display_str,
    protocol::{AcFlatnessFreqScale, Meter5790AInputChoice},
    recompute_ac_flatness_relative_metrics, write_ac_flatness_pdf_report, AcFlatnessPointRecord,
    AcFlatnessSweepConfig, EngineChannels, EngineCommand, LinearityPreAcal, LinearityRefMeter,
    RangePointResult, RunConfiguration,
};
use pandora_datavisualization::{row_key, separate_repeated_keys, RecordKey, RowLink};
use pandora_instruments::{
    format_3458a_range_label, format_5790a_range_label, CalFunction, CalibratorLiveState,
    Fluke5790ALiveState, Meter3458ALiveState, FLUKE_5790A_RANGE_LABELS, HP3458A_ACI_RANGES_A,
    HP3458A_ACV_RANGES_V,
};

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

fn linear_freq_grid_spacer(input: GridInput) -> Vec<GridMark> {
    let (lo, hi) = input.bounds;
    let span = (hi - lo).abs();
    if !span.is_finite() || span <= 1e-9 {
        return Vec::new();
    }
    let raw_major = span / 6.0;
    let mag = 10.0_f64.powf(raw_major.log10().floor());
    let norm = raw_major / mag;
    let major = if norm <= 1.5 {
        mag
    } else if norm <= 3.5 {
        2.0 * mag
    } else if norm <= 7.5 {
        5.0 * mag
    } else {
        10.0 * mag
    };
    let minor = major / 5.0;
    let mut marks = Vec::new();
    let k_start = (lo / minor).floor() as i64 - 1;
    let k_end = (hi / minor).ceil() as i64 + 1;
    if (k_end - k_start) > 200 {
        return marks;
    }
    for k in k_start..=k_end {
        let v = (k as f64) * minor;
        if v < lo - minor * 0.1 || v > hi + minor * 0.1 || v < 0.0 {
            continue;
        }
        let is_major = k.rem_euclid(5) == 0;
        marks.push(GridMark {
            value: v,
            step_size: if is_major { major } else { minor },
        });
    }
    marks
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

#[cfg(test)]
const TEST_MARK_POSITIONS: &str = "ac_flatness_test_mark_positions";
#[cfg(test)]
const TEST_TABLE_SCROLL: &str = "ac_flatness_test_table_scroll";

/// Stable keys for the sweep rows: point number and capture time, never the row position.
pub fn flatness_row_keys(records: &[AcFlatnessPointRecord]) -> Vec<RecordKey> {
    separate_repeated_keys(
        records
            .iter()
            .map(|r| {
                row_key(
                    "ac_flatness",
                    r.point_index as u64,
                    r.completed_at.timestamp_micros(),
                )
            })
            .collect(),
    )
}

/// X coordinate of a record's mark: the programmed frequency, as log10 on a logarithmic axis.
pub fn flatness_mark_x(f_hz: f64, log_x: bool) -> f64 {
    if log_x {
        f_hz.max(1.0).log10()
    } else {
        f_hz
    }
}

/// Y coordinate of a record's mark in plot view `mode` (0 = amplitude, 1 = deviation,
/// 2 = flatness against the reference, 3 = gain in mdB).
pub fn flatness_mark_y(r: &AcFlatnessPointRecord, mode: usize, use_pct: bool) -> f64 {
    match mode {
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
}

/// `(row, [x, y])` for every record: exactly one mark per table row in every plot view.
pub fn flatness_marks(
    records: &[AcFlatnessPointRecord],
    mode: usize,
    use_pct: bool,
    log_x: bool,
) -> Vec<(usize, [f64; 2])> {
    records
        .iter()
        .enumerate()
        .map(|(i, r)| {
            (
                i,
                [
                    flatness_mark_x(r.programmed_freq_hz, log_x),
                    flatness_mark_y(r, mode, use_pct),
                ],
            )
        })
        .collect()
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
    /// Row selected by clicking a plot mark or a table row; follows live data when not pinned.
    pub link: RowLink,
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
            link: RowLink::default(),
            status_banner: None,
            last_table_panel_rect: None,
        }
    }
}

impl AcFlatnessPanel {
    /// Creates a preconfigured panel for the dedicated `DUT WBV Test` workspace
    /// (Option 03 Wideband ACV Flatness, `10 Hz .. 30 MHz`, using 5790A/5790B `WBND` input).
    pub fn new_wbv() -> Self {
        Self {
            sweep: AcFlatnessSweepConfig::default_wbv(),
            ..Self::default()
        }
    }

    /// Re-finds the selected row after `records` changed. A pinned row that is gone returns the
    /// selection to following live data.
    pub fn sync_link(&mut self) {
        self.link.sync(flatness_row_keys(&self.records));
    }

    /// Row currently selected (clicked in the plot or the table), if any.
    pub fn selected_record_idx(&self) -> Option<usize> {
        self.link.selected()
    }

    pub fn on_point_completed(&mut self, record: AcFlatnessPointRecord) {
        self.records.push(record);
        recompute_ac_flatness_relative_metrics(&mut self.records, self.sweep.ref_freq_hz);
        self.sync_link();
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    pub fn on_sweep_completed(&mut self, mut records: Vec<AcFlatnessPointRecord>, aborted: bool) {
        recompute_ac_flatness_relative_metrics(&mut records, self.sweep.ref_freq_hz);
        self.records = records;
        self.sync_link();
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
        let is_wbv = self.sweep.is_wideband();
        let id_pfx = if is_wbv { "wbv_flat" } else { "ac_flat" };
        if is_wbv {
            self.sweep.ref_meter = LinearityRefMeter::Fluke5790A;
            self.sweep.meter_5790a_input = Meter5790AInputChoice::Wbnd;
            self.sweep.unit = "V".to_string();
        }

        ui.horizontal_wrapped(|ui| {
            ui.label(
                RichText::new(if is_wbv {
                    "DUT WBV Test — Option 03 Wideband ACV Flatness (10 Hz .. 30 MHz)"
                } else {
                    "DUT 2D AC Flatness Sweep (Amplitude × Frequency)"
                })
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
            if is_wbv {
                let cal_opt_ok = if is_datron {
                    config.datron_opt_70_wideband
                } else {
                    calibrator_state.is_some()
                };
                let meter_opt_ok = meter_5790a_state.map_or(true, |s| s.has_wbnd);
                let opt_lbl = if is_datron {
                    "Requires Datron Opt 70 + 5790A/B Opt 03 WBND (<= 7 V RMS)"
                } else {
                    "Requires 57xx Opt 03 Wideband + 5790A/B Opt 03 WBND (<= 7 V RMS)"
                };
                draw_pill(
                    ui,
                    opt_lbl,
                    Color32::WHITE,
                    if cal_opt_ok && meter_opt_ok {
                        pal.good
                    } else {
                        pal.weak
                    },
                );
            }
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
                    egui::ComboBox::from_id_salt((id_pfx, "5790a_in"))
                        .selected_text(self.sweep.meter_5790a_input.label())
                        .width(112.0)
                        .show_ui(ui, |ui| {
                            if is_wbv {
                                ui.selectable_value(
                                    &mut self.sweep.meter_5790a_input,
                                    Meter5790AInputChoice::Wbnd,
                                    "WBND (Opt 03)",
                                );
                            } else {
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
                                ui.selectable_value(
                                    &mut self.sweep.meter_5790a_input,
                                    Meter5790AInputChoice::Wbnd,
                                    "WBND (Opt 03)",
                                );
                            }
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
                let flat_nplc_enabled = self.sweep.ref_meter == LinearityRefMeter::Hp3458A;
                ui.label(RichText::new("NPLC:").color(if flat_nplc_enabled {
                    pal.text_primary
                } else {
                    pal.text_muted
                }));
                ui.add_enabled(
                    flat_nplc_enabled,
                    egui::DragValue::new(&mut self.sweep.nplc)
                        .speed(0.5)
                        .range(0.01..=1000.0)
                        .fixed_decimals(2),
                )
                .on_disabled_hover_text(
                    "NPLC applies to HP 3458A only (not used by Fluke 5790A / 5790B)",
                );

                ui.separator();
                let start_btn = egui::Button::new(
                    RichText::new(if is_wbv {
                        "Start WBV Flatness Sweep"
                    } else {
                        "Start AC Flatness Sweep"
                    })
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
                    self.link.follow_live();
                    self.sync_link();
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
        self.sync_link();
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
            let x_coord = |f_hz: f64| -> f64 { flatness_mark_x(f_hz, is_log_x) };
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
                flatness_mark_y(r, self.plot_mode, use_pct)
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
            let pinned = self.link.selected();
            let marks = flatness_marks(&self.records, self.plot_mode, use_pct, is_log_x);
            let mut clicked: Option<usize> = None;
            let records_for_hover = self.records.clone();
            let mode_for_hover = self.plot_mode;

            crate::theme::with_subtle_plot_grid(ui, pal, |ui| {
                let x_axis_title = if is_log_x {
                    "Programmed Frequency (Log10 Scale: Hz / kHz / MHz)"
                } else {
                    "Programmed Frequency (Hz)"
                };
                let plot_id = if self.sweep.is_wideband() {
                    "wbv_flatness_xy_plot"
                } else {
                    "ac_flatness_xy_plot"
                };
                let mut plot = crate::theme::interactive_plot(plot_id, nonce)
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
                    plot = plot
                        .x_grid_spacer(linear_freq_grid_spacer)
                        .x_axis_formatter(|mark, range| {
                            let span = (range.end() - range.start()).abs().max(1.0);
                            if mark.step_size < span / 15.0 {
                                return String::new();
                            }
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
                        // Interpolated 2D color surface over (Freq x Amp) with measured points overlaid
                        if !self.records.is_empty() {
                            let mut sx_min = f64::INFINITY;
                            let mut sx_max = f64::NEG_INFINITY;
                            let mut sy_min = f64::INFINITY;
                            let mut sy_max = f64::NEG_INFINITY;
                            let mut z_max = 10.0_f64;
                            let mut spec_ref: Option<f64> = None;
                            let pts: Vec<(f64, f64, f64)> = self
                                .records
                                .iter()
                                .map(|r| {
                                    let x = x_coord(r.programmed_freq_hz);
                                    let y = r.programmed_amplitude;
                                    sx_min = sx_min.min(x);
                                    sx_max = sx_max.max(x);
                                    sy_min = sy_min.min(y);
                                    sy_max = sy_max.max(y);
                                    z_max = z_max.max(r.error_ppm.abs());
                                    if spec_ref.is_none() {
                                        spec_ref = r.uut_spec_ppm;
                                    }
                                    (x, y, r.error_ppm.abs())
                                })
                                .collect();
                            if (sx_max - sx_min).abs() < 1e-9 {
                                sx_min -= 0.1;
                                sx_max += 0.1;
                            }
                            if (sy_max - sy_min).abs() < 1e-9 {
                                sy_min = (sy_min * 0.9).max(0.0);
                                sy_max = sy_max * 1.1 + 1e-6;
                            }
                            let nx = 44usize;
                            let ny = 22usize;
                            let dx = (sx_max - sx_min) / (nx as f64);
                            let dy = (sy_max - sy_min) / (ny as f64);
                            let span_x = (sx_max - sx_min).max(1e-9);
                            let span_y = (sy_max - sy_min).max(1e-9);
                            for ix in 0..nx {
                                let x0 = sx_min + (ix as f64) * dx;
                                let x1 = x0 + dx;
                                let xc = 0.5 * (x0 + x1);
                                for iy in 0..ny {
                                    let y0 = sy_min + (iy as f64) * dy;
                                    let y1 = y0 + dy;
                                    let yc = 0.5 * (y0 + y1);
                                    let mut w_sum = 0.0_f64;
                                    let mut v_sum = 0.0_f64;
                                    for &(px, py, val) in &pts {
                                        let ux = (xc - px) / span_x;
                                        let uy = (yc - py) / span_y;
                                        let w = 1.0 / (ux * ux + uy * uy + 2.0e-4);
                                        w_sum += w;
                                        v_sum += w * val;
                                    }
                                    let interp_err = if w_sum > 0.0 { v_sum / w_sum } else { 0.0 };
                                    let base_col =
                                        heat_color_for_error(interp_err, spec_ref, pal);
                                    let fill = Color32::from_rgba_unmultiplied(
                                        base_col.r(),
                                        base_col.g(),
                                        base_col.b(),
                                        215,
                                    );
                                    plot_ui.polygon(
                                        Polygon::new(PlotPoints::from(vec![
                                            [x0, y0],
                                            [x1, y0],
                                            [x1, y1],
                                            [x0, y1],
                                        ]))
                                        .fill_color(fill)
                                        .stroke(Stroke::NONE),
                                    );
                                }
                            }
                            // Crisp markers for actual measured grid coordinates
                            let meas_pts: Vec<[f64; 2]> =
                                pts.iter().map(|&(x, y, _)| [x, y]).collect();
                            plot_ui.points(
                                Points::new(meas_pts)
                                    .color(if pal.is_dark {
                                        Color32::WHITE
                                    } else {
                                        Color32::from_rgb(20, 26, 36)
                                    })
                                    .radius(2.8_f32)
                                    .shape(MarkerShape::Diamond),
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
                                        pandora_instruments::units::format_trimmed_value(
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

                    #[cfg(test)]
                    {
                        let at: Vec<egui::Pos2> = marks
                            .iter()
                            .map(|&(_, p)| {
                                plot_ui.screen_from_plot(egui_plot::PlotPoint::new(p[0], p[1]))
                            })
                            .collect();
                        plot_ui
                            .ctx()
                            .data_mut(|d| d.insert_temp(egui::Id::new(TEST_MARK_POSITIONS), at));
                    }

                    // The selected row's mark is outlined in the accent colour.
                    if let Some(&(_, at)) = marks.iter().find(|m| Some(m.0) == pinned) {
                        plot_ui.points(
                            Points::new(vec![at])
                                .radius(7.5_f32)
                                .filled(false)
                                .color(pal.accent),
                        );
                    }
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
                });
            });
            if let Some(i) = clicked {
                self.link.select_from_plot(i);
            }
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
                if self.link.is_pinned()
                    && ui
                        .small_button("Follow live")
                        .on_hover_text("Release the selected row; new points no longer wait for a click")
                        .clicked()
                {
                    self.link.follow_live();
                }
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

            use crate::grid::Grid;

            let ids: Vec<u64> = self.records.iter().map(|r| egui::Id::new((r.point_index,r.completed_at)).value()).collect();
            let records = &self.records;
            let mut grid = Grid::new(
                ui,
                "ac_flatness_results_grid",
                &AC_FLATNESS_HEADERS,
                ids,
                |r, c| Self::build_cell(&records[r], c).0,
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

            let tbl_h = (ui.available_height() - 4.0).max(80.0);
            let mut table = TableBuilder::new(ui)
                .id_salt("ac_flatness_records_tbl")
                .striped(true)
                .resizable(true)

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
                .column(Column::remainder().at_least(170.0));

            if let Some(target) = grid.scroll_target() {
                table = table.scroll_to_row(target, None);
            }

            let out = table
                .header(22.0, |mut h| {
                    for (c, title) in AC_FLATNESS_HEADERS.iter().enumerate() {
                        let resp = grid.column(&mut h, true, |ui| {
                            ui.label(RichText::new(*title).size(12.0).strong());
                        });
                        grid.header(&resp, c);
                    }
                })
                .body(|body| {
                    body.rows(22.0, records.len(), |mut row| {
                        let r = row.index();
                        row.set_selected(grid.selected_row(r));
                        for c in 0..AC_FLATNESS_HEADERS.len() {
                            let resp = grid.column(&mut row, false, |ui| {
                                let (_, text) = Self::build_cell(&records[r], c);
                                ui.label(RichText::new(text).monospace());
                            });
                            grid.cell(&resp, r, c);
                        }
                    });
                });

            if let Some(s) = grid.finish(ui, out.inner_rect) {
                self.link.pin(s);
            }
        });
    }

    pub fn build_cell(r: &AcFlatnessPointRecord, col: usize) -> (crate::grid::Cell, String) {
        use crate::grid::Cell;
        match col {
            0 => {
                let s = (r.point_index + 1).to_string();
                (Cell::number(&s, (r.point_index + 1) as f64, ""), s)
            }
            1 => {
                let rng_str = if r.range_token == "AUTO" {
                    "Auto".to_string()
                } else {
                    pandora_instruments::units::human_calibrator_range_label(&r.range_token)
                };
                (Cell::text(&rng_str), rng_str)
            }
            2 => {
                let amp_str = format!(
                    "{} {}",
                    pandora_instruments::units::format_trimmed_value(r.programmed_amplitude, 6),
                    r.unit
                );
                (
                    Cell::number(&amp_str, r.programmed_amplitude, &r.unit),
                    amp_str,
                )
            }
            3 => {
                let freq_str = crate::formatting::format_frequency(r.programmed_freq_hz);
                (
                    Cell::number(&freq_str, r.programmed_freq_hz, "Hz"),
                    freq_str,
                )
            }
            4 => {
                let meas_str = format!("{:.8} {}", r.measured_mean, r.unit);
                (Cell::number(&meas_str, r.measured_mean, &r.unit), meas_str)
            }
            5 => {
                let dev_str = RangePointResult::format_rel_ppm_or_pct(r.error_ppm, true, false);
                (Cell::number(&dev_str, r.error_ppm, "ppm"), dev_str)
            }
            6 => {
                let flat_str = r
                    .flatness_vs_ref_ppm
                    .map(|fl| RangePointResult::format_rel_ppm_or_pct(fl, true, false))
                    .unwrap_or_else(|| "—".to_string());
                let cell = if let Some(fl) = r.flatness_vs_ref_ppm {
                    Cell::number(&flat_str, fl, "ppm")
                } else {
                    Cell::empty(&flat_str)
                };
                (cell, flat_str)
            }
            7 => {
                let mdb_val = r.error_db * 1_000.0;
                let mdb_str = format!("{:+.3} mdB", mdb_val);
                (Cell::number(&mdb_str, mdb_val, "mdB"), mdb_str)
            }
            8 => {
                let sig_str = RangePointResult::format_rel_ppm_or_pct(r.stdev_ppm, false, false);
                (Cell::number(&sig_str, r.stdev_ppm, "ppm"), sig_str)
            }
            9 => {
                let env_str = match (r.env_temp_c, r.env_rh_pct, r.env_pressure_hpa) {
                    (Some(t), Some(rh), Some(p)) => {
                        format!("n={} • {t:.2}°C • {rh:.1}%RH • {p:.1}hPa", r.kept_samples)
                    }
                    (Some(t), Some(rh), None) => {
                        format!("n={} • {t:.2}°C • {rh:.1}%RH", r.kept_samples)
                    }
                    (Some(t), None, _) => {
                        format!("n={} • Lab {t:.2}°C", r.kept_samples)
                    }
                    _ => format!("n={}", r.kept_samples),
                };
                let cell = Cell::compound(
                    &env_str,
                    vec![
                        ("Samples", Some(r.kept_samples as f64)),
                        ("Temp (°C)", r.env_temp_c),
                        ("RH (%)", r.env_rh_pct),
                        ("Pressure (hPa)", r.env_pressure_hpa),
                    ],
                );
                (cell, env_str)
            }
            _ => (Cell::empty(""), String::new()),
        }
    }
}

pub const AC_FLATNESS_HEADERS: [&str; 10] = [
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
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ac_flatness_cell_building_including_env() {
        let rec = AcFlatnessPointRecord {
            point_index: 0,
            amp_index: 0,
            freq_index: 0,
            range_token: "AC2.2V".into(),
            unit: "V".into(),
            programmed_amplitude: 1.0,
            programmed_freq_hz: 1000.0,
            function: "ACV".into(),
            measured_median: 0.999998,
            abs_error: -0.000002,
            measured_freq_hz: None,
            ref_uncert_ppm: None,
            pct_of_spec: None,
            meter_temp_c: None,
            measured_mean: 0.999998,
            stdev_ppm: 0.25,
            error_ppm: -2.0,
            error_pct: -0.0002,
            error_db: -0.00001737,
            flatness_vs_ref_ppm: Some(-0.5),
            uut_spec_ppm: Some(50.0),
            kept_samples: 10,
            discarded_samples: 0,
            env_temp_c: Some(23.45),
            env_rh_pct: Some(45.2),
            env_pressure_hpa: Some(1013.25),
            completed_at: Utc::now(),
            annotation: None,
        };

        // Check gutter / column 0
        let (_, c0_text) = AcFlatnessPanel::build_cell(&rec, 0);
        assert_eq!(c0_text, "1");

        // Check Cal Range
        let (_, c1_text) = AcFlatnessPanel::build_cell(&rec, 1);
        assert!(c1_text.contains("2.2 V"));

        // Check Freq
        let (_, c3_text) = AcFlatnessPanel::build_cell(&rec, 3);
        assert!(
            c3_text.contains("1.000 kHz") || c3_text.contains("1 kHz") || c3_text.contains("1000")
        );

        // Check env THP formatting includes pressure
        let (_, c9_text) = AcFlatnessPanel::build_cell(&rec, 9);
        assert!(
            c9_text.contains("1013.2hPa")
                || c9_text.contains("1013.25hPa")
                || c9_text.contains("1013")
        );
        assert!(c9_text.contains("23.45°C"));
        assert!(c9_text.contains("45.2%RH"));
    }

    fn rec(i: usize, freq_hz: f64, err_ppm: f64) -> AcFlatnessPointRecord {
        AcFlatnessPointRecord {
            point_index: i,
            amp_index: 0,
            freq_index: i,
            range_token: "AC2.2V".into(),
            unit: "V".into(),
            programmed_amplitude: 1.0,
            programmed_freq_hz: freq_hz,
            function: "ACV".into(),
            measured_median: 1.0,
            abs_error: 0.0,
            measured_freq_hz: None,
            ref_uncert_ppm: None,
            pct_of_spec: None,
            meter_temp_c: None,
            measured_mean: 1.0,
            stdev_ppm: 0.5,
            error_ppm: err_ppm,
            error_pct: err_ppm / 10_000.0,
            error_db: err_ppm * 8.7e-6,
            flatness_vs_ref_ppm: Some(err_ppm / 2.0),
            uut_spec_ppm: Some(50.0),
            kept_samples: 10,
            discarded_samples: 0,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            completed_at: chrono::DateTime::<Utc>::from_timestamp(1_700_000_000 + i as i64, 0)
                .unwrap(),
            annotation: None,
        }
    }

    fn panel_with(n: usize) -> AcFlatnessPanel {
        let mut p = AcFlatnessPanel::default();
        for i in 0..n {
            p.on_point_completed(rec(
                i,
                1_000.0 * 10f64.powi(i as i32 % 4),
                i as f64 * 3.0 - 4.0,
            ));
        }
        p
    }

    #[test]
    fn every_plot_view_has_one_mark_per_row() {
        let records: Vec<_> = (0..5)
            .map(|i| rec(i, 100.0 * (i + 1) as f64, i as f64))
            .collect();
        for mode in 0..4 {
            for log_x in [false, true] {
                let marks = flatness_marks(&records, mode, false, log_x);
                let rows: Vec<usize> = marks.iter().map(|m| m.0).collect();
                assert_eq!(rows, vec![0, 1, 2, 3, 4], "mode {mode}");
            }
        }
        let m = flatness_marks(&records, 1, false, false);
        assert_eq!(m[2].1, [300.0, 2.0]);
        let m = flatness_marks(&records, 1, true, true);
        assert!((m[2].1[0] - 300.0f64.log10()).abs() < 1e-12);
        assert!((m[2].1[1] - records[2].error_pct).abs() < 1e-12);
    }

    #[test]
    fn a_click_picks_the_nearest_mark_and_empty_plot_picks_nothing() {
        let records: Vec<_> = (0..3)
            .map(|i| rec(i, 1_000.0 * (i + 1) as f64, 0.0))
            .collect();
        let marks = flatness_marks(&records, 1, false, false);
        // 4000 Hz across 800 px: 5 Hz per px; y span 20 over 200 px.
        let pick = |x: f64, y: f64| {
            crate::linked_plot::nearest_mark_within(
                &marks,
                [x, y],
                [0.0, -10.0],
                [4_000.0, 10.0],
                [800.0, 200.0],
                crate::linked_plot::PICK_THRESHOLD_PX,
            )
        };
        assert_eq!(pick(2_050.0, 0.5), Some(1));
        assert_eq!(pick(3_000.0, 0.0), Some(2));
        assert_eq!(pick(1_500.0, 0.0), None);
        assert_eq!(pick(2_000.0, 8.0), None);
    }

    #[test]
    fn row_keys_follow_the_point_not_its_position() {
        let a = rec(0, 100.0, 1.0);
        let b = rec(1, 200.0, 2.0);
        let before = flatness_row_keys(&[a.clone(), b.clone()]);
        let after = flatness_row_keys(&[a.clone(), b.clone(), rec(2, 300.0, 3.0)]);
        assert_eq!(before[..], after[..2]);
        // The same point number from a later sweep is another row.
        let mut again = a.clone();
        again.completed_at += chrono::Duration::seconds(60);
        assert_ne!(flatness_row_keys(&[a])[0], flatness_row_keys(&[again])[0]);
        // Rows that collide completely are still distinct.
        let dup = flatness_row_keys(&[b.clone(), b]);
        assert_ne!(dup[0], dup[1]);
    }

    #[test]
    fn rows_arriving_while_pinned_do_not_move_the_selection() {
        let mut p = panel_with(3);
        assert_eq!(p.selected_record_idx(), None);
        assert!(p.link.select_from_plot(1));
        let key = p.link.pinned_key().cloned();
        p.on_point_completed(rec(3, 5_000.0, 1.0));
        p.on_point_completed(rec(4, 6_000.0, 1.0));
        assert_eq!(p.selected_record_idx(), Some(1));
        assert_eq!(p.link.pinned_key().cloned(), key);
        // A finished sweep that still holds the row keeps it, at its new position.
        let mut all = p.records.clone();
        all.insert(0, rec(9, 50.0, 0.0));
        p.on_sweep_completed(all, false);
        assert_eq!(p.selected_record_idx(), Some(2));
        // A new sweep without it returns to following; going back to live is explicit otherwise.
        p.on_sweep_completed(vec![rec(0, 1.0, 0.0)], false);
        assert_eq!(p.selected_record_idx(), None);
        assert!(!p.link.is_pinned());
    }

    fn run_panel<'a>(panel: &'a mut AcFlatnessPanel) -> impl FnMut(&egui::Context) + 'a {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let config = RunConfiguration::default();
        let pal = Palette::for_mode(crate::theme::ThemeMode::Dark);
        move |ctx: &egui::Context| {
            egui::CentralPanel::default().show(ctx, |ui| {
                panel.show(ui, &pal, &config, &channels, None, None, None, false, false);
            });
        }
    }

    fn settle(ctx: &egui::Context, run: &mut dyn FnMut(&egui::Context), t: &mut f64) {
        for _ in 0..3 {
            crate::linked_plot::sim::frame(ctx, vec![], egui::Modifiers::NONE, t, run);
        }
    }

    fn mark_positions(ctx: &egui::Context) -> Vec<egui::Pos2> {
        ctx.data(|d| d.get_temp::<Vec<egui::Pos2>>(egui::Id::new(TEST_MARK_POSITIONS)))
            .expect("the plot published its mark positions")
    }

    #[test]
    fn a_selecting_click_on_a_mark_pins_its_row_and_scrolls_the_table() {
        let mut panel = panel_with(4);
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut run = run_panel(&mut panel);
        settle(&ctx, &mut run, &mut t);
        let at = mark_positions(&ctx);
        assert_eq!(at.len(), 4);
        crate::linked_plot::sim::click(
            &ctx,
            at[2],
            egui::PointerButton::Primary,
            egui::Modifiers::NONE,
            &mut t,
            &mut run,
        );
        drop(run);
        assert_eq!(panel.selected_record_idx(), Some(2));
        assert_eq!(
            panel.link.pinned_key(),
            Some(&flatness_row_keys(&panel.records)[2])
        );
        assert_eq!(
            ctx.data(|d| d.get_temp::<usize>(egui::Id::new(TEST_TABLE_SCROLL))),
            Some(2)
        );
        // New rows arrive while pinned: the selection stays on the same point.
        panel.on_point_completed(rec(4, 7_000.0, 2.0));
        let mut run = run_panel(&mut panel);
        settle(&ctx, &mut run, &mut t);
        drop(run);
        assert_eq!(panel.selected_record_idx(), Some(2));
    }

    #[test]
    fn other_gestures_and_empty_plot_clicks_do_not_select() {
        let mut panel = panel_with(4);
        let ctx = egui::Context::default();
        let mut t = 0.0;
        let mut run = run_panel(&mut panel);
        settle(&ctx, &mut run, &mut t);
        let at = mark_positions(&ctx)[1];
        let ctrl = egui::Modifiers::CTRL;
        let shift = egui::Modifiers::SHIFT;
        let alt = egui::Modifiers::ALT;
        let gestures = [
            (egui::PointerButton::Primary, ctrl),
            (egui::PointerButton::Primary, shift),
            (egui::PointerButton::Primary, alt),
            (egui::PointerButton::Secondary, egui::Modifiers::NONE),
            (egui::PointerButton::Middle, egui::Modifiers::NONE),
        ];
        for (button, mods) in gestures {
            crate::linked_plot::sim::click(&ctx, at, button, mods, &mut t, &mut run);
        }
        // A plain click well away from every mark, inside the plot.
        let empty = egui::pos2(at.x + 400.0, at.y + 60.0);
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
    fn panel_renders_with_a_pinned_row_and_with_none() {
        for mode in 0..4 {
            for log in [false, true] {
                let mut panel = panel_with(5);
                panel.plot_mode = mode;
                if log {
                    panel.sweep.freq_scale = AcFlatnessFreqScale::Logarithmic;
                }
                let ctx = egui::Context::default();
                let mut t = 0.0;
                let mut run = run_panel(&mut panel);
                settle(&ctx, &mut run, &mut t);
                drop(run);
                assert_eq!(panel.selected_record_idx(), None);
                panel.link.select_from_plot(3);
                let mut run = run_panel(&mut panel);
                settle(&ctx, &mut run, &mut t);
                drop(run);
                assert_eq!(
                    panel.selected_record_idx(),
                    Some(3),
                    "mode {mode} log {log}"
                );
                panel.link.follow_live();
                let mut run = run_panel(&mut panel);
                settle(&ctx, &mut run, &mut t);
                drop(run);
                assert_eq!(panel.selected_record_idx(), None);
            }
        }
    }
}
