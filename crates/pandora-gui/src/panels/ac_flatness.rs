//! Workspace 7: Dedicated 2D (`Amplitude × Frequency`) DUT AC Flatness Sweep (`#10`).
//! Supports Fluke 5790A AC Measurement Standard and HP 3458A Reference DMM, 4 selectable
//! XY scatter deviation modes (2D Freq×Amp Color Scatter, Deviation ppm/% vs Freq,
//! Flatness vs Ref Freq Δppm, and Logarithmic Gain Deviation mdB), copyable table cells,
//! and CSV / DSV / PDF report export.

use crate::theme::{card_frame, draw_pill, Palette};
#[cfg(test)]
use chrono::Utc;
use eframe::egui::{self, Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use egui_extras::{Column, TableBuilder};
use egui_plot::{
    GridInput, GridMark, HLine, Line, LineStyle, MarkerShape, PlotPoints, Points, Polygon,
};
use pandora_core::{
    export_ac_flatness_records, flatness_diverging_rgb_u8, flatness_ppm_to_ramp_u,
    flatness_ramp_u_to_ppm, flatness_symmetric_bound_ppm, model_display_str,
    protocol::{AcFlatnessColorScale, AcFlatnessFreqScale, Meter5790AInputChoice},
    recompute_ac_flatness_relative_metrics, AcFlatnessPointRecord, AcFlatnessSweepConfig,
    EngineChannels, EngineCommand, LinearityPreAcal, LinearityRefMeter, RangePointResult,
    RunConfiguration,
};
use pandora_datavisualization::{row_key, separate_repeated_keys, RecordKey, RowLink};
use pandora_instruments::{
    format_3458a_range_label, format_5790a_range_label, CalFunction, CalibratorLiveState,
    Fluke5790ALiveState, Meter3458ALiveState, FLUKE_5790A_RANGE_LABELS, HP3458A_ACI_RANGES_A,
    HP3458A_ACV_RANGES_V,
};
use pandora_reporting::write_ac_flatness_pdf_report;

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
    crate::app::Cal5700App::open_file_with_os_default(path);
}

fn ac_cal_range_choices(func: &str, is_datron: bool) -> &'static [(&'static str, &'static str)] {
    match (is_datron, func) {
        (false, "WBV") => &[
            ("AUTO", "Auto Range (Wideband)"),
            ("WB1.1MV", "1.1 mV Wideband (WB1.1MV)"),
            ("WB3.3MV", "3.3 mV Wideband (WB3.3MV)"),
            ("WB11MV", "11 mV Wideband (WB11MV)"),
            ("WB33MV", "33 mV Wideband (WB33MV)"),
            ("WB110MV", "110 mV Wideband (WB110MV)"),
            ("WB330MV", "330 mV Wideband (WB330MV)"),
            ("WB1.1V", "1.1 V Wideband (WB1.1V)"),
            ("WB3.5V", "3.5 V Wideband (WB3.5V)"),
        ],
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
        (true, "WBV") => &[
            ("AUTO", "Auto Range (Opt 70 Wideband)"),
            ("R3", "10 mV Wideband (R3)"),
            ("R4", "100 mV Wideband (R4)"),
            ("R5", "1 V Wideband (R5)"),
            ("R6", "10 V Wideband (R6)"),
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
            ("R2", "1 mV (R2)"),
            ("R3", "10 mV (R3)"),
            ("R4", "100 mV (R4)"),
            ("R5", "1 V (R5)"),
            ("R6", "10 V (R6)"),
            ("R7", "100 V (R7)"),
            ("R8", "1000 V (R8)"),
        ],
    }
}

fn flatness_ramp_color32(
    val_ppm: f64,
    sym_max_ppm: f64,
    scale: AcFlatnessColorScale,
    alpha: u8,
) -> Color32 {
    let u = flatness_ppm_to_ramp_u(val_ppm, sym_max_ppm, scale);
    let [r, g, b] = flatness_diverging_rgb_u8(u);
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

/// Validates frequency sweep bounds against the active calibrator's hardware limits.
/// Returns `Some(warning)` when the configured frequencies exceed hardware capability.
pub(crate) fn validate_ac_flatness_freq_bounds(
    sweep: &AcFlatnessSweepConfig,
    is_datron: bool,
) -> Option<String> {
    let is_wbv = sweep.is_wideband();
    let is_aci = sweep.function.eq_ignore_ascii_case("ACI");
    let (min_hz, max_hz, hw_label) = match (is_datron, is_wbv, is_aci) {
        (true, true, _) => (10.0, 30_000_000.0, "Datron 4808 Opt 70 Wideband"),
        (true, false, true) => (10.0, 5_000.0, "Datron 4708/4808 ACI"),
        (true, false, false) => (10.0, 1_000_000.0, "Datron 4708/4808 ACV"),
        (false, true, _) => (10.0, 30_000_000.0, "Fluke 57xx Opt 03 Wideband"),
        (false, false, true) => (10.0, 10_000.0, "Fluke 57xx ACI"),
        (false, false, false) => (10.0, 1_200_000.0, "Fluke 57xx ACV"),
    };
    let f_lo = sweep.freq_start_hz.min(sweep.freq_stop_hz);
    let f_hi = sweep.freq_start_hz.max(sweep.freq_stop_hz);
    if f_lo < min_hz || f_hi > max_hz || sweep.ref_freq_hz < min_hz || sweep.ref_freq_hz > max_hz {
        Some(format!(
            "Frequency configuration ({} .. {}, Ref {}) exceeds {hw_label} hardware range ({} .. {}). Adjust frequency bounds before starting.",
            format_freq_axis_hz(f_lo),
            format_freq_axis_hz(f_hi),
            format_freq_axis_hz(sweep.ref_freq_hz),
            format_freq_axis_hz(min_hz),
            format_freq_axis_hz(max_hz),
        ))
    } else {
        None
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
        _ => {
            if r.error_db.is_finite() {
                r.error_db * 1_000.0
            } else {
                f64::NAN
            }
        }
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
    /// Number of prior records preserved at the start of an active rerun when `keep_data_on_reruns` is ON.
    pub(crate) rerun_base_len: usize,
    /// Mirrors `Cal5700App::novice_mode` to hide advanced sweep controls while keeping Export Data accessible.
    pub novice_mode: bool,
    /// User-editable base file name (without extension) for AC Flatness / WBV PDF/CSV/DSV/RAW exports.
    pub export_filename: String,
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
            rerun_base_len: 0,
            novice_mode: false,
            export_filename: crate::panels::export_data::DEFAULT_AC_FLATNESS_EXPORT_NAME
                .to_string(),
        }
    }
}

impl AcFlatnessPanel {
    /// Creates a preconfigured panel for the dedicated `DUT WBV Test` workspace
    /// (Option 03 Wideband ACV Flatness, `10 Hz .. 30 MHz`, using 5790A/5790B `WBND` input).
    pub fn new_wbv() -> Self {
        Self {
            sweep: AcFlatnessSweepConfig::default_wbv(),
            export_filename: crate::panels::export_data::DEFAULT_WBV_EXPORT_NAME.to_string(),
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
        let base = self.rerun_base_len.min(self.records.len());
        recompute_ac_flatness_relative_metrics(&mut self.records[base..], self.sweep.ref_freq_hz);
        self.sync_link();
        self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
    }

    pub fn on_sweep_completed(&mut self, mut records: Vec<AcFlatnessPointRecord>, aborted: bool) {
        recompute_ac_flatness_relative_metrics(&mut records, self.sweep.ref_freq_hz);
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
                    "AC Flatness sweep aborted ({run_count} new pts, {} total).",
                    self.records.len()
                )
            } else {
                format!(
                    "AC Flatness sweep completed ({run_count} new pts, {} total).",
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
            self.sweep.ref_amp = 0.01;
        } else {
            self.sweep.unit = "V".to_string();
            self.sweep.amp_start = 1.0;
            self.sweep.amp_stop = 10.0;
            self.sweep.amp_step = 3.0;
            self.sweep.ref_amp = 1.0;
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
                    "WBV Test — Option 03 Wideband ACV Flatness (10 Hz .. 30 MHz)"
                } else {
                    "2D AC Flatness Sweep (Amplitude × Frequency)"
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

        // 1. Parameter & Action Control Card
        card_frame(pal).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Function:").strong());
                if is_wbv {
                    draw_pill(ui, "WBV (Wideband ACV)", pal.accent_fg(), pal.accent_soft_bg);
                } else {
                    crate::theme::combo_box((id_pfx, "fn_dropdown"))
                        .selected_text(self.sweep.function.as_str())
                        .width(74.0)
                        .show_ui(ui, |ui| {
                            for f in ["ACV", "ACI"] {
                                let active = self.sweep.function.eq_ignore_ascii_case(f);
                                if ui.selectable_label(active, f).clicked() && !active {
                                    self.apply_function_defaults(f);
                                }
                            }
                        });
                }
                ui.separator();

                ui.label(RichText::new("Reference Meter:").strong());
                if is_wbv {
                    let resp = ui.scope(|ui| {
                        draw_pill(
                            ui,
                            "Fluke 5790A / 5790B (WBND)",
                            pal.accent_fg(),
                            pal.accent_soft_bg,
                        );
                    });
                    resp.response.on_hover_text(
                        "Wideband (WBV) flatness test only supports Fluke 5790A / 5790B AC Measurement Standards (Option 03 WBND); additional DMMs are not supported.",
                    );
                } else {
                    crate::theme::combo_box((id_pfx, "ref_meter_sel"))
                        .selected_text(self.sweep.ref_meter.label())
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for rm in LinearityRefMeter::ALL {
                                if ui
                                    .selectable_value(&mut self.sweep.ref_meter, rm, rm.label())
                                    .changed()
                                {
                                    self.sweep.dmm_range_override = None;
                                }
                            }
                        });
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
                    (LinearityRefMeter::Datron1271, Some(v)) => {
                        let dfn = if self.sweep.function == "ACI" {
                            pandora_instruments::Datron1271Function::AcCurrent
                        } else {
                            pandora_instruments::Datron1271Function::AcVolts
                        };
                        pandora_instruments::format_1271_range_label(dfn, v)
                    }
                    (LinearityRefMeter::Datron1281, Some(v)) => {
                        let dfn = if self.sweep.function == "ACI" {
                            pandora_instruments::Datron1281Function::AcCurrent
                        } else {
                            pandora_instruments::Datron1281Function::AcVolts
                        };
                        pandora_instruments::format_1281_range_label(dfn, v)
                    }
                    (LinearityRefMeter::Datron4950, Some(v)) => {
                        let dfn = if self.sweep.function == "ACI" {
                            pandora_instruments::Datron4950Function::AcCurrent
                        } else {
                            pandora_instruments::Datron4950Function::AcVolts
                        };
                        pandora_instruments::format_4950_range_label(dfn, v)
                    }
                    (LinearityRefMeter::Fluke8508a, Some(v)) => {
                        let ffn = if self.sweep.function == "ACI" {
                            pandora_instruments::Fluke8508aFunction::AcCurrent
                        } else {
                            pandora_instruments::Fluke8508aFunction::AcVolts
                        };
                        pandora_instruments::format_8508a_range_label(ffn, v)
                    }
                    (LinearityRefMeter::Keithley2001, Some(v)) => {
                        let kfn = if self.sweep.function == "ACI" {
                            pandora_instruments::Keithley2001Function::AcCurrent
                        } else {
                            pandora_instruments::Keithley2001Function::AcVolts
                        };
                        pandora_instruments::format_2001_range_label(kfn, v)
                    }
                    (LinearityRefMeter::Keithley2002, Some(v)) => {
                        let kfn = if self.sweep.function == "ACI" {
                            pandora_instruments::Keithley2002Function::AcCurrent
                        } else {
                            pandora_instruments::Keithley2002Function::AcVolts
                        };
                        pandora_instruments::format_2002_range_label(kfn, v)
                    }
                    (LinearityRefMeter::Hp34420a, Some(v)) => {
                        pandora_instruments::format_34420a_range_label(
                            pandora_instruments::Hp34420aFunction::DcVoltsCh1,
                            v,
                        )
                    }
                    (LinearityRefMeter::Keithley182, Some(v)) => {
                        pandora_instruments::format_182_range_label(v)
                    }
                    (LinearityRefMeter::Keithley2182, Some(v)) => {
                        pandora_instruments::format_2182_range_label(v)
                    }
                    (LinearityRefMeter::SiglentSdm3065x, Some(v)) => {
                        let sfn = if self.sweep.function == "ACI" {
                            pandora_instruments::SiglentSdm3065xFunction::AcCurrent
                        } else {
                            pandora_instruments::SiglentSdm3065xFunction::AcVolts
                        };
                        pandora_instruments::format_sdm3065x_range_label(sfn, v)
                    }
                };
                crate::theme::combo_box("ac_flat_mtr_range")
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
                            LinearityRefMeter::Datron1271 => {
                                let tbl = if self.sweep.function == "ACI" {
                                    pandora_instruments::DATRON1271_ACI_RANGES_A
                                } else {
                                    pandora_instruments::DATRON1271_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Datron1281 => {
                                let tbl = if self.sweep.function == "ACI" {
                                    pandora_instruments::DATRON1281_ACI_RANGES_A
                                } else {
                                    pandora_instruments::DATRON1281_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Datron4950 => {
                                let tbl = if self.sweep.function == "ACI" {
                                    pandora_instruments::DATRON4950_ACI_RANGES_A
                                } else {
                                    pandora_instruments::DATRON4950_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Fluke8508a => {
                                let tbl = if self.sweep.function == "ACI" {
                                    pandora_instruments::FLUKE8508A_ACI_RANGES_A
                                } else {
                                    pandora_instruments::FLUKE8508A_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Keithley2001 => {
                                let tbl = if self.sweep.function == "ACI" {
                                    pandora_instruments::KEITHLEY2001_ACI_RANGES_A
                                } else {
                                    pandora_instruments::KEITHLEY2001_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Keithley2002 => {
                                let tbl = if self.sweep.function == "ACI" {
                                    pandora_instruments::KEITHLEY2002_ACI_RANGES_A
                                } else {
                                    pandora_instruments::KEITHLEY2002_ACV_RANGES_V
                                };
                                for &(rv, rlbl) in tbl {
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Hp34420a => {
                                for &rv in &pandora_instruments::HP34420A_CH1_DCV_RANGES_V {
                                    let rlbl = pandora_instruments::format_34420a_range_label(
                                        pandora_instruments::Hp34420aFunction::DcVoltsCh1,
                                        rv,
                                    );
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Keithley182 => {
                                for &rv in &pandora_instruments::KEITHLEY182_DCV_RANGES_V {
                                    let rlbl = pandora_instruments::format_182_range_label(rv);
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::Keithley2182 => {
                                for &rv in pandora_instruments::KEITHLEY2182_CH1_DCV_RANGES_V {
                                    let rlbl = pandora_instruments::format_2182_range_label(rv);
                                    ui.selectable_value(
                                        &mut self.sweep.dmm_range_override,
                                        Some(rv),
                                        rlbl,
                                    );
                                }
                            }
                            LinearityRefMeter::SiglentSdm3065x => {
                                let (sfn, tbl): (_, &[f64]) = if self.sweep.function == "ACI" {
                                    (
                                        pandora_instruments::SiglentSdm3065xFunction::AcCurrent,
                                        &pandora_instruments::SDM3065X_ACI_RANGES_A,
                                    )
                                } else {
                                    (
                                        pandora_instruments::SiglentSdm3065xFunction::AcVolts,
                                        &pandora_instruments::SDM3065X_ACV_RANGES_V,
                                    )
                                };
                                for &rv in tbl {
                                    let rlbl =
                                        pandora_instruments::format_sdm3065x_range_label(sfn, rv);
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
                    crate::theme::combo_box((id_pfx, "5790a_in"))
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
                    crate::theme::combo_box("ac_flat_pre_acal")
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
                let choices = ac_cal_range_choices(
                    if is_wbv { "WBV" } else { &self.sweep.function },
                    is_datron,
                );
                if !choices.iter().any(|(tok, _)| *tok == self.sweep.range_token) {
                    self.sweep.range_token = "AUTO".to_string();
                    self.sweep.range_lock = false;
                }
                let cur_cal_lbl = choices
                    .iter()
                    .find(|(tok, _)| *tok == self.sweep.range_token)
                    .map(|(_, lbl)| (*lbl).to_string())
                    .unwrap_or_else(|| self.sweep.range_token.clone());
                crate::theme::combo_box((id_pfx, "ac_flat_cal_range"))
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

            if !self.novice_mode {
            ui.add_space(4.0);
            let max_amp = if is_wbv {
                if is_datron { 10.0 } else { 3.5 }
            } else if self.sweep.function == "ACI" {
                2.2
            } else if self.sweep.ref_meter == LinearityRefMeter::Fluke5790A {
                1000.0
            } else {
                700.0
            };
            let max_freq_hz = if is_wbv { 30_000_000.0 } else { 1_200_000.0 };
            let u_sym = self.sweep.unit.clone();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Amplitude:").strong());
                ui.label("Start A:");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.amp_start)
                            .speed(0.05)
                            .range(1e-5..=max_amp)
                            .max_decimals(5)
                            .suffix(format!(" {u_sym}")),
                    )
                    .changed()
                {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                ui.label("Stop B:");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.amp_stop)
                            .speed(0.05)
                            .range(1e-5..=max_amp)
                            .max_decimals(5)
                            .suffix(format!(" {u_sym}")),
                    )
                    .changed()
                {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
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
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.freq_start_hz)
                            .speed(10.0)
                            .range(10.0..=max_freq_hz)
                            .max_decimals(1)
                            .suffix(" Hz"),
                    )
                    .changed()
                {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                ui.label("Stop D:");
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.freq_stop_hz)
                            .speed(50.0)
                            .range(10.0..=max_freq_hz)
                            .max_decimals(1)
                            .suffix(" Hz"),
                    )
                    .changed()
                {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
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
                            .range(1.0..=max_freq_hz)
                            .max_decimals(1)
                            .suffix(" Hz"),
                    );
                }
                ui.separator();
                ui.label(RichText::new("Ref Amp:").strong());
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.ref_amp)
                            .speed(0.05)
                            .range(1e-5..=max_amp)
                            .max_decimals(5)
                            .suffix(format!(" {u_sym}")),
                    )
                    .on_hover_text(
                        "Reference point amplitude measured first before the 2D sweep; all relative flatness/gain calculations reference this point.",
                    )
                    .changed()
                {
                    recompute_ac_flatness_relative_metrics(
                        &mut self.records,
                        self.sweep.ref_freq_hz,
                    );
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                ui.label(RichText::new("Ref Freq:").strong());
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sweep.ref_freq_hz)
                            .speed(10.0)
                            .range(10.0..=max_freq_hz)
                            .max_decimals(1)
                            .suffix(" Hz"),
                    )
                    .on_hover_text(
                        "Reference point frequency measured first before the 2D sweep (even if outside Start C..Stop D).",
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
            }

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if !self.novice_mode {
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
                ui.separator();
                crate::theme::show_samples_to_settle_controls(
                    ui,
                    &mut self.sweep.samples_to_settle,
                    !is_busy && !self.running,
                );
                let flat_aper_enabled = self.sweep.ref_meter == LinearityRefMeter::Hp3458A;
                ui.label(RichText::new("APER:").color(if flat_aper_enabled {
                    pal.text_primary
                } else {
                    pal.text_muted
                }));
                ui.add_enabled(
                    flat_aper_enabled,
                    egui::DragValue::new(&mut self.sweep.ac_aperture_secs)
                        .speed(0.001)
                        .range(5.0e-7..=1.0)
                        .max_decimals(6)
                        .suffix(" s"),
                )
                .on_hover_text(
                    "HP 3458A ACV/ACI aperture integration time (APER command: 5e-7 ..= 1.0 s, default 0.01 s).",
                )
                .on_disabled_hover_text(
                    "APER applies to HP 3458A ACV/ACI only (not used by Fluke 5790A / 5790B)",
                );

                ui.separator();
                ui.checkbox(&mut self.sweep.keep_source_live, "Keep source live")
                    .on_hover_text(
                        "Keep calibrator output live (skip Standby between sweep points) when consecutive steps stay on the same range. Range changes, HV >42 V transitions, start, completion, abort, and faults still use Standby.",
                    );
                ui.checkbox(&mut self.sweep.keep_data_on_reruns, "Keep data on reruns")
                    .on_hover_text(
                        "When ON, starting a new sweep appends new measurements as additional rows instead of clearing prior run history.",
                    );
                if ui
                    .add_enabled(
                        !self.records.is_empty() && !is_busy && !self.running,
                        egui::Button::new("Clear Data").min_size(egui::vec2(86.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    )
                    .on_hover_text("Clear all captured AC flatness records from the plot and table")
                    .clicked()
                {
                    self.records.clear();
                    self.rerun_base_len = 0;
                    self.sync_link();
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }

                ui.separator();
                }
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
                .min_size(egui::vec2(215.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
                let start_resp = ui.add_enabled(!is_busy && !self.running, start_btn);
                crate::theme::novice_datatip(
                    &start_resp,
                    self.novice_mode,
                    "Start AC / WBV Flatness Sweep",
                    "Begins an automated 2D amplitude-and-frequency AC flatness sweep and plots deviation relative to the reference point.",
                );
                if start_resp.clicked() {
                    if let Some(warn) = validate_ac_flatness_freq_bounds(&self.sweep, is_datron) {
                        self.status_banner = Some((false, warn, None));
                    } else {
                        if self.sweep.keep_data_on_reruns {
                            self.rerun_base_len = self.records.len();
                        } else {
                            self.records.clear();
                            self.rerun_base_len = 0;
                        }
                        self.link.follow_live();
                        self.sync_link();
                        self.running = true;
                        let _ = channels.cmd_tx.send(EngineCommand::StartAcFlatnessSweep {
                            config: config.clone(),
                            sweep: self.sweep.clone(),
                        });
                    }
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
                .min_size(egui::vec2(148.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                .min_size(egui::vec2(160.0, crate::theme::UNIFORM_CONTROL_HEIGHT));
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
                        !is_sweep_running,
                        egui::Button::new("Import RAW data").min_size(egui::vec2(118.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    )
                    .on_hover_text(
                        "Import a Pandora AC Flatness / WBV .raw.json file with all captured raw samples",
                    )
                    .clicked()
                {
                    let out_dir = pandora_transport::resolve_app_path(&config.output_dir);
                    if let crate::file_dialog::DialogOutcome::Selected(path) =
                        crate::file_dialog::pick_open_dataset_json(Some(&out_dir))
                    {
                        match pandora_core::load_raw_data_file(&path) {
                            Ok(raw_file) => match raw_file.payload {
                                pandora_core::PandoraRawDataPayload::AcFlatnessSweep {
                                    mut records,
                                    ..
                                } => {
                                    pandora_core::recompute_ac_flatness_relative_metrics(
                                        &mut records,
                                        self.sweep.ref_freq_hz,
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
                                        "Selected RAW file is not an AC Flatness / WBV dataset."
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
            let default_stem = if self.sweep.is_wideband() {
                crate::panels::export_data::DEFAULT_WBV_EXPORT_NAME
            } else {
                crate::panels::export_data::DEFAULT_AC_FLATNESS_EXPORT_NAME
            };
            let id_salt = if self.sweep.is_wideband() {
                "wbv_flatness"
            } else {
                "ac_flatness"
            };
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
                id_salt,
                &mut self.export_filename,
                default_stem,
                &export_out_dir,
                novice_mode,
                |ui| {
                    let pdf_resp = ui.add_enabled(
                        has_records,
                        egui::Button::new(
                            RichText::new("Save PDF Report")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(pal.accent)
                        .min_size(egui::vec2(138.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                    );
                    crate::theme::novice_datatip(
                        &pdf_resp,
                        novice_mode,
                        "Save Flatness PDF Report",
                        "Generates a printable PDF report with AC flatness deviation charts, instrument metadata, and tabular frequency-response results.",
                    );
                    if pdf_resp.clicked() {
                        export_pdf_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_records,
                            egui::Button::new("Export CSV")
                                .min_size(egui::vec2(96.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text("Export AC flatness results as comma-separated CSV using the File Name above")
                        .clicked()
                    {
                        export_csv_clicked = true;
                    }

                    if ui
                        .add_enabled(
                            has_records,
                            egui::Button::new("Export DSV")
                                .min_size(egui::vec2(96.0, crate::theme::UNIFORM_CONTROL_HEIGHT)),
                        )
                        .on_hover_text("Export AC flatness results as semicolon-delimited DSV using the File Name above")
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
                            "Export ALL captured individual raw samples (kept + discarded) and point records to a portable .raw.json file",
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
                    default_stem,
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
                        pandora_core::PandoraRawDataPayload::AcFlatnessSweep {
                            is_wbv: self.sweep.is_wideband(),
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
                    default_stem,
                    "csv",
                );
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

            if export_dsv_clicked {
                let path = crate::panels::export_data::resolve_export_path(
                    &config.output_dir,
                    &self.export_filename,
                    default_stem,
                    "dsv",
                );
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

            if export_pdf_clicked {
                let path = crate::panels::export_data::resolve_export_path(
                    &config.output_dir,
                    &self.export_filename,
                    default_stem,
                    "pdf",
                );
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
                    LinearityRefMeter::Datron1271 => "Datron 1271".to_string(),
                    LinearityRefMeter::Datron1281 => "Datron 1281".to_string(),
                    LinearityRefMeter::Datron4950 => "Datron 4950".to_string(),
                    LinearityRefMeter::Fluke8508a => "Fluke 8508A".to_string(),
                    LinearityRefMeter::Keithley2001 => "Keithley 2001".to_string(),
                    LinearityRefMeter::Keithley2002 => "Keithley 2002".to_string(),
                    LinearityRefMeter::Hp34420a => "HP 34420A".to_string(),
                    LinearityRefMeter::Keithley182 => "Keithley 182".to_string(),
                    LinearityRefMeter::Keithley2182 => "Keithley 2182/A".to_string(),
                    LinearityRefMeter::SiglentSdm3065x => "Siglent SDM3065X".to_string(),
                };
                let mtr_tag = match self.sweep.ref_meter {
                    LinearityRefMeter::Fluke5790A => config.user_tags.meter_5790a.trim(),
                    LinearityRefMeter::Hp3458A
                    | LinearityRefMeter::Datron1271
                    | LinearityRefMeter::Datron1281
                    | LinearityRefMeter::Datron4950
                    | LinearityRefMeter::Fluke8508a
                    | LinearityRefMeter::Keithley2001
                    | LinearityRefMeter::Keithley2002
                    | LinearityRefMeter::Hp34420a
                    | LinearityRefMeter::Keithley182
                    | LinearityRefMeter::Keithley2182
                    | LinearityRefMeter::SiglentSdm3065x => config.user_tags.meter_3458a.trim(),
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
                    (0usize, "2D Freq × Amp Color Scatter"),
                    (1, "Deviation (ppm / %) vs Freq"),
                    (2, "Flatness vs Ref Point (Δppm)"),
                    (3, "Gain Deviation (mdB)"),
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
                if ui.button("Auto-Fit").clicked() {
                    self.reset_bounds_nonce = self.reset_bounds_nonce.wrapping_add(1);
                }
                if self.plot_mode == 0 {
                    ui.separator();
                    ui.label(RichText::new("Color Scale:").strong());
                    for sc in AcFlatnessColorScale::ALL {
                        ui.selectable_value(&mut self.sweep.color_scale, sc, sc.label());
                    }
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
            let x_bounds = if self.plot_mode == 0 {
                if is_log_x {
                    let lx_lo = f_lo.log10();
                    let lx_hi = f_hi.log10().max(lx_lo + 0.05);
                    (lx_lo, lx_hi)
                } else {
                    (f_lo.max(0.0), f_hi)
                }
            } else if is_log_x {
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
                    "AC Flatness vs Ref ({:.4} {} @ {:.0} Hz) (Δppm)",
                    self.sweep.ref_amp, self.sweep.unit, self.sweep.ref_freq_hz
                ),
                _ => "Logarithmic Gain Deviation (mdB, 0.001 dB)".to_string(),
            };

            let y_val_of = |r: &AcFlatnessPointRecord| -> f64 {
                flatness_mark_y(r, self.plot_mode, use_pct)
            };

            let y_bounds = if self.plot_mode == 0 {
                let mut a_lo = self.sweep.amp_start.min(self.sweep.amp_stop);
                let mut a_hi = self.sweep.amp_start.max(self.sweep.amp_stop);
                for r in &self.records {
                    a_lo = a_lo.min(r.programmed_amplitude);
                    a_hi = a_hi.max(r.programmed_amplitude);
                }
                if (a_hi - a_lo).abs() < 1e-12 {
                    a_hi = a_lo + 0.1;
                }
                (a_lo, a_hi)
            } else {
                let mut y_lo = f64::INFINITY;
                let mut y_hi = f64::NEG_INFINITY;
                for r in &self.records {
                    let y = y_val_of(r);
                    let sig = if !self.show_error_bars {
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
                    y_lo = -20.0;
                    y_hi = 20.0;
                }
                let y_pad = ((y_hi - y_lo).abs() * 0.12).max(if use_pct && self.plot_mode == 1 {
                    0.005
                } else {
                    1.0
                });
                (y_lo - y_pad, y_hi + y_pad)
            };

            let nonce = self.reset_bounds_nonce
                ^ ((self.plot_mode as u64) << 16)
                ^ ((use_pct as u64) << 20)
                ^ ((self.show_error_bars as u64) << 21)
                ^ ((is_log_x as u64) << 22);

            let pinned = self.link.selected();
            let marks = flatness_marks(&self.records, self.plot_mode, use_pct, is_log_x);
            let mut clicked: Option<usize> = None;
            let records_for_hover = self.records.clone();
            let mode_for_hover = self.plot_mode;
            let sym_max_ppm = flatness_symmetric_bound_ppm(&self.records);
            let color_scale = self.sweep.color_scale;
            let colorbar_reserve_w = if self.plot_mode == 0 { 92.0_f32 } else { 0.0_f32 };
            let plot_w = (ui.available_width() - colorbar_reserve_w - if self.plot_mode == 0 { 8.0 } else { 0.0 }).max(180.0);

            let flat_legend: Vec<(crate::theme::LegendGlyph, String)> = if self.plot_mode != 0 {
                let mut amp_labels: BTreeMap<usize, String> = BTreeMap::new();
                for r in &self.records {
                    amp_labels.entry(r.amp_index).or_insert_with(|| {
                        format!(
                            "{} {}",
                            pandora_instruments::units::format_trimmed_value(
                                r.programmed_amplitude,
                                5
                            ),
                            r.unit
                        )
                    });
                }
                amp_labels
                    .into_iter()
                    .map(|(amp_idx, lbl)| {
                        (
                            crate::theme::LegendGlyph::SolidLine(
                                trace_palette[amp_idx % trace_palette.len()],
                            ),
                            lbl,
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            };

            ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
                if self.plot_mode != 0 && !flat_legend.is_empty() {
                    let entries: Vec<(crate::theme::LegendGlyph, &str)> = flat_legend
                        .iter()
                        .map(|(g, s)| (*g, s.as_str()))
                        .collect();
                    crate::theme::draw_external_legend(ui, pal, &entries);
                    ui.add_space(3.0);
                }
                let plot_h = ui.available_height().floor().max(48.0);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(plot_w);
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
                        .width(plot_w)
                        .height(plot_h)
                        .y_grid_spacer(crate::theme::bounded_dynamic_y_grid_spacer(plot_h, None))
                        .y_axis_formatter(crate::theme::bounded_dynamic_y_axis_formatter(None))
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
                        let db_str = if r.error_db.is_finite() {
                            format!("{:+.3} mdB", r.error_db * 1_000.0)
                        } else {
                            "—".to_string()
                        };
                        format!(
                            "{}{:.6} {} @ {} (cursor: {})\nMeas: {:.8} {}\nDev: {} ({db_str})\nΔFlatness vs Ref: {}",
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
                let plot_resp = plot.show(ui, |plot_ui| {
                    crate::theme::apply_plot_zoom_and_preset_bounds(
                        plot_ui,
                        plot_id,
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
                        // Interpolated 2D color surface over (Freq x Amp) using shared 20-stop
                        // symmetric diverging ramp (-M blue .. 0 ppm green .. +M red), with reduced
                        // opacity and distance-faded interpolation cells around measured points.
                        if !self.records.is_empty() {
                            let (sx_min, sx_max) = x_bounds;
                            let (sy_min, sy_max) = y_bounds;
                            let span_x = (sx_max - sx_min).abs().max(1e-9);
                            let span_y = (sy_max - sy_min).abs().max(1e-9);
                            let pts: Vec<(f64, f64, f64)> = self
                                .records
                                .iter()
                                .map(|r| {
                                    (
                                        x_coord(r.programmed_freq_hz),
                                        r.programmed_amplitude,
                                        r.error_ppm,
                                    )
                                })
                                .collect();
                            let n_amps = self.sweep.generate_amplitudes().len().max(2) as f64;
                            let n_freqs = self.sweep.planned_frequencies_hz().len().max(2) as f64;
                            let step_ux = 1.0 / (n_freqs - 1.0).max(1.0);
                            let step_uy = 1.0 / (n_amps - 1.0).max(1.0);
                            let max_influence = (step_ux * step_ux + step_uy * step_uy).sqrt().max(0.10);
                            let inner_r = max_influence * 0.65;
                            let outer_r = max_influence * 1.35;

                            let nx = 48usize;
                            let ny = 24usize;
                            let dx = (sx_max - sx_min) / (nx as f64);
                            let dy = (sy_max - sy_min) / (ny as f64);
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
                                    let mut min_dist = f64::INFINITY;
                                    for &(px, py, val) in &pts {
                                        let ux = (xc - px) / span_x;
                                        let uy = (yc - py) / span_y;
                                        let d2 = ux * ux + uy * uy;
                                        min_dist = min_dist.min(d2.sqrt());
                                        let w = 1.0 / (d2 + 2.0e-4);
                                        w_sum += w;
                                        v_sum += w * val;
                                    }
                                    if min_dist >= outer_r {
                                        continue;
                                    }
                                    let fade = if min_dist <= inner_r {
                                        1.0
                                    } else {
                                        (1.0 - (min_dist - inner_r) / (outer_r - inner_r).max(1e-6))
                                            .clamp(0.0, 1.0)
                                    };
                                    let alpha = (fade * 110.0).round() as u8;
                                    if alpha < 8 {
                                        continue;
                                    }
                                    let interp_err = if w_sum > 0.0 { v_sum / w_sum } else { 0.0 };
                                    let fill = flatness_ramp_color32(
                                        interp_err,
                                        sym_max_ppm,
                                        color_scale,
                                        alpha,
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
                            // Crisp markers colored by exact signed deviation with contrasting outline
                            let outline_col = if pal.is_dark {
                                Color32::from_rgb(240, 245, 250)
                            } else {
                                Color32::from_rgb(20, 26, 36)
                            };
                            for &(px, py, err_ppm) in &pts {
                                let pt_col =
                                    flatness_ramp_color32(err_ppm, sym_max_ppm, color_scale, 255);
                                plot_ui.points(
                                    Points::new(vec![[px, py]])
                                        .color(outline_col)
                                        .radius(4.8_f32)
                                        .shape(MarkerShape::Diamond),
                                );
                                plot_ui.points(
                                    Points::new(vec![[px, py]])
                                        .color(pt_col)
                                        .radius(3.4_f32)
                                        .shape(MarkerShape::Diamond),
                                );
                            }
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
                    // Hover data-value callout + right-click context menu
                    let hover_pts: Vec<crate::theme::GenericPlotPoint> = marks
                        .iter()
                        .filter_map(|&(rec_idx, [px, py])| {
                            let r = self.records.get(rec_idx)?;
                            let col = trace_palette[r.amp_index % trace_palette.len()];
                            let flat_s = r
                                .flatness_vs_ref_ppm
                                .map(|f| format!("{f:+.3} ppm"))
                                .unwrap_or_else(|| "—".to_string());
                            Some(crate::theme::GenericPlotPoint {
                                x: px,
                                y: py,
                                color: col,
                                series_name: format!("{} {}", r.function, r.range_token),
                                title: format!(
                                    "#{} | {} {} @ {}",
                                    r.point_index + 1,
                                    pandora_instruments::units::format_trimmed_value(
                                        r.programmed_amplitude,
                                        5
                                    ),
                                    r.unit,
                                    crate::formatting::format_frequency(r.programmed_freq_hz)
                                ),
                                details: {
                                    let db_part = if r.error_db.is_finite() {
                                        format!("{:+.4} dB", r.error_db)
                                    } else {
                                        "—".to_string()
                                    };
                                    format!(
                                        "Meas: {:.8} {}\nErr: {:+.3} ppm ({db_part})\nFlat vs Ref: {flat_s} | 1σ: {:.3} ppm\nSamples: {} kept / {} disc",
                                        r.measured_mean,
                                        r.unit,
                                        r.error_ppm,
                                        r.stdev_ppm,
                                        r.kept_samples,
                                        r.discarded_samples
                                    )
                                },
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
                    plot_id,
                    nonce,
                );
                if let Some(crate::theme::GenericPlotContextAction::ShowInTable(rec_idx)) =
                    crate::theme::handle_generic_plot_hover_and_context_menu(
                        &plot_resp.response,
                        pal,
                        plot_resp.inner.as_ref(),
                        "ac_flatness_2d_plot",
                    )
                {
                    clicked = Some(rec_idx);
                }
                    });
                });
                if self.plot_mode == 0 {
                    let cb_alloc_w = colorbar_reserve_w;
                    let (cb_rect, _) = ui.allocate_exact_size(
                        egui::vec2(cb_alloc_w, plot_h),
                        egui::Sense::hover(),
                    );
                    let painter = ui.painter_at(cb_rect);
                    let bar_top = cb_rect.top() + 14.0;
                    let bar_bot = cb_rect.bottom() - 22.0;
                    let bar_h = (bar_bot - bar_top).max(40.0);
                    let bar_left = cb_rect.left() + 4.0;
                    let bar_w = 14.0_f32;
                    let steps = 40usize;
                    let seg_h = bar_h / (steps as f32);
                    for s in 0..steps {
                        // Top = u=1.0 (+M red), middle = u=0.5 (0 ppm green), bottom = u=0.0 (-M blue)
                        let u = 1.0 - ((s as f32 + 0.5) / (steps as f32));
                        let [r, g, b] = flatness_diverging_rgb_u8(u);
                        let y0 = bar_top + (s as f32) * seg_h;
                        let r_seg = egui::Rect::from_min_max(
                            egui::pos2(bar_left, y0),
                            egui::pos2(bar_left + bar_w, y0 + seg_h + 0.5),
                        );
                        painter.rect_filled(r_seg, 0.0, Color32::from_rgb(r, g, b));
                    }
                    painter.rect_stroke(
                        egui::Rect::from_min_max(
                            egui::pos2(bar_left, bar_top),
                            egui::pos2(bar_left + bar_w, bar_bot),
                        ),
                        0.0,
                        Stroke::new(1.0_f32, pal.border_strong),
                        egui::StrokeKind::Inside,
                    );
                    let hdr_txt = match color_scale {
                        AcFlatnessColorScale::Linear => "Dev (Lin)",
                        AcFlatnessColorScale::NonLinear => "Dev (NL)",
                    };
                    painter.text(
                        egui::pos2(bar_left, cb_rect.top() + 2.0),
                        egui::Align2::LEFT_TOP,
                        hdr_txt,
                        egui::FontId::proportional(10.0),
                        pal.text_secondary,
                    );
                    // 20 intervals / 21 ticks (0..=20); label all ticks when tall enough, else even ticks + midpoint
                    let n_ticks = 20usize;
                    let min_label_px = 10.5_f32;
                    let step_px = bar_h / (n_ticks as f32);
                    let label_stride = if step_px >= min_label_px { 1 } else { 2 };
                    for k in 0..=n_ticks {
                        let frac = (k as f64) / (n_ticks as f64); // 0 = -M (bot), 1 = +M (top)
                        let y = bar_bot - (frac as f32) * bar_h;
                        let is_mid = k == 10;
                        painter.line_segment(
                            [
                                egui::pos2(bar_left + bar_w, y),
                                egui::pos2(bar_left + bar_w + if is_mid { 5.0 } else { 3.0 }, y),
                            ],
                            Stroke::new(
                                if is_mid { 1.4_f32 } else { 0.9_f32 },
                                pal.text_secondary,
                            ),
                        );
                        if k % label_stride == 0 || is_mid {
                            let val = flatness_ramp_u_to_ppm(frac, sym_max_ppm, color_scale);
                            let lbl = RangePointResult::format_rel_ppm_or_pct(val, true, false);
                            painter.text(
                                egui::pos2(bar_left + bar_w + 6.0, y),
                                egui::Align2::LEFT_CENTER,
                                lbl,
                                egui::FontId::monospace(9.0),
                                if is_mid { pal.good } else { pal.text_secondary },
                            );
                        }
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
                    .strong()
                    .color(pal.table_chart_title),
                );
                if self.link.is_pinned()
                    && ui
                        .button("Follow live")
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

            let scroll_out = crate::theme::show_bidirectional_table(
                ui,
                "ac_flatness_records_hscroll",
                36.0,
                80.0,
                None,
                |ui, tbl_h| {
                    let mut table = TableBuilder::new(ui)
                        .id_salt("ac_flatness_records_tbl")
                        .striped(true)
                        .resizable(true)
                        .min_scrolled_height(80.0)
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

                    table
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
                        })
                },
            );

            if let Some(s) =
                crate::theme::finish_bidirectional_table_grid(ui, &mut grid, &scroll_out)
            {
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
                if r.error_db.is_finite() {
                    let mdb_val = r.error_db * 1_000.0;
                    let mdb_str = format!("{:+.3} mdB", mdb_val);
                    (Cell::number(&mdb_str, mdb_val, "mdB"), mdb_str)
                } else {
                    (Cell::empty("—"), "—".to_string())
                }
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
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            completed_at: Utc::now(),
            is_reference_point: false,
            annotation: None,
            tur: None,
            grade: None,
            spec_source: None,
            capture_context: None,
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
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            completed_at: chrono::DateTime::<Utc>::from_timestamp(1_700_000_000 + i as i64, 0)
                .unwrap(),
            is_reference_point: false,
            annotation: None,
            tur: None,
            grade: None,
            spec_source: None,
            capture_context: None,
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

    #[test]
    fn ac_flatness_chart_split_keeps_user_dragged_height_across_all_modes_and_wrapped_legends() {
        for mode in 0..4usize {
            let mut panel = AcFlatnessPanel {
                plot_mode: mode,
                ..Default::default()
            };
            // Populate 8 distinct amplitudes so external bottom legend wraps onto multiple rows in modes 1..=3
            let mut pt_idx = 0usize;
            for amp_i in 0..8usize {
                let amp = 0.1 * ((amp_i + 1) as f64);
                for (fi, &freq) in [100.0_f64, 1_000.0, 10_000.0, 100_000.0].iter().enumerate() {
                    let mut r = rec(pt_idx, freq, (amp_i as f64 - 3.5) * 4.0 + (fi as f64));
                    r.amp_index = amp_i;
                    r.programmed_amplitude = amp;
                    panel.records.push(r);
                    pt_idx += 1;
                }
            }

            let ctx = egui::Context::default();
            crate::theme::apply_theme(&ctx, crate::theme::ThemeMode::Dark, 1.0);
            let pal = Palette::for_mode(crate::theme::ThemeMode::Dark);
            let cfg = RunConfiguration::default();
            let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
            let screen = Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1024.0, 900.0),
            ));

            let run_frame = |panel: &mut AcFlatnessPanel, events: Vec<egui::Event>| {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: screen,
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            panel.show(ui, &pal, &cfg, &channels, None, None, None, false, false);
                        });
                    },
                );
            };

            for _ in 0..4 {
                run_frame(&mut panel, vec![]);
            }
            let initial_top = panel
                .last_table_panel_rect
                .expect("table panel rendered")
                .top();

            for &desired_h in &[210.0_f32, 330.0, 500.0] {
                let cur_top = panel
                    .last_table_panel_rect
                    .expect("table panel rendered")
                    .top();
                let sep_y = cur_top - 5.0;
                let base_y = (initial_top - 430.0).max(120.0);
                let drag_to_y = (base_y + desired_h).clamp(base_y + 195.0, 900.0 - 135.0);
                let x = 512.0_f32;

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
                for f in 0..15 {
                    run_frame(&mut panel, vec![]);
                    let after_top = panel
                        .last_table_panel_rect
                        .expect("table panel rendered")
                        .top();
                    assert!(
                        (after_top - locked_top).abs() < 0.5,
                        "AC Flatness chart height drifted in mode={mode} target={desired_h} frame={f}: locked_top={locked_top:.2}, after_top={after_top:.2}"
                    );
                }
            }
        }
    }
}
