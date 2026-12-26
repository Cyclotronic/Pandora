//! Host-calculated software-slope temperature sweep engine, `tckit`-compatible TC analysis
//! (Box Method, Linear & Quadratic regression, Hysteresis, optional time-drift detrending),
//! `teckit`-compatible semicolon-delimited DSV export/import, vector PDF report generator,
//! and non-blocking background worker for **Pandora-PPA**.
//!
//! # Software-Slope Design
//! Every sweep point calculates its target temperature `sv_temp_c = profile.evaluate_at(elapsed_s)`
//! on the host and programs that setpoint directly into the TEC controller (`Keithley 2510` or
//! `Arroyo 5300`), rather than relying on internal controller ramp rates that are often too fast
//! for precision metrology experiments.

use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use pandora_instruments::thermal::{
    Arroyo5300Config, Arroyo5300Driver, Arroyo5300SensorType, Fluke1529Driver, Fluke1529Reading,
    Fluke1529SamplingConfig, Keithley2510Config, Keithley2510Driver, Keithley2510Transducer,
    SimThermalChamber, TecControllerKind, TecPidParams, TecSafetyLimits, ThermalReferenceSensor,
    ThermometerChannelConfig,
};
use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};
use printpdf::path::{PaintMode, WindingOrder};
use printpdf::*;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

const DEJAVU_SANS_TTF: &[u8] = include_bytes!("../assets/DejaVuSans.ttf");
const DEJAVU_SANS_BOLD_TTF: &[u8] = include_bytes!("../assets/DejaVuSans-Bold.ttf");
const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");

/// Unit used to interpret all step, hold, and ramp durations in a thermal sweep profile.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThermalDurationUnit {
    Seconds,
    Minutes,
    #[default]
    Hours,
    /// Number of discrete samples per step (converted via `samples * sample_period_s`).
    Samples,
}

impl ThermalDurationUnit {
    pub const ALL: [Self; 4] = [Self::Seconds, Self::Minutes, Self::Hours, Self::Samples];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Seconds => "Seconds (s)",
            Self::Minutes => "Minutes (min)",
            Self::Hours => "Hours (h)",
            Self::Samples => "Samples (pts)",
        }
    }

    pub const fn suffix(self) -> &'static str {
        match self {
            Self::Seconds => "s",
            Self::Minutes => "min",
            Self::Hours => "h",
            Self::Samples => "pts",
        }
    }

    /// Returns `true` when durations are specified in wall-clock time units (`Seconds`, `Minutes`, `Hours`).
    pub const fn is_time_unit(self) -> bool {
        matches!(self, Self::Seconds | Self::Minutes | Self::Hours)
    }

    /// Seconds per 1.0 unit for wall-clock time units (`None` for `Samples`).
    pub const fn seconds_per_unit(self) -> Option<f64> {
        match self {
            Self::Seconds => Some(1.0),
            Self::Minutes => Some(60.0),
            Self::Hours => Some(3600.0),
            Self::Samples => None,
        }
    }

    /// Converts a duration value in `self` units into seconds given `sample_period_s`.
    pub fn to_seconds(self, value: f64, sample_period_s: f64) -> f64 {
        let v = value.max(0.0);
        match self {
            Self::Seconds => v,
            Self::Minutes => v * 60.0,
            Self::Hours => v * 3600.0,
            Self::Samples => v * sample_period_s.max(0.5),
        }
    }
}

/// Temperature ramp profile shape modeled on `teckit` + extended PPA algorithms.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThermalSlopeShape {
    /// Start Hold -> Linear Ramp Up -> Peak Hold -> Linear Ramp Down -> End Hold.
    #[default]
    SimpleRamp,
    /// Multi-stage `lymex_step`: inserts a mid-ramp dwell soak halfway up and halfway down.
    LymexStep,
    /// Full bipolar `xdevs_step` cycle: Base -> Min -> Max -> Base.
    XdevsCycle,
    /// Two trapezoids with base temperatures at beginning, middle, and end (T1..T5, durations A..I).
    DoubleTrapezoid,
    /// Static constant temperature setpoint held steady for the entire experiment.
    StaticPoint,
    /// Step from T1 (for X duration) immediately to T2 (for Y duration).
    StepPoint,
}

impl ThermalSlopeShape {
    pub const ALL: [Self; 6] = [
        Self::SimpleRamp,
        Self::LymexStep,
        Self::XdevsCycle,
        Self::DoubleTrapezoid,
        Self::StaticPoint,
        Self::StepPoint,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::SimpleRamp => "Simple Trapezoid Ramp",
            Self::LymexStep => "Lymex Mid-Ramp Dwell",
            Self::XdevsCycle => "Bipolar Cycle (Base → Min → Max → Base)",
            Self::DoubleTrapezoid => "Double Trapezoid (Base1 → Peak1 → Base2 → Peak2 → Base3)",
            Self::StaticPoint => "Static Point (Constant Temperature)",
            Self::StepPoint => "Step Point (T1 for X → T2 for Y)",
        }
    }
}

/// Active phase of a software-slope temperature sweep.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThermalPhase {
    #[default]
    StartHold,
    RampUp,
    DwellUp,
    PeakHold,
    RampDown,
    DwellDown,
    MinHold,
    Base2Hold,
    Peak2Hold,
    StaticHold,
    Step1Hold,
    Step2Hold,
    EndHold,
    Complete,
}

impl ThermalPhase {
    pub const fn label(self) -> &'static str {
        match self {
            Self::StartHold => "START_HOLD",
            Self::RampUp => "RAMP_UP",
            Self::DwellUp => "DWELL_UP",
            Self::PeakHold => "PEAK_HOLD",
            Self::RampDown => "RAMP_DOWN",
            Self::DwellDown => "DWELL_DOWN",
            Self::MinHold => "MIN_HOLD",
            Self::Base2Hold => "BASE2_HOLD",
            Self::Peak2Hold => "PEAK2_HOLD",
            Self::StaticHold => "STATIC_HOLD",
            Self::Step1Hold => "STEP1_HOLD",
            Self::Step2Hold => "STEP2_HOLD",
            Self::EndHold => "END_HOLD",
            Self::Complete => "COMPLETE",
        }
    }

    pub const fn is_ramp_up(self) -> bool {
        matches!(self, Self::RampUp | Self::DwellUp)
    }

    pub const fn is_ramp_down(self) -> bool {
        matches!(self, Self::RampDown | Self::DwellDown)
    }
}

fn default_t3_base2() -> f64 {
    23.0
}
fn default_t4_peak2() -> f64 {
    38.0
}
fn default_t5_base3() -> f64 {
    23.0
}
fn default_seg_hold() -> f64 {
    0.5
}
fn default_seg_ramp() -> f64 {
    1.5
}

/// Host-calculated software-slope temperature profile parameters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThermalSweepProfile {
    pub shape: ThermalSlopeShape,
    /// Unit for all duration parameters (`Seconds`, `Minutes`, `Hours`, or `Samples`).
    #[serde(default)]
    pub duration_unit: ThermalDurationUnit,
    /// Start / Base1 temperature in °C (`sv_start` / `T1`).
    pub sv_start_c: f64,
    /// Peak / Peak1 / Step T2 temperature in °C (`peak_temp` / `T2`).
    pub peak_temp_c: f64,
    /// Minimum temperature in °C (used for `XdevsCycle`).
    pub min_temp_c: f64,
    /// End temperature in °C (`sv_end`).
    pub sv_end_c: f64,
    /// Middle Base2 temperature T3 in °C (`DoubleTrapezoid`).
    #[serde(default = "default_t3_base2")]
    pub t3_base2_c: f64,
    /// Second trapezoid peak T4 in °C (`DoubleTrapezoid`).
    #[serde(default = "default_t4_peak2")]
    pub t4_peak2_c: f64,
    /// Final Base3 temperature T5 in °C (`DoubleTrapezoid`).
    #[serde(default = "default_t5_base3")]
    pub t5_base3_c: f64,
    /// Initial hold duration (`time_start` / `A` / Step `X` / Static duration) in `duration_unit`.
    pub time_start_h: f64,
    /// Positive ramp duration (`slope_pos` / `B`) in `duration_unit`.
    pub slope_pos_h: f64,
    /// Negative ramp duration (`slope_neg` / `D`) in `duration_unit`.
    pub slope_neg_h: f64,
    /// Mid-ramp dwell duration (`time_dwell`, used in `LymexStep`) in `duration_unit`.
    pub time_dwell_h: f64,
    /// Peak hold duration (`time_hold` / `C` / Step `Y`) in `duration_unit`.
    pub time_hold_h: f64,
    /// Final hold duration (`time_end` / `I`) in `duration_unit`.
    pub time_end_h: f64,
    /// Double-Trapezoid middle Base2 hold duration `E` in `duration_unit`.
    #[serde(default = "default_seg_hold")]
    pub dt_hold_base2_e: f64,
    /// Double-Trapezoid second ramp-up (T3 -> T4) duration `F` in `duration_unit`.
    #[serde(default = "default_seg_ramp")]
    pub dt_ramp_up2_f: f64,
    /// Double-Trapezoid second peak (T4) hold duration `G` in `duration_unit`.
    #[serde(default = "default_seg_hold")]
    pub dt_hold_peak2_g: f64,
    /// Double-Trapezoid second ramp-down (T4 -> T5) duration `H` in `duration_unit`.
    #[serde(default = "default_seg_ramp")]
    pub dt_ramp_down2_h: f64,
    /// Sample interval (`tps`, seconds per point).
    pub sample_period_s: f64,
}

impl Default for ThermalSweepProfile {
    fn default() -> Self {
        Self {
            shape: ThermalSlopeShape::SimpleRamp,
            duration_unit: ThermalDurationUnit::Hours,
            sv_start_c: 18.0,
            peak_temp_c: 33.0,
            min_temp_c: 18.0,
            sv_end_c: 18.0,
            t3_base2_c: 23.0,
            t4_peak2_c: 38.0,
            t5_base3_c: 23.0,
            time_start_h: 0.5,
            slope_pos_h: 2.5,
            slope_neg_h: 2.5,
            time_dwell_h: 0.5,
            time_hold_h: 1.0,
            time_end_h: 0.5,
            dt_hold_base2_e: 0.5,
            dt_ramp_up2_f: 2.0,
            dt_hold_peak2_g: 1.0,
            dt_ramp_down2_h: 2.0,
            sample_period_s: 30.0,
        }
    }
}

impl ThermalSweepProfile {
    fn seg_s(&self, v: f64, min_s: f64) -> f64 {
        self.duration_unit
            .to_seconds(v, self.sample_period_s)
            .max(min_s)
    }

    /// Total sweep duration in seconds.
    pub fn total_duration_s(&self) -> f64 {
        let t_start = self.seg_s(self.time_start_h, 0.0);
        let t_pos = self.seg_s(self.slope_pos_h, 0.5);
        let t_neg = self.seg_s(self.slope_neg_h, 0.5);
        let t_hold = self.seg_s(self.time_hold_h, 0.0);
        let t_end = self.seg_s(self.time_end_h, 0.0);
        match self.shape {
            ThermalSlopeShape::SimpleRamp => t_start + t_pos + t_hold + t_neg + t_end,
            ThermalSlopeShape::LymexStep => {
                let t_dwell = self.seg_s(self.time_dwell_h, 0.0);
                t_start + t_pos + t_dwell + t_hold + t_neg + t_dwell + t_end
            }
            ThermalSlopeShape::XdevsCycle => {
                t_start + 0.5 * t_neg + t_hold + t_pos + t_hold + 0.5 * t_neg + t_end
            }
            ThermalSlopeShape::DoubleTrapezoid => {
                let t_e = self.seg_s(self.dt_hold_base2_e, 0.0);
                let t_f = self.seg_s(self.dt_ramp_up2_f, 0.5);
                let t_g = self.seg_s(self.dt_hold_peak2_g, 0.0);
                let t_h = self.seg_s(self.dt_ramp_down2_h, 0.5);
                t_start + t_pos + t_hold + t_neg + t_e + t_f + t_g + t_h + t_end
            }
            ThermalSlopeShape::StaticPoint => t_start.max(self.sample_period_s.max(1.0)),
            ThermalSlopeShape::StepPoint => (t_start + t_hold).max(self.sample_period_s.max(1.0)),
        }
    }

    /// Total number of discrete software-computed points.
    pub fn total_points(&self) -> usize {
        let dt = self.sample_period_s.max(0.5);
        ((self.total_duration_s() / dt).ceil() as usize).max(2)
    }

    /// Nominal positive ramp rate in °C / hour.
    pub fn nominal_ramp_rate_c_per_hour(&self) -> f64 {
        match self.shape {
            ThermalSlopeShape::StaticPoint | ThermalSlopeShape::StepPoint => 0.0,
            ThermalSlopeShape::XdevsCycle => {
                let dt_c = (self.peak_temp_c - self.min_temp_c).abs();
                let hrs = (self.seg_s(self.slope_pos_h, 0.5) / 3600.0).max(1e-4);
                dt_c / hrs
            }
            ThermalSlopeShape::SimpleRamp
            | ThermalSlopeShape::LymexStep
            | ThermalSlopeShape::DoubleTrapezoid => {
                let dt_c = (self.peak_temp_c - self.sv_start_c).abs();
                let hrs = (self.seg_s(self.slope_pos_h, 0.5) / 3600.0).max(1e-4);
                dt_c / hrs
            }
        }
    }

    /// Host-calculated software setpoint `(sv_temp_c, phase)` at `elapsed_s` seconds.
    pub fn evaluate_at(&self, elapsed_s: f64) -> (f64, ThermalPhase) {
        let t = elapsed_s.max(0.0);
        let t_start = self.seg_s(self.time_start_h, 0.0);
        let t_pos = self.seg_s(self.slope_pos_h, 0.5);
        let t_neg = self.seg_s(self.slope_neg_h, 0.5);
        let t_hold = self.seg_s(self.time_hold_h, 0.0);
        let t_end = self.seg_s(self.time_end_h, 0.0);

        match self.shape {
            ThermalSlopeShape::SimpleRamp => {
                let e0 = t_start;
                let e1 = e0 + t_pos;
                let e2 = e1 + t_hold;
                let e3 = e2 + t_neg;
                let e4 = e3 + t_end;
                if t <= e0 {
                    (self.sv_start_c, ThermalPhase::StartHold)
                } else if t < e1 {
                    let u = (t - e0) / t_pos;
                    (
                        self.sv_start_c + (self.peak_temp_c - self.sv_start_c) * u,
                        ThermalPhase::RampUp,
                    )
                } else if t < e2 {
                    (self.peak_temp_c, ThermalPhase::PeakHold)
                } else if t < e3 {
                    let u = (t - e2) / t_neg;
                    (
                        self.peak_temp_c + (self.sv_end_c - self.peak_temp_c) * u,
                        ThermalPhase::RampDown,
                    )
                } else if t < e4 {
                    (self.sv_end_c, ThermalPhase::EndHold)
                } else {
                    (self.sv_end_c, ThermalPhase::Complete)
                }
            }
            ThermalSlopeShape::LymexStep => {
                let t_dwell = self.seg_s(self.time_dwell_h, 0.0);
                let half_pos = 0.5 * t_pos;
                let half_neg = 0.5 * t_neg;
                let mid_up = 0.5 * (self.sv_start_c + self.peak_temp_c);
                let mid_dn = 0.5 * (self.peak_temp_c + self.sv_end_c);

                let e0 = t_start;
                let e1 = e0 + half_pos;
                let e2 = e1 + t_dwell;
                let e3 = e2 + half_pos;
                let e4 = e3 + t_hold;
                let e5 = e4 + half_neg;
                let e6 = e5 + t_dwell;
                let e7 = e6 + half_neg;
                let e8 = e7 + t_end;

                if t <= e0 {
                    (self.sv_start_c, ThermalPhase::StartHold)
                } else if t < e1 {
                    let u = (t - e0) / half_pos;
                    (
                        self.sv_start_c + (mid_up - self.sv_start_c) * u,
                        ThermalPhase::RampUp,
                    )
                } else if t < e2 {
                    (mid_up, ThermalPhase::DwellUp)
                } else if t < e3 {
                    let u = (t - e2) / half_pos;
                    (
                        mid_up + (self.peak_temp_c - mid_up) * u,
                        ThermalPhase::RampUp,
                    )
                } else if t < e4 {
                    (self.peak_temp_c, ThermalPhase::PeakHold)
                } else if t < e5 {
                    let u = (t - e4) / half_neg;
                    (
                        self.peak_temp_c + (mid_dn - self.peak_temp_c) * u,
                        ThermalPhase::RampDown,
                    )
                } else if t < e6 {
                    (mid_dn, ThermalPhase::DwellDown)
                } else if t < e7 {
                    let u = (t - e6) / half_neg;
                    (
                        mid_dn + (self.sv_end_c - mid_dn) * u,
                        ThermalPhase::RampDown,
                    )
                } else if t < e8 {
                    (self.sv_end_c, ThermalPhase::EndHold)
                } else {
                    (self.sv_end_c, ThermalPhase::Complete)
                }
            }
            ThermalSlopeShape::XdevsCycle => {
                let half_neg = 0.5 * t_neg;
                let base = self.sv_start_c;
                let e0 = t_start;
                let e1 = e0 + half_neg;
                let e2 = e1 + t_hold;
                let e3 = e2 + t_pos;
                let e4 = e3 + t_hold;
                let e5 = e4 + half_neg;
                let e6 = e5 + t_end;

                if t <= e0 {
                    (base, ThermalPhase::StartHold)
                } else if t < e1 {
                    let u = (t - e0) / half_neg;
                    (base + (self.min_temp_c - base) * u, ThermalPhase::RampDown)
                } else if t < e2 {
                    (self.min_temp_c, ThermalPhase::MinHold)
                } else if t < e3 {
                    let u = (t - e2) / t_pos;
                    (
                        self.min_temp_c + (self.peak_temp_c - self.min_temp_c) * u,
                        ThermalPhase::RampUp,
                    )
                } else if t < e4 {
                    (self.peak_temp_c, ThermalPhase::PeakHold)
                } else if t < e5 {
                    let u = (t - e4) / half_neg;
                    (
                        self.peak_temp_c + (self.sv_end_c - self.peak_temp_c) * u,
                        ThermalPhase::RampDown,
                    )
                } else if t < e6 {
                    (self.sv_end_c, ThermalPhase::EndHold)
                } else {
                    (self.sv_end_c, ThermalPhase::Complete)
                }
            }
            ThermalSlopeShape::DoubleTrapezoid => {
                // T1 (A) -> Ramp T2 (B) -> Hold T2 (C) -> Ramp T3 (D) -> Hold T3 (E)
                // -> Ramp T4 (F) -> Hold T4 (G) -> Ramp T5 (H) -> Hold T5 (I)
                let t_a = t_start;
                let t_b = t_pos;
                let t_c = t_hold;
                let t_d = t_neg;
                let t_e = self.seg_s(self.dt_hold_base2_e, 0.0);
                let t_f = self.seg_s(self.dt_ramp_up2_f, 0.5);
                let t_g = self.seg_s(self.dt_hold_peak2_g, 0.0);
                let t_h = self.seg_s(self.dt_ramp_down2_h, 0.5);
                let t_i = t_end;

                let e0 = t_a;
                let e1 = e0 + t_b;
                let e2 = e1 + t_c;
                let e3 = e2 + t_d;
                let e4 = e3 + t_e;
                let e5 = e4 + t_f;
                let e6 = e5 + t_g;
                let e7 = e6 + t_h;
                let e8 = e7 + t_i;

                let t1 = self.sv_start_c;
                let t2 = self.peak_temp_c;
                let t3 = self.t3_base2_c;
                let t4 = self.t4_peak2_c;
                let t5 = self.t5_base3_c;

                if t <= e0 {
                    (t1, ThermalPhase::StartHold)
                } else if t < e1 {
                    let u = (t - e0) / t_b;
                    (t1 + (t2 - t1) * u, ThermalPhase::RampUp)
                } else if t < e2 {
                    (t2, ThermalPhase::PeakHold)
                } else if t < e3 {
                    let u = (t - e2) / t_d;
                    (t2 + (t3 - t2) * u, ThermalPhase::RampDown)
                } else if t < e4 {
                    (t3, ThermalPhase::Base2Hold)
                } else if t < e5 {
                    let u = (t - e4) / t_f;
                    (t3 + (t4 - t3) * u, ThermalPhase::RampUp)
                } else if t < e6 {
                    (t4, ThermalPhase::Peak2Hold)
                } else if t < e7 {
                    let u = (t - e6) / t_h;
                    (t4 + (t5 - t4) * u, ThermalPhase::RampDown)
                } else if t < e8 {
                    (t5, ThermalPhase::EndHold)
                } else {
                    (t5, ThermalPhase::Complete)
                }
            }
            ThermalSlopeShape::StaticPoint => {
                if t < self.total_duration_s() {
                    (self.sv_start_c, ThermalPhase::StaticHold)
                } else {
                    (self.sv_start_c, ThermalPhase::Complete)
                }
            }
            ThermalSlopeShape::StepPoint => {
                let e0 = t_start;
                let e1 = e0 + t_hold;
                if t < e0 {
                    (self.sv_start_c, ThermalPhase::Step1Hold)
                } else if t < e1 {
                    (self.peak_temp_c, ThermalPhase::Step2Hold)
                } else {
                    (self.peak_temp_c, ThermalPhase::Complete)
                }
            }
        }
    }

    /// Generates `(elapsed_hours, sv_temp_c)` preview samples across the full profile.
    pub fn preview_trajectory(&self, num_points: usize) -> Vec<(f64, f64)> {
        let n = num_points.max(2);
        let total = self.total_duration_s();
        (0..n)
            .map(|i| {
                let t = total * (i as f64) / ((n - 1) as f64);
                let (sv, _) = self.evaluate_at(t);
                (t / 3600.0, sv)
            })
            .collect()
    }

    /// Converts all segment duration values (`A..I`, etc.) when switching between time units
    /// (`Seconds`, `Minutes`, `Hours`). For example, `1.0 h` -> `60.0 min` -> `3600.0 s`.
    pub fn convert_duration_unit(&mut self, new_unit: ThermalDurationUnit) {
        if self.duration_unit == new_unit {
            return;
        }
        if let (Some(old_s), Some(new_s)) = (
            self.duration_unit.seconds_per_unit(),
            new_unit.seconds_per_unit(),
        ) {
            let factor = old_s / new_s;
            self.time_start_h *= factor;
            self.slope_pos_h *= factor;
            self.slope_neg_h *= factor;
            self.time_dwell_h *= factor;
            self.time_hold_h *= factor;
            self.time_end_h *= factor;
            self.dt_hold_base2_e *= factor;
            self.dt_ramp_up2_f *= factor;
            self.dt_hold_peak2_g *= factor;
            self.dt_ramp_down2_h *= factor;
        }
        self.duration_unit = new_unit;
    }

    /// Loads the operator-specified default parameters for the **Double Trapezoid** algorithm:
    /// `T1 = T3 = T5 = +23.0 °C`, `T2 = +28.0 °C`, `T4 = +18.0 °C`,
    /// `A = I = 4 h`, `B = D = F = H = 8 h`, `C = E = G = 2 h`, scaled to the active time unit.
    pub fn load_double_trapezoid_default(&mut self) {
        self.shape = ThermalSlopeShape::DoubleTrapezoid;
        self.sv_start_c = 23.0;
        self.peak_temp_c = 28.0;
        self.t3_base2_c = 23.0;
        self.t4_peak2_c = 18.0;
        self.t5_base3_c = 23.0;
        self.sv_end_c = 23.0;
        let scale_from_hours = match self.duration_unit {
            ThermalDurationUnit::Hours => 1.0,
            ThermalDurationUnit::Minutes => 60.0,
            ThermalDurationUnit::Seconds => 3600.0,
            ThermalDurationUnit::Samples => 3600.0 / self.sample_period_s.max(0.5),
        };
        self.time_start_h = 4.0 * scale_from_hours; // A
        self.slope_pos_h = 8.0 * scale_from_hours; // B
        self.time_hold_h = 2.0 * scale_from_hours; // C
        self.slope_neg_h = 8.0 * scale_from_hours; // D
        self.dt_hold_base2_e = 2.0 * scale_from_hours; // E
        self.dt_ramp_up2_f = 8.0 * scale_from_hours; // F
        self.dt_hold_peak2_g = 2.0 * scale_from_hours; // G
        self.dt_ramp_down2_h = 8.0 * scale_from_hours; // H
        self.time_end_h = 4.0 * scale_from_hours; // I
    }

    /// Returns exact segment boundary coordinates and labels for annotating the Planned SV chart.
    pub fn annotated_segments(&self) -> Vec<ThermalSegmentAnnotation> {
        let mut out = Vec::new();
        let u = self.duration_unit.suffix();
        let mut push_seg = |t0_s: f64,
                            dt_s: f64,
                            v0: f64,
                            v1: f64,
                            seg_name: &str,
                            raw_val: f64,
                            vertex_lbl: &str| {
            let t1_s = t0_s + dt_s;
            out.push(ThermalSegmentAnnotation {
                t_start_h: t0_s / 3600.0,
                t_end_h: t1_s / 3600.0,
                temp_start_c: v0,
                temp_end_c: v1,
                seg_label: format!("{seg_name} ({raw_val:.2}{u})"),
                vertex_label: vertex_lbl.to_string(),
            });
            t1_s
        };

        let t_start = self.seg_s(self.time_start_h, 0.0);
        let t_pos = self.seg_s(self.slope_pos_h, 0.5);
        let t_neg = self.seg_s(self.slope_neg_h, 0.5);
        let t_hold = self.seg_s(self.time_hold_h, 0.0);
        let t_end = self.seg_s(self.time_end_h, 0.0);

        match self.shape {
            ThermalSlopeShape::DoubleTrapezoid => {
                let mut t = 0.0;
                t = push_seg(
                    t,
                    t_start,
                    self.sv_start_c,
                    self.sv_start_c,
                    "A",
                    self.time_start_h,
                    &format!("T1={:.1}°C", self.sv_start_c),
                );
                t = push_seg(
                    t,
                    t_pos,
                    self.sv_start_c,
                    self.peak_temp_c,
                    "B",
                    self.slope_pos_h,
                    "",
                );
                t = push_seg(
                    t,
                    t_hold,
                    self.peak_temp_c,
                    self.peak_temp_c,
                    "C",
                    self.time_hold_h,
                    &format!("T2={:.1}°C", self.peak_temp_c),
                );
                t = push_seg(
                    t,
                    t_neg,
                    self.peak_temp_c,
                    self.t3_base2_c,
                    "D",
                    self.slope_neg_h,
                    "",
                );
                t = push_seg(
                    t,
                    self.seg_s(self.dt_hold_base2_e, 0.0),
                    self.t3_base2_c,
                    self.t3_base2_c,
                    "E",
                    self.dt_hold_base2_e,
                    &format!("T3={:.1}°C", self.t3_base2_c),
                );
                t = push_seg(
                    t,
                    self.seg_s(self.dt_ramp_up2_f, 0.5),
                    self.t3_base2_c,
                    self.t4_peak2_c,
                    "F",
                    self.dt_ramp_up2_f,
                    "",
                );
                t = push_seg(
                    t,
                    self.seg_s(self.dt_hold_peak2_g, 0.0),
                    self.t4_peak2_c,
                    self.t4_peak2_c,
                    "G",
                    self.dt_hold_peak2_g,
                    &format!("T4={:.1}°C", self.t4_peak2_c),
                );
                t = push_seg(
                    t,
                    self.seg_s(self.dt_ramp_down2_h, 0.5),
                    self.t4_peak2_c,
                    self.t5_base3_c,
                    "H",
                    self.dt_ramp_down2_h,
                    "",
                );
                let _ = push_seg(
                    t,
                    t_end,
                    self.t5_base3_c,
                    self.t5_base3_c,
                    "I",
                    self.time_end_h,
                    &format!("T5={:.1}°C", self.t5_base3_c),
                );
            }
            ThermalSlopeShape::StepPoint => {
                let t = push_seg(
                    0.0,
                    t_start,
                    self.sv_start_c,
                    self.sv_start_c,
                    "X",
                    self.time_start_h,
                    &format!("T1={:.1}°C", self.sv_start_c),
                );
                let _ = push_seg(
                    t,
                    t_hold,
                    self.peak_temp_c,
                    self.peak_temp_c,
                    "Y",
                    self.time_hold_h,
                    &format!("T2={:.1}°C", self.peak_temp_c),
                );
            }
            ThermalSlopeShape::StaticPoint => {
                let _ = push_seg(
                    0.0,
                    self.total_duration_s(),
                    self.sv_start_c,
                    self.sv_start_c,
                    "Hold",
                    self.time_start_h,
                    &format!("T1={:.1}°C", self.sv_start_c),
                );
            }
            _ => {
                let mut t = 0.0;
                t = push_seg(
                    t,
                    t_start,
                    self.sv_start_c,
                    self.sv_start_c,
                    "Start",
                    self.time_start_h,
                    &format!("T1={:.1}°C", self.sv_start_c),
                );
                t = push_seg(
                    t,
                    t_pos,
                    self.sv_start_c,
                    self.peak_temp_c,
                    "Ramp+",
                    self.slope_pos_h,
                    "",
                );
                t = push_seg(
                    t,
                    t_hold,
                    self.peak_temp_c,
                    self.peak_temp_c,
                    "Peak",
                    self.time_hold_h,
                    &format!("T_pk={:.1}°C", self.peak_temp_c),
                );
                t = push_seg(
                    t,
                    t_neg,
                    self.peak_temp_c,
                    self.sv_end_c,
                    "Ramp-",
                    self.slope_neg_h,
                    "",
                );
                let _ = push_seg(
                    t,
                    t_end,
                    self.sv_end_c,
                    self.sv_end_c,
                    "End",
                    self.time_end_h,
                    &format!("T_end={:.1}°C", self.sv_end_c),
                );
            }
        }
        out
    }
}

/// Segment boundary and annotation metadata for rendering the Planned SV profile chart.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalSegmentAnnotation {
    pub t_start_h: f64,
    pub t_end_h: f64,
    pub temp_start_c: f64,
    pub temp_end_c: f64,
    pub seg_label: String,
    pub vertex_label: String,
}

/// Live snapshot of an activated Thermal Control instance (A or B) for coherent parallel
/// synchronization with VI-Tracer sweeps and PPA Datalogger sampling.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ThermalLiveSyncSnapshot {
    pub active: bool,
    pub running: bool,
    pub channel_label: String,
    pub sv_temp_c: Option<f64>,
    pub pv_temp_c: Option<f64>,
    pub ref_temp_c: Option<f64>,
    pub tec_current_a: Option<f64>,
    pub phase: Option<ThermalPhase>,
}

fn default_channel_name() -> String {
    "Thermal Control A".to_string()
}

fn default_f1529_channel_configs() -> [ThermometerChannelConfig; 4] {
    ThermometerChannelConfig::default_four_channels()
}

/// Complete configuration for a Pandora-PPA Thermal Control instance (`Thermal Control A` / `B`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ThermalSweepConfig {
    /// Master activation toggle: when `true`, this Thermal Control instance operates in parallel
    /// and coherently with VI-Tracer sweeps and PPA Datalogger sampling.
    #[serde(default)]
    pub active: bool,
    /// Instance label (`"Thermal Control A"` or `"Thermal Control B"`).
    #[serde(default = "default_channel_name")]
    pub channel_name: String,
    pub controller: TecControllerKind,
    pub tec_endpoint: EndpointConfig,
    pub pid: TecPidParams,
    pub limits: TecSafetyLimits,
    pub keithley2510_transducer: Keithley2510Transducer,
    #[serde(default)]
    pub keithley2510_config: Keithley2510Config,
    pub arroyo_sensor: Arroyo5300SensorType,
    #[serde(default)]
    pub arroyo_config: Arroyo5300Config,
    pub fluke1529_enabled: bool,
    pub fluke1529_endpoint: EndpointConfig,
    pub fluke1529_channels: [bool; 4],
    #[serde(default = "default_f1529_channel_configs")]
    pub fluke1529_channel_configs: [ThermometerChannelConfig; 4],
    #[serde(default)]
    pub fluke1529_sampling: Fluke1529SamplingConfig,
    pub ambient_thp_enabled: bool,
    pub reference_sensor: ThermalReferenceSensor,
    pub profile: ThermalSweepProfile,
    pub dut_name: String,
    pub dut_unit: String,
    pub dut_nominal: f64,
    pub t_ref_c: f64,
    pub enable_detrending: bool,
    /// Simulation speed multiplier when `tec_endpoint == EndpointConfig::Simulated`.
    pub sim_speedup: f64,
    /// Simulated DUT linear TC (`ppm/°C`) when running offline simulation.
    pub sim_alpha_ppm_per_c: f64,
    /// Simulated DUT quadratic TC (`ppm/°C²`) when running offline simulation.
    pub sim_beta_ppm_per_c2: f64,
    /// Simulated DUT linear time drift (`ppm/h`) when running offline simulation.
    pub sim_drift_ppm_per_h: f64,
}

impl Default for ThermalSweepConfig {
    fn default() -> Self {
        Self {
            active: false,
            channel_name: default_channel_name(),
            controller: TecControllerKind::Keithley2510,
            tec_endpoint: EndpointConfig::Simulated {
                profile: "keithley2510".into(),
                pad: 25,
            },
            pid: TecPidParams::default(),
            limits: TecSafetyLimits::default(),
            keithley2510_transducer: Keithley2510Transducer::default(),
            keithley2510_config: Keithley2510Config::default(),
            arroyo_sensor: Arroyo5300SensorType::Thermistor,
            arroyo_config: Arroyo5300Config::default(),
            fluke1529_enabled: true,
            fluke1529_endpoint: EndpointConfig::Simulated {
                profile: "fluke1529".into(),
                pad: 17,
            },
            fluke1529_channels: [true, true, false, false],
            fluke1529_channel_configs: ThermometerChannelConfig::default_four_channels(),
            fluke1529_sampling: Fluke1529SamplingConfig::default(),
            ambient_thp_enabled: true,
            reference_sensor: ThermalReferenceSensor::Fluke1529Ch1,
            profile: ThermalSweepProfile::default(),
            dut_name: "10V Precision Reference (DUT)".to_string(),
            dut_unit: "V".to_string(),
            dut_nominal: 10.0,
            t_ref_c: 23.0,
            enable_detrending: false,
            sim_speedup: 1800.0,
            sim_alpha_ppm_per_c: -0.45,
            sim_beta_ppm_per_c2: -0.018,
            sim_drift_ppm_per_h: 0.01,
        }
    }
}

impl ThermalSweepConfig {
    /// Default configuration for the independent second chamber (`Thermal Control B`).
    pub fn default_channel_b() -> Self {
        Self {
            active: false,
            channel_name: "Thermal Control B".to_string(),
            controller: TecControllerKind::Arroyo5300,
            tec_endpoint: EndpointConfig::Simulated {
                profile: "arroyo5300".into(),
                pad: 15,
            },
            fluke1529_endpoint: EndpointConfig::Simulated {
                profile: "fluke1529".into(),
                pad: 18,
            },
            ..Self::default()
        }
    }
}

/// Single logged point from a thermal sweep.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalSweepSample {
    pub index: usize,
    pub timestamp: DateTime<Utc>,
    pub elapsed_s: f64,
    pub phase: ThermalPhase,
    pub sv_temp_c: f64,
    pub pv_temp_c: f64,
    pub tec_current_a: f64,
    pub tec_voltage_v: Option<f64>,
    pub f1529: Fluke1529Reading,
    pub ambient_temp_c: Option<f64>,
    pub ambient_rh_pct: Option<f64>,
    pub ambient_press_hpa: Option<f64>,
    pub dut_value: f64,
    pub dut_ppm: f64,
}

impl ThermalSweepSample {
    /// Returns the measured temperature for the chosen [`ThermalReferenceSensor`], if available.
    pub fn strict_temperature_for(&self, sensor: ThermalReferenceSensor) -> Option<f64> {
        match sensor {
            ThermalReferenceSensor::TecInternal => Some(self.pv_temp_c),
            ThermalReferenceSensor::Fluke1529Ch1 => self.f1529.ch1_c,
            ThermalReferenceSensor::Fluke1529Ch2 => self.f1529.ch2_c,
            ThermalReferenceSensor::Fluke1529Ch3 => self.f1529.ch3_c,
            ThermalReferenceSensor::Fluke1529Ch4 => self.f1529.ch4_c,
            ThermalReferenceSensor::AmbientThp => self.ambient_temp_c,
        }
    }

    /// Returns the chosen reference sensor temperature, falling back to `pv_temp_c` if absent.
    pub fn temperature_for(&self, sensor: ThermalReferenceSensor) -> f64 {
        self.strict_temperature_for(sensor)
            .unwrap_or(self.pv_temp_c)
    }
}

/// Complete `tckit`-compatible TC analysis result computed over a thermal sweep.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ThermalTcAnalysis {
    pub reference_sensor: ThermalReferenceSensor,
    pub sample_count: usize,
    pub detrended: bool,
    pub drift_ppm_total: f64,
    pub t_ref_c: f64,
    pub t_min_c: f64,
    pub t_max_c: f64,
    pub t_span_c: f64,
    pub ppm_min: f64,
    pub ppm_max: f64,
    pub ppm_span: f64,
    /// Box-method TC: `(ppm_max - ppm_min) / (t_max - t_min)` in `ppm/°C`.
    pub box_tc_ppm_per_c: f64,
    /// 1st-order linear fit `ppm(T) = c0 + alpha * (T - t_ref)`.
    pub linear_c0_ppm: f64,
    pub linear_alpha_ppm_per_c: f64,
    pub linear_r2: f64,
    /// 2nd-order quadratic fit `ppm(T) = c0 + alpha * (T - t_ref) + beta * (T - t_ref)^2`.
    pub quad_c0_ppm: f64,
    pub quad_alpha_ppm_per_c: f64,
    pub quad_beta_ppm_per_c2: f64,
    pub quad_r2: f64,
    /// Turnover temperature `T0 = t_ref - alpha / (2 * beta)` when `|beta| > 1e-9`.
    pub turnover_temp_c: Option<f64>,
    /// Ramp-up minus ramp-down hysteresis at mid-span temperature (`ppm`).
    pub hysteresis_mid_ppm: Option<f64>,
    /// Processed `(ref_temp_c, dut_ppm, phase)` tuples (detrended when enabled).
    pub points: Vec<(f64, f64, ThermalPhase)>,
    /// Evaluated quadratic curve `(T, ppm)` across `[t_min_c, t_max_c]`.
    pub quad_curve: Vec<(f64, f64)>,
    /// Evaluated linear curve `(T, ppm)` across `[t_min_c, t_max_c]`.
    pub linear_curve: Vec<(f64, f64)>,
}

fn median_slice(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    let mut v = vals.to_vec();
    v.sort_by(|a, b| a.total_cmp(b));
    let mid = v.len() / 2;
    if v.len() % 2 == 1 {
        v[mid]
    } else {
        0.5 * (v[mid - 1] + v[mid])
    }
}

/// Solves a 3x3 linear system `A x = b` via Gaussian elimination with partial pivoting.
fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut pivot_row = col;
        let mut max_val = a[col][col].abs();
        for (r, row) in a.iter().enumerate().skip(col + 1) {
            if row[col].abs() > max_val {
                max_val = row[col].abs();
                pivot_row = r;
            }
        }
        if max_val < 1e-18 {
            return None;
        }
        a.swap(col, pivot_row);
        b.swap(col, pivot_row);
        let pivot = a[col][col];
        for r in (col + 1)..3 {
            let factor = a[r][col] / pivot;
            for c in col..3 {
                a[r][c] -= factor * a[col][c];
            }
            b[r] -= factor * b[col];
        }
    }
    let mut x = [0.0; 3];
    for r in (0..3).rev() {
        let mut sum = b[r];
        for c in (r + 1)..3 {
            sum -= a[r][c] * x[c];
        }
        x[r] = sum / a[r][r];
    }
    if x.iter().all(|v| v.is_finite()) {
        Some(x)
    } else {
        None
    }
}

/// Computes `tckit`-compatible TC analysis (Box Method, 1st-order Linear, 2nd-order Quadratic,
/// Hysteresis, and optional linear time-drift detrending) using the chosen `reference_sensor`.
pub fn analyze_thermal_sweep(
    samples: &[ThermalSweepSample],
    reference_sensor: ThermalReferenceSensor,
    t_ref_c: f64,
    enable_detrending: bool,
) -> Option<ThermalTcAnalysis> {
    if samples.len() < 3 {
        return None;
    }

    let raw_ppm: Vec<f64> = samples.iter().map(|s| s.dut_ppm).collect();
    let n = raw_ppm.len();
    let win = (n / 10).clamp(1, 32);
    let start_med = median_slice(&raw_ppm[..win]);
    let end_med = median_slice(&raw_ppm[n.saturating_sub(win)..]);
    let drift_total = end_med - start_med;
    let drift_per_idx = if enable_detrending && n > 1 {
        drift_total / ((n - 1) as f64)
    } else {
        0.0
    };

    let mut points = Vec::with_capacity(n);
    let mut t_min = f64::INFINITY;
    let mut t_max = f64::NEG_INFINITY;
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;

    for (i, s) in samples.iter().enumerate() {
        let temp = s.temperature_for(reference_sensor);
        let y = s.dut_ppm - drift_per_idx * (i as f64);
        if !temp.is_finite() || !y.is_finite() {
            continue;
        }
        t_min = t_min.min(temp);
        t_max = t_max.max(temp);
        y_min = y_min.min(y);
        y_max = y_max.max(y);
        points.push((temp, y, s.phase));
    }

    if points.len() < 3 {
        return None;
    }

    let t_span = (t_max - t_min).max(1e-9);
    let y_span = y_max - y_min;
    let box_tc = y_span / t_span;

    // Centered variable x = T - t_ref_c for numerical conditioning
    let m = points.len() as f64;
    let mut s_x = 0.0;
    let mut s_x2 = 0.0;
    let mut s_x3 = 0.0;
    let mut s_x4 = 0.0;
    let mut s_y = 0.0;
    let mut s_xy = 0.0;
    let mut s_x2y = 0.0;

    for &(t, y, _) in &points {
        let x = t - t_ref_c;
        let x2 = x * x;
        s_x += x;
        s_x2 += x2;
        s_x3 += x2 * x;
        s_x4 += x2 * x2;
        s_y += y;
        s_xy += x * y;
        s_x2y += x2 * y;
    }

    let y_mean = s_y / m;
    let ss_tot: f64 = points.iter().map(|&(_, y, _)| (y - y_mean).powi(2)).sum();

    // Linear OLS: y = c0 + alpha * x
    let denom_lin = m * s_x2 - s_x * s_x;
    let (linear_c0, linear_alpha) = if denom_lin.abs() > 1e-18 {
        let alpha = (m * s_xy - s_x * s_y) / denom_lin;
        let c0 = (s_y - alpha * s_x) / m;
        (c0, alpha)
    } else {
        (y_mean, 0.0)
    };
    let ss_res_lin: f64 = points
        .iter()
        .map(|&(t, y, _)| {
            let x = t - t_ref_c;
            (y - (linear_c0 + linear_alpha * x)).powi(2)
        })
        .sum();
    let linear_r2 = if ss_tot > 1e-18 {
        (1.0 - ss_res_lin / ss_tot).clamp(0.0, 1.0)
    } else {
        1.0
    };

    // Quadratic OLS: y = c0 + alpha * x + beta * x^2
    let (quad_c0, quad_alpha, quad_beta) = solve_3x3(
        [[m, s_x, s_x2], [s_x, s_x2, s_x3], [s_x2, s_x3, s_x4]],
        [s_y, s_xy, s_x2y],
    )
    .map(|c| (c[0], c[1], c[2]))
    .unwrap_or((linear_c0, linear_alpha, 0.0));

    let ss_res_quad: f64 = points
        .iter()
        .map(|&(t, y, _)| {
            let x = t - t_ref_c;
            (y - (quad_c0 + quad_alpha * x + quad_beta * x * x)).powi(2)
        })
        .sum();
    let quad_r2 = if ss_tot > 1e-18 {
        (1.0 - ss_res_quad / ss_tot).clamp(0.0, 1.0)
    } else {
        1.0
    };

    let turnover_temp_c = if quad_beta.abs() > 1e-9 {
        Some(t_ref_c - quad_alpha / (2.0 * quad_beta))
    } else {
        None
    };

    // Mid-span hysteresis between RampUp and RampDown points within +/- 15% of mid temperature
    let t_mid = 0.5 * (t_min + t_max);
    let band = (0.15 * t_span).max(0.25);
    let up_mid: Vec<f64> = points
        .iter()
        .filter(|&&(t, _, ph)| ph.is_ramp_up() && (t - t_mid).abs() <= band)
        .map(|&(_, y, _)| y)
        .collect();
    let dn_mid: Vec<f64> = points
        .iter()
        .filter(|&&(t, _, ph)| ph.is_ramp_down() && (t - t_mid).abs() <= band)
        .map(|&(_, y, _)| y)
        .collect();
    let hysteresis_mid_ppm = if !up_mid.is_empty() && !dn_mid.is_empty() {
        Some(median_slice(&up_mid) - median_slice(&dn_mid))
    } else {
        None
    };

    // Curves for plotting
    let curve_n = 80usize;
    let quad_curve: Vec<(f64, f64)> = (0..curve_n)
        .map(|i| {
            let t = t_min + t_span * (i as f64) / ((curve_n - 1) as f64);
            let x = t - t_ref_c;
            (t, quad_c0 + quad_alpha * x + quad_beta * x * x)
        })
        .collect();
    let linear_curve = vec![
        (t_min, linear_c0 + linear_alpha * (t_min - t_ref_c)),
        (t_max, linear_c0 + linear_alpha * (t_max - t_ref_c)),
    ];

    Some(ThermalTcAnalysis {
        reference_sensor,
        sample_count: points.len(),
        detrended: enable_detrending,
        drift_ppm_total: drift_total,
        t_ref_c,
        t_min_c: t_min,
        t_max_c: t_max,
        t_span_c: t_span,
        ppm_min: y_min,
        ppm_max: y_max,
        ppm_span: y_span,
        box_tc_ppm_per_c: box_tc,
        linear_c0_ppm: linear_c0,
        linear_alpha_ppm_per_c: linear_alpha,
        linear_r2,
        quad_c0_ppm: quad_c0,
        quad_alpha_ppm_per_c: quad_alpha,
        quad_beta_ppm_per_c2: quad_beta,
        quad_r2,
        turnover_temp_c,
        hysteresis_mid_ppm,
        points,
        quad_curve,
        linear_curve,
    })
}

/// Exports thermal sweep samples to a `teckit`-compatible semicolon-delimited `.dsv` file.
pub fn export_thermal_dsv(
    samples: &[ThermalSweepSample],
    cfg: &ThermalSweepConfig,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let mut out = String::with_capacity(samples.len() * 140 + 512);
    out.push_str("# Pandora-PPA Thermal Sweep DSV (teckit-compatible)\n");
    out.push_str(&format!(
        "# dut={};nominal={:.9};unit={};controller={};ref_sensor={}\n",
        cfg.dut_name.replace(';', ","),
        cfg.dut_nominal,
        cfg.dut_unit,
        cfg.controller.short_label(),
        cfg.reference_sensor.short_label()
    ));
    out.push_str("date;elapsed_s;phase;sv_temp;pv_temp;tec_curr;f1529_ch1;f1529_ch2;f1529_ch3;f1529_ch4;amb_temp;amb_rh;amb_press;dut_value;dut_ppm;ref_temp\n");
    for s in samples {
        let fmt_opt = |v: Option<f64>| {
            v.map(|x| format!("{x:.5}"))
                .unwrap_or_else(|| "NaN".to_string())
        };
        let ref_t = s.temperature_for(cfg.reference_sensor);
        out.push_str(&format!(
            "{};{:.2};{};{:.4};{:.4};{:.4};{};{};{};{};{};{};{};{:.9};{:.5};{:.5}\n",
            s.timestamp.format("%d/%m/%Y-%H:%M:%S"),
            s.elapsed_s,
            s.phase.label(),
            s.sv_temp_c,
            s.pv_temp_c,
            s.tec_current_a,
            fmt_opt(s.f1529.ch1_c),
            fmt_opt(s.f1529.ch2_c),
            fmt_opt(s.f1529.ch3_c),
            fmt_opt(s.f1529.ch4_c),
            fmt_opt(s.ambient_temp_c),
            fmt_opt(s.ambient_rh_pct),
            fmt_opt(s.ambient_press_hpa),
            s.dut_value,
            s.dut_ppm,
            ref_t
        ));
    }
    std::fs::write(path, out).map_err(|e| e.to_string())
}

/// Parses a `teckit`-compatible Pandora-PPA `.dsv` file back into [`ThermalSweepSample`] rows.
pub fn parse_thermal_dsv(text: &str) -> Result<Vec<ThermalSweepSample>, String> {
    let mut out = Vec::new();
    for (line_no, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("date;") {
            continue;
        }
        let cols: Vec<&str> = line.split(';').collect();
        if cols.len() < 15 {
            return Err(format!(
                "DSV line {} has {} columns (expected >= 15)",
                line_no + 1,
                cols.len()
            ));
        }
        let parse_f = |s: &str| s.trim().parse::<f64>().ok().filter(|v| v.is_finite());
        let elapsed_s = parse_f(cols[1]).unwrap_or(out.len() as f64);
        let phase = match cols[2].trim() {
            "START_HOLD" => ThermalPhase::StartHold,
            "RAMP_UP" => ThermalPhase::RampUp,
            "DWELL_UP" => ThermalPhase::DwellUp,
            "PEAK_HOLD" => ThermalPhase::PeakHold,
            "RAMP_DOWN" => ThermalPhase::RampDown,
            "DWELL_DOWN" => ThermalPhase::DwellDown,
            "MIN_HOLD" => ThermalPhase::MinHold,
            "END_HOLD" => ThermalPhase::EndHold,
            _ => ThermalPhase::Complete,
        };
        out.push(ThermalSweepSample {
            index: out.len(),
            timestamp: Utc::now(),
            elapsed_s,
            phase,
            sv_temp_c: parse_f(cols[3]).unwrap_or(23.0),
            pv_temp_c: parse_f(cols[4]).unwrap_or(23.0),
            tec_current_a: parse_f(cols[5]).unwrap_or(0.0),
            tec_voltage_v: None,
            f1529: Fluke1529Reading {
                ch1_c: parse_f(cols[6]),
                ch2_c: parse_f(cols[7]),
                ch3_c: parse_f(cols[8]),
                ch4_c: parse_f(cols[9]),
            },
            ambient_temp_c: parse_f(cols[10]),
            ambient_rh_pct: parse_f(cols[11]),
            ambient_press_hpa: parse_f(cols[12]),
            dut_value: parse_f(cols[13]).unwrap_or(0.0),
            dut_ppm: parse_f(cols[14]).unwrap_or(0.0),
        });
    }
    Ok(out)
}

fn draw_rect(
    layer: &PdfLayerReference,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    fill: Option<(f32, f32, f32)>,
    stroke: Option<((f32, f32, f32), f32)>,
) {
    let pts = vec![
        (Point::new(Mm(x), Mm(y)), false),
        (Point::new(Mm(x + w), Mm(y)), false),
        (Point::new(Mm(x + w), Mm(y + h)), false),
        (Point::new(Mm(x), Mm(y + h)), false),
    ];
    let mode = match (fill, stroke) {
        (Some(_), Some(_)) => PaintMode::FillStroke,
        (Some(_), None) => PaintMode::Fill,
        (None, Some(_)) => PaintMode::Stroke,
        (None, None) => return,
    };
    if let Some((r, g, b)) = fill {
        layer.set_fill_color(Color::Rgb(Rgb::new(r, g, b, None)));
    }
    if let Some(((r, g, b), width_pt)) = stroke {
        layer.set_outline_color(Color::Rgb(Rgb::new(r, g, b, None)));
        layer.set_outline_thickness(width_pt);
    }
    layer.add_polygon(Polygon {
        rings: vec![pts],
        mode,
        winding_order: WindingOrder::NonZero,
    });
}

fn draw_polyline(
    layer: &PdfLayerReference,
    pts: &[(f32, f32)],
    rgb: (f32, f32, f32),
    thickness_pt: f32,
) {
    if pts.len() < 2 {
        return;
    }
    layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
    layer.set_outline_thickness(thickness_pt);
    layer.add_line(Line {
        points: pts
            .iter()
            .map(|&(x, y)| (Point::new(Mm(x), Mm(y)), false))
            .collect(),
        is_closed: false,
    });
}

/// Generates a `tckit`-style Landscape A4 vector PDF report containing TC summary metrics,
/// time-series temperature + DUT plot, and TC hysteresis + quadratic fit curve with Box-Method overlay.
pub fn write_thermal_tc_pdf_report(
    samples: &[ThermalSweepSample],
    analysis: &ThermalTcAnalysis,
    cfg: &ThermalSweepConfig,
    path: &Path,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora-PPA Thermal Sweep & TC Characterization Report",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font_reg = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_TTF))
        .map_err(|e| format!("PDF font error: {e}"))?;
    let font_bold = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_BOLD_TTF))
        .map_err(|e| format!("PDF bold font error: {e}"))?;
    let font_mono = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| format!("PDF mono font error: {e}"))?;

    let layer = doc.get_page(page1).get_layer(layer1);

    // Header banner
    draw_rect(
        &layer,
        12.0,
        186.0,
        273.0,
        14.0,
        Some((0.07, 0.13, 0.22)),
        None,
    );
    crate::report::draw_pandora_pdf_mark(&layer, 14.5, 188.2, 9.6);
    layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
    layer.use_text(
        "PANDORA-PPA — THERMAL SWEEP & TEMPERATURE COEFFICIENT (TC) REPORT",
        12.0,
        Mm(26.5),
        Mm(194.2),
        &font_bold,
    );
    layer.use_text(
        format!(
            "DUT: {} ({:.6} {})  |  Controller: {}  |  Ref Sensor: {}  |  Samples: {}",
            cfg.dut_name,
            cfg.dut_nominal,
            cfg.dut_unit,
            cfg.controller.short_label(),
            analysis.reference_sensor.label(),
            analysis.sample_count
        ),
        8.2,
        Mm(16.0),
        Mm(188.6),
        &font_reg,
    );

    // Summary metrics box
    draw_rect(
        &layer,
        12.0,
        152.0,
        273.0,
        30.0,
        Some((0.96, 0.97, 0.99)),
        Some(((0.75, 0.80, 0.86), 0.6)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.20, None)));
    layer.use_text(
        format!(
            "Box-Method TC: {:+.4} ppm/°C   |   Temp Span: {:.3} .. {:.3} °C (ΔT = {:.3} °C)   |   Peak-to-Peak: {:.4} ppm",
            analysis.box_tc_ppm_per_c,
            analysis.t_min_c,
            analysis.t_max_c,
            analysis.t_span_c,
            analysis.ppm_span
        ),
        9.0,
        Mm(16.0),
        Mm(174.5),
        &font_bold,
    );
    layer.use_text(
        format!(
            "Linear Fit (T_ref={:.1} °C): α₁ = {:+.4} ppm/°C  (R² = {:.5})   |   Detrended: {} (Δdrift = {:+.4} ppm)",
            analysis.t_ref_c,
            analysis.linear_alpha_ppm_per_c,
            analysis.linear_r2,
            if analysis.detrended { "YES" } else { "NO" },
            analysis.drift_ppm_total
        ),
        8.3,
        Mm(16.0),
        Mm(166.0),
        &font_mono,
    );
    let t0_str = analysis
        .turnover_temp_c
        .map(|t0| format!("{t0:.2} °C"))
        .unwrap_or_else(|| "N/A".into());
    let hyst_str = analysis
        .hysteresis_mid_ppm
        .map(|h| format!("{h:+.4} ppm"))
        .unwrap_or_else(|| "N/A".into());
    layer.use_text(
        format!(
            "Quadratic Fit: α = {:+.4} ppm/°C, β = {:+.5} ppm/°C²  (R² = {:.5})  |  Turnover T₀: {}  |  Mid Hysteresis: {}",
            analysis.quad_alpha_ppm_per_c,
            analysis.quad_beta_ppm_per_c2,
            analysis.quad_r2,
            t0_str,
            hyst_str
        ),
        8.3,
        Mm(16.0),
        Mm(157.5),
        &font_mono,
    );

    // Left Plot: Time Series (Temperature + DUT ppm vs Elapsed Hours)
    let lx = 18.0f32;
    let ly = 26.0f32;
    let lw = 122.0f32;
    let lh = 114.0f32;
    draw_rect(
        &layer,
        lx,
        ly,
        lw,
        lh,
        Some((1.0, 1.0, 1.0)),
        Some(((0.35, 0.40, 0.48), 0.7)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.20, None)));
    layer.use_text(
        "Time Series: Software SV & Ref Temp (blue/orange) vs DUT ppm (teal)",
        8.0,
        Mm(lx),
        Mm(ly + lh + 3.0),
        &font_bold,
    );
    let max_h = samples
        .last()
        .map(|s| (s.elapsed_s / 3600.0).max(1e-4))
        .unwrap_or(1.0);
    let t_pad = (analysis.t_span_c * 0.1).max(0.5);
    let t_lo = analysis.t_min_c - t_pad;
    let t_hi = analysis.t_max_c + t_pad;
    let y_pad = (analysis.ppm_span * 0.12).max(0.2);
    let y_lo = analysis.ppm_min - y_pad;
    let y_hi = analysis.ppm_max + y_pad;

    let sv_pts: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let x = lx + ((s.elapsed_s / 3600.0) / max_h) as f32 * lw;
            let y = ly + ((s.sv_temp_c - t_lo) / (t_hi - t_lo)) as f32 * lh;
            (x, y.clamp(ly, ly + lh))
        })
        .collect();
    let ref_pts: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let x = lx + ((s.elapsed_s / 3600.0) / max_h) as f32 * lw;
            let rt = s.temperature_for(analysis.reference_sensor);
            let y = ly + ((rt - t_lo) / (t_hi - t_lo)) as f32 * lh;
            (x, y.clamp(ly, ly + lh))
        })
        .collect();
    let dut_pts: Vec<(f32, f32)> = samples
        .iter()
        .map(|s| {
            let x = lx + ((s.elapsed_s / 3600.0) / max_h) as f32 * lw;
            let y = ly + ((s.dut_ppm - y_lo) / (y_hi - y_lo)) as f32 * lh;
            (x, y.clamp(ly, ly + lh))
        })
        .collect();
    draw_polyline(&layer, &sv_pts, (0.20, 0.45, 0.85), 0.9);
    draw_polyline(&layer, &ref_pts, (0.90, 0.45, 0.10), 1.1);
    draw_polyline(&layer, &dut_pts, (0.05, 0.58, 0.50), 1.1);

    // Right Plot: tckit-style DUT ppm vs Reference Temperature + Quadratic Fit + Box Method
    let rx = 158.0f32;
    let ry = 26.0f32;
    let rw = 122.0f32;
    let rh = 114.0f32;
    draw_rect(
        &layer,
        rx,
        ry,
        rw,
        rh,
        Some((1.0, 1.0, 1.0)),
        Some(((0.35, 0.40, 0.48), 0.7)),
    );
    layer.set_fill_color(Color::Rgb(Rgb::new(0.10, 0.14, 0.20, None)));
    layer.use_text(
        "TC Curve (tckit style): DUT ppm vs Reference Temp (Quadratic Fit & Box)",
        8.0,
        Mm(rx),
        Mm(ry + rh + 3.0),
        &font_bold,
    );
    let map_tc = |t: f64, y: f64| -> (f32, f32) {
        let px = rx + ((t - t_lo) / (t_hi - t_lo)) as f32 * rw;
        let py = ry + ((y - y_lo) / (y_hi - y_lo)) as f32 * rh;
        (px.clamp(rx, rx + rw), py.clamp(ry, ry + rh))
    };

    // Box-method bounding rectangle
    let (bx0, by0) = map_tc(analysis.t_min_c, analysis.ppm_min);
    let (bx1, by1) = map_tc(analysis.t_max_c, analysis.ppm_max);
    draw_rect(
        &layer,
        bx0,
        by0,
        (bx1 - bx0).max(0.5),
        (by1 - by0).max(0.5),
        None,
        Some(((0.75, 0.20, 0.20), 0.8)),
    );

    // Measured hysteresis loop
    let trace_pts: Vec<(f32, f32)> = analysis
        .points
        .iter()
        .map(|&(t, y, _)| map_tc(t, y))
        .collect();
    draw_polyline(&layer, &trace_pts, (0.15, 0.48, 0.78), 0.9);

    // Quadratic regression fit overlay
    let fit_pts: Vec<(f32, f32)> = analysis
        .quad_curve
        .iter()
        .map(|&(t, y)| map_tc(t, y))
        .collect();
    draw_polyline(&layer, &fit_pts, (0.85, 0.12, 0.12), 1.4);

    // Axis captions
    layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.30, 0.36, None)));
    layer.use_text(
        format!("Elapsed Time: 0.0 .. {:.2} h", max_h),
        7.5,
        Mm(lx),
        Mm(ly - 5.5),
        &font_reg,
    );
    layer.use_text(
        format!(
            "Reference Temp ({}): {:.2} .. {:.2} °C   |   DUT: {:+.3} .. {:+.3} ppm",
            analysis.reference_sensor.short_label(),
            analysis.t_min_c,
            analysis.t_max_c,
            analysis.ppm_min,
            analysis.ppm_max
        ),
        7.5,
        Mm(rx),
        Mm(ry - 5.5),
        &font_reg,
    );

    let file = File::create(path).map_err(|e| e.to_string())?;
    let mut writer = BufWriter::new(file);
    doc.save(&mut writer).map_err(|e| e.to_string())
}

/// Commands sent from the Pandora-PPA UI to the thermal sweep background worker.
#[derive(Debug, Clone)]
pub enum ThermalSweepCommand {
    StartSweep(Box<ThermalSweepConfig>),
    ReadInstrumentConfig(Box<ThermalSweepConfig>),
    EmergencyOff,
}

/// Events streamed back from the thermal sweep background worker to the UI.
#[derive(Debug, Clone)]
pub enum ThermalSweepEvent {
    Status(String),
    Sample(ThermalSweepSample),
    /// Emitted after sample #2 -> #3 capture period is measured in real time (time-unit modes).
    MeasuredDt {
        dt_s: f64,
        total_samples: usize,
    },
    /// Live configuration read back from connected TEC controller and/or Fluke 1529.
    InstrumentConfigRead {
        k2510: Option<Keithley2510Config>,
        arroyo: Option<Arroyo5300Config>,
        fluke1529: Option<Fluke1529SamplingConfig>,
        summary: String,
    },
    Finished {
        total_samples: usize,
        aborted: bool,
    },
    Error(String),
}

/// Non-blocking channel handle for the thermal sweep background worker.
pub struct ThermalSweepChannels {
    pub cmd_tx: Sender<ThermalSweepCommand>,
    pub evt_rx: Receiver<ThermalSweepEvent>,
    pub stop_flag: Arc<AtomicBool>,
}

/// Spawns the dedicated background thread that executes software-slope thermal sweeps.
pub fn spawn_thermal_sweep_worker() -> ThermalSweepChannels {
    let (cmd_tx, cmd_rx) = unbounded::<ThermalSweepCommand>();
    let (evt_tx, evt_rx) = unbounded::<ThermalSweepEvent>();
    let stop_flag = Arc::new(AtomicBool::new(false));
    let worker_stop = Arc::clone(&stop_flag);

    thread::Builder::new()
        .name("pandora-thermal-worker".to_string())
        .spawn(move || {
            while let Ok(cmd) = cmd_rx.recv() {
                match cmd {
                    ThermalSweepCommand::EmergencyOff => {
                        worker_stop.store(true, Ordering::SeqCst);
                        let _ = evt_tx.send(ThermalSweepEvent::Status(
                            "EMERGENCY TEC OUTPUT OFF requested.".to_string(),
                        ));
                    }
                    ThermalSweepCommand::StartSweep(cfg) => {
                        worker_stop.store(false, Ordering::SeqCst);
                        run_thermal_sweep(&cfg, &worker_stop, &evt_tx);
                    }
                    ThermalSweepCommand::ReadInstrumentConfig(cfg) => {
                        read_thermal_instrument_config(&cfg, &evt_tx);
                    }
                }
            }
        })
        .expect("spawn pandora-thermal-worker");

    ThermalSweepChannels {
        cmd_tx,
        evt_rx,
        stop_flag,
    }
}

fn run_thermal_sweep(
    cfg: &ThermalSweepConfig,
    stop: &AtomicBool,
    evt_tx: &Sender<ThermalSweepEvent>,
) {
    if let Err(e) = cfg.limits.validate() {
        let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
            "Invalid TEC safety limits: {e}"
        )));
        return;
    }
    let total_pts = cfg.profile.total_points();
    let dt_s = cfg.profile.sample_period_s.max(0.5);
    let nominal = if cfg.dut_nominal.abs() > 1e-15 {
        cfg.dut_nominal
    } else {
        1.0
    };

    if matches!(cfg.tec_endpoint, EndpointConfig::Simulated { .. }) {
        let _ = evt_tx.send(ThermalSweepEvent::Status(format!(
            "Simulated {} thermal sweep running ({total_pts} points, {:.2} h profile @ {:.0}x)...",
            cfg.controller.short_label(),
            cfg.profile.total_duration_s() / 3600.0,
            cfg.sim_speedup.max(1.0)
        )));
        let mut sim = SimThermalChamber::new(cfg.controller, cfg.profile.sv_start_c);
        sim.dut_nominal = nominal;
        sim.dut_alpha_ppm_per_c = cfg.sim_alpha_ppm_per_c;
        sim.dut_beta_ppm_per_c2 = cfg.sim_beta_ppm_per_c2;
        sim.dut_drift_ppm_per_h = cfg.sim_drift_ppm_per_h;
        sim.ref_temp_c = cfg.t_ref_c;

        let sleep_ms = ((dt_s * 1000.0) / cfg.sim_speedup.max(1.0)).clamp(5.0, 250.0) as u64;
        let mut emitted = 0usize;
        for idx in 0..total_pts {
            if stop.load(Ordering::SeqCst) {
                let _ = evt_tx.send(ThermalSweepEvent::Finished {
                    total_samples: emitted,
                    aborted: true,
                });
                return;
            }
            let elapsed_s = (idx as f64) * dt_s;
            let (sv_temp_c, phase) = cfg.profile.evaluate_at(elapsed_s);
            if let Err(e) = cfg.limits.validate_setpoint(sv_temp_c) {
                let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                    "Sweep aborted at point {idx}: {e}"
                )));
                return;
            }
            let snap = sim.step(sv_temp_c, dt_s, elapsed_s);
            let dut_ppm = ((snap.dut_value - nominal) / nominal.abs()) * 1e6;
            let sample = ThermalSweepSample {
                index: idx,
                timestamp: Utc::now(),
                elapsed_s,
                phase,
                sv_temp_c,
                pv_temp_c: snap.tec.process_temp_c,
                tec_current_a: snap.tec.tec_current_a,
                tec_voltage_v: snap.tec.tec_voltage_v,
                f1529: if cfg.fluke1529_enabled {
                    Fluke1529Reading {
                        ch1_c: cfg.fluke1529_channels[0]
                            .then_some(snap.fluke1529.ch1_c)
                            .flatten(),
                        ch2_c: cfg.fluke1529_channels[1]
                            .then_some(snap.fluke1529.ch2_c)
                            .flatten(),
                        ch3_c: cfg.fluke1529_channels[2]
                            .then_some(snap.fluke1529.ch3_c)
                            .flatten(),
                        ch4_c: cfg.fluke1529_channels[3]
                            .then_some(snap.fluke1529.ch4_c)
                            .flatten(),
                    }
                } else {
                    Fluke1529Reading::default()
                },
                ambient_temp_c: cfg.ambient_thp_enabled.then_some(snap.ambient_temp_c),
                ambient_rh_pct: cfg.ambient_thp_enabled.then_some(snap.ambient_rh_pct),
                ambient_press_hpa: cfg.ambient_thp_enabled.then_some(snap.ambient_press_hpa),
                dut_value: snap.dut_value,
                dut_ppm,
            };
            let _ = evt_tx.send(ThermalSweepEvent::Sample(sample));
            emitted += 1;
            thread::sleep(Duration::from_millis(sleep_ms));
        }
        let _ = evt_tx.send(ThermalSweepEvent::Finished {
            total_samples: emitted,
            aborted: false,
        });
        return;
    }

    // Physical hardware execution path (Keithley 2510 or Arroyo 5300 + optional Fluke 1529)
    let _ = evt_tx.send(ThermalSweepEvent::Status(format!(
        "Connecting to {} at {:?}...",
        cfg.controller.label(),
        cfg.tec_endpoint
    )));
    let hub = TransportHub::new();
    let mut tec_sess = match hub.open_session(
        cfg.controller.short_label(),
        cfg.tec_endpoint.clone(),
        WriteGateMode::SmuCharacterization {
            allow_hv_above_100v: false,
        },
    ) {
        Ok(s) => s,
        Err(e) => {
            let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                "Failed to open TEC controller session: {e}"
            )));
            return;
        }
    };

    let mut f1529_sess = if cfg.fluke1529_enabled
        && !matches!(cfg.fluke1529_endpoint, EndpointConfig::Simulated { .. })
    {
        match hub.open_session(
            "Fluke 1529",
            cfg.fluke1529_endpoint.clone(),
            WriteGateMode::ReadOnly,
        ) {
            Ok(s) => Some(s),
            Err(e) => {
                let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                    "Failed to open Fluke 1529 session: {e}"
                )));
                return;
            }
        }
    } else {
        None
    };

    let init_res = match cfg.controller {
        TecControllerKind::Keithley2510 => {
            let mut kcfg = cfg.keithley2510_config.clone();
            kcfg.transducer = cfg.keithley2510_transducer;
            kcfg.pid = cfg.pid;
            kcfg.limits = cfg.limits;
            let mut drv = Keithley2510Driver::new(tec_sess.as_mut(), kcfg);
            drv.initialize()
                .and_then(|_| drv.set_temperature(cfg.profile.sv_start_c))
                .and_then(|_| drv.set_output(true))
        }
        TecControllerKind::Arroyo5300 => {
            let mut acfg = cfg.arroyo_config.clone();
            acfg.sensor = cfg.arroyo_sensor;
            acfg.pid = cfg.pid;
            acfg.limits = cfg.limits;
            let mut drv = Arroyo5300Driver::new(tec_sess.as_mut(), acfg);
            drv.initialize()
                .and_then(|_| drv.set_temperature(cfg.profile.sv_start_c))
                .and_then(|_| drv.set_output(true))
        }
    };
    if let Err(e) = init_res {
        let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
            "TEC initialization failed: {e}"
        )));
        return;
    }

    let started = Instant::now();
    let auto_dt_mode = cfg.profile.duration_unit.is_time_unit();
    let total_dur_s = cfg.profile.total_duration_s();
    let mut active_dt_s = dt_s;
    let mut active_total_pts = total_pts;
    let mut t_sample2: Option<Instant> = None;
    let mut emitted = 0usize;
    let mut aborted = false;

    let mut idx = 0usize;
    while idx < active_total_pts {
        if stop.load(Ordering::SeqCst) {
            aborted = true;
            break;
        }
        let elapsed_s = started.elapsed().as_secs_f64();
        let (sv_temp_c, phase) = cfg.profile.evaluate_at(elapsed_s);
        let read_res = match cfg.controller {
            TecControllerKind::Keithley2510 => {
                let mut kcfg = cfg.keithley2510_config.clone();
                kcfg.transducer = cfg.keithley2510_transducer;
                kcfg.pid = cfg.pid;
                kcfg.limits = cfg.limits;
                let mut drv = Keithley2510Driver::new(tec_sess.as_mut(), kcfg);
                drv.set_temperature(sv_temp_c)
                    .and_then(|_| drv.read_telemetry(sv_temp_c))
            }
            TecControllerKind::Arroyo5300 => {
                let mut acfg = cfg.arroyo_config.clone();
                acfg.sensor = cfg.arroyo_sensor;
                acfg.pid = cfg.pid;
                acfg.limits = cfg.limits;
                let mut drv = Arroyo5300Driver::new(tec_sess.as_mut(), acfg);
                drv.set_temperature(sv_temp_c)
                    .and_then(|_| drv.read_telemetry(sv_temp_c))
            }
        };
        let tec_reading = match read_res {
            Ok(r) => r,
            Err(e) => {
                aborted = true;
                let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                    "TEC I/O error at step {idx}: {e}"
                )));
                break;
            }
        };

        let f1529 = if let Some(ref mut s) = f1529_sess {
            let mut fdrv = Fluke1529Driver::new(s.as_mut());
            fdrv.read_enabled_channels(cfg.fluke1529_channels)
                .unwrap_or_default()
        } else {
            Fluke1529Reading::default()
        };

        let now_after_capture = Instant::now();
        // Per Items 5-6: measure real hardware capture period between sample #2 (idx=1)
        // and sample #3 (idx=2) — skipping sample #1 -> #2 startup overhead — then compute
        // exact dynamic sample count = ceil(total_duration_s / measured_dt).
        if auto_dt_mode {
            if idx == 1 {
                t_sample2 = Some(now_after_capture);
            } else if idx == 2 {
                if let Some(t2) = t_sample2 {
                    let measured_dt =
                        (now_after_capture.duration_since(t2).as_secs_f64()).max(0.05);
                    active_dt_s = measured_dt;
                    active_total_pts = ((total_dur_s / measured_dt).ceil() as usize).max(3);
                    let _ = evt_tx.send(ThermalSweepEvent::MeasuredDt {
                        dt_s: active_dt_s,
                        total_samples: active_total_pts,
                    });
                    let _ = evt_tx.send(ThermalSweepEvent::Status(format!(
                        "Auto dt measured (sample #2→#3): {:.3} s → {} total samples for {:.2} h profile.",
                        active_dt_s,
                        active_total_pts,
                        total_dur_s / 3600.0
                    )));
                }
            }
        }

        let sample = ThermalSweepSample {
            index: idx,
            timestamp: Utc::now(),
            elapsed_s,
            phase,
            sv_temp_c,
            pv_temp_c: tec_reading.process_temp_c,
            tec_current_a: tec_reading.tec_current_a,
            tec_voltage_v: tec_reading.tec_voltage_v,
            f1529,
            ambient_temp_c: None,
            ambient_rh_pct: None,
            ambient_press_hpa: None,
            dut_value: nominal,
            dut_ppm: 0.0,
        };
        let _ = evt_tx.send(ThermalSweepEvent::Sample(sample));
        emitted += 1;
        idx += 1;

        // In Samples mode, pace by explicit sample_period_s; in time-unit Auto dt mode,
        // run at the natural hardware capture rate (measured between sample #2 and #3).
        if !auto_dt_mode {
            let target_next = (idx as f64) * active_dt_s;
            while started.elapsed().as_secs_f64() < target_next {
                if stop.load(Ordering::SeqCst) {
                    aborted = true;
                    break;
                }
                thread::sleep(Duration::from_millis(100));
            }
        }
        if aborted || (auto_dt_mode && elapsed_s >= total_dur_s && idx >= 3) {
            break;
        }
    }

    // Always disable TEC output on exit / abort / error
    match cfg.controller {
        TecControllerKind::Keithley2510 => {
            let mut drv = Keithley2510Driver::new(tec_sess.as_mut(), Keithley2510Config::default());
            let _ = drv.set_output(false);
        }
        TecControllerKind::Arroyo5300 => {
            let mut drv = Arroyo5300Driver::new(tec_sess.as_mut(), Arroyo5300Config::default());
            let _ = drv.set_output(false);
        }
    }
    let _ = evt_tx.send(ThermalSweepEvent::Finished {
        total_samples: emitted,
        aborted,
    });
}

/// Queries live configuration from connected TEC controller (Keithley 2510 / Arroyo 5300)
/// and/or Fluke 1529 Chub-E4 in `ReadOnly` mode without altering instrument state.
fn read_thermal_instrument_config(cfg: &ThermalSweepConfig, evt_tx: &Sender<ThermalSweepEvent>) {
    if matches!(cfg.tec_endpoint, EndpointConfig::Simulated { .. }) {
        let _ = evt_tx.send(ThermalSweepEvent::InstrumentConfigRead {
            k2510: (cfg.controller == TecControllerKind::Keithley2510)
                .then(|| cfg.keithley2510_config.clone()),
            arroyo: (cfg.controller == TecControllerKind::Arroyo5300)
                .then(|| cfg.arroyo_config.clone()),
            fluke1529: cfg
                .fluke1529_enabled
                .then(|| cfg.fluke1529_sampling.clone()),
            summary: format!(
                "Simulated {} + Fluke 1529 configuration verified (no live bus endpoint selected).",
                cfg.controller.short_label()
            ),
        });
        return;
    }

    let hub = TransportHub::new();
    let mut k2510_out = None;
    let mut arroyo_out = None;
    let mut f1529_out = None;
    let mut parts = Vec::new();

    match hub.open_session(
        cfg.controller.short_label(),
        cfg.tec_endpoint.clone(),
        WriteGateMode::ReadOnly,
    ) {
        Ok(mut sess) => match cfg.controller {
            TecControllerKind::Keithley2510 => {
                let mut drv =
                    Keithley2510Driver::new(sess.as_mut(), cfg.keithley2510_config.clone());
                match drv.read_config_from_instrument() {
                    Ok(c) => {
                        parts.push("Keithley 2510 config read OK".to_string());
                        k2510_out = Some(c);
                    }
                    Err(e) => {
                        let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                            "Keithley 2510 read config failed: {e}"
                        )));
                        return;
                    }
                }
            }
            TecControllerKind::Arroyo5300 => {
                let mut drv = Arroyo5300Driver::new(sess.as_mut(), cfg.arroyo_config.clone());
                match drv.read_config_from_instrument() {
                    Ok(c) => {
                        parts.push("Arroyo 5300 config read OK".to_string());
                        arroyo_out = Some(c);
                    }
                    Err(e) => {
                        let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                            "Arroyo 5300 read config failed: {e}"
                        )));
                        return;
                    }
                }
            }
        },
        Err(e) => {
            let _ = evt_tx.send(ThermalSweepEvent::Error(format!(
                "Failed to open {} in ReadOnly mode: {e}",
                cfg.controller.short_label()
            )));
            return;
        }
    }

    if cfg.fluke1529_enabled && !matches!(cfg.fluke1529_endpoint, EndpointConfig::Simulated { .. })
    {
        if let Ok(mut fsess) = hub.open_session(
            "Fluke 1529",
            cfg.fluke1529_endpoint.clone(),
            WriteGateMode::ReadOnly,
        ) {
            let mut fdrv = Fluke1529Driver::new(fsess.as_mut());
            if let Ok(fc) = fdrv.read_sampling_config_from_instrument() {
                parts.push(format!(
                    "Fluke 1529 read OK (unit={}, filter={})",
                    fc.unit, fc.filter_enabled
                ));
                f1529_out = Some(fc);
            }
        }
    }

    let _ = evt_tx.send(ThermalSweepEvent::InstrumentConfigRead {
        k2510: k2510_out,
        arroyo: arroyo_out,
        fluke1529: f1529_out,
        summary: parts.join(" | "),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_slope_evaluates_simple_lymex_and_xdevs_profiles() {
        let mut p = ThermalSweepProfile {
            shape: ThermalSlopeShape::SimpleRamp,
            sv_start_c: 18.0,
            peak_temp_c: 38.0,
            min_temp_c: 13.0,
            sv_end_c: 18.0,
            time_start_h: 1.0,
            slope_pos_h: 2.0,
            slope_neg_h: 2.0,
            time_dwell_h: 0.5,
            time_hold_h: 1.0,
            time_end_h: 1.0,
            sample_period_s: 60.0,
            ..Default::default()
        };
        assert_eq!(p.evaluate_at(1800.0), (18.0, ThermalPhase::StartHold));
        let (mid_up, ph_up) = p.evaluate_at(2.0 * 3600.0);
        assert_eq!(ph_up, ThermalPhase::RampUp);
        assert!((mid_up - 28.0).abs() < 1e-6);
        assert_eq!(p.evaluate_at(3.5 * 3600.0), (38.0, ThermalPhase::PeakHold));
        let (mid_dn, ph_dn) = p.evaluate_at(5.0 * 3600.0);
        assert_eq!(ph_dn, ThermalPhase::RampDown);
        assert!((mid_dn - 28.0).abs() < 1e-6);

        // Lymex mid-ramp dwell holds at midpoint (28.0 C)
        p.shape = ThermalSlopeShape::LymexStep;
        let (dwell_t, ph_dw) = p.evaluate_at(2.25 * 3600.0);
        assert_eq!(ph_dw, ThermalPhase::DwellUp);
        assert!((dwell_t - 28.0).abs() < 1e-6);

        // xDevs bipolar cycle visits min_temp_c and peak_temp_c
        p.shape = ThermalSlopeShape::XdevsCycle;
        let (min_t, ph_min) = p.evaluate_at(2.5 * 3600.0);
        assert_eq!(ph_min, ThermalPhase::MinHold);
        assert!((min_t - 13.0).abs() < 1e-6);
    }

    #[test]
    fn tc_analysis_recovers_quadratic_alpha_beta_box_and_switches_reference_sensor() {
        let profile = ThermalSweepProfile {
            shape: ThermalSlopeShape::SimpleRamp,
            sv_start_c: 18.0,
            peak_temp_c: 33.0,
            min_temp_c: 18.0,
            sv_end_c: 18.0,
            time_start_h: 0.25,
            slope_pos_h: 2.0,
            slope_neg_h: 2.0,
            time_dwell_h: 0.0,
            time_hold_h: 0.5,
            time_end_h: 0.25,
            sample_period_s: 60.0,
            ..Default::default()
        };
        let mut sim = SimThermalChamber::new(TecControllerKind::Keithley2510, 18.0);
        sim.dut_nominal = 10.0;
        sim.dut_alpha_ppm_per_c = -0.60;
        sim.dut_beta_ppm_per_c2 = -0.025;
        sim.dut_drift_ppm_per_h = 0.0;
        sim.ref_temp_c = 23.0;

        let mut samples = Vec::new();
        for idx in 0..profile.total_points() {
            let elapsed_s = (idx as f64) * 60.0;
            let (sv, phase) = profile.evaluate_at(elapsed_s);
            let snap = sim.step(sv, 60.0, elapsed_s);
            let dut_ppm = ((snap.dut_value - 10.0) / 10.0) * 1e6;
            samples.push(ThermalSweepSample {
                index: idx,
                timestamp: Utc::now(),
                elapsed_s,
                phase,
                sv_temp_c: sv,
                pv_temp_c: snap.tec.process_temp_c,
                tec_current_a: snap.tec.tec_current_a,
                tec_voltage_v: snap.tec.tec_voltage_v,
                f1529: snap.fluke1529,
                ambient_temp_c: Some(snap.ambient_temp_c),
                ambient_rh_pct: Some(snap.ambient_rh_pct),
                ambient_press_hpa: Some(snap.ambient_press_hpa),
                dut_value: snap.dut_value,
                dut_ppm,
            });
        }

        // Using Fluke 1529 Ch1 (DUT block PRT) recovers exact alpha & beta
        let tc_f1529 =
            analyze_thermal_sweep(&samples, ThermalReferenceSensor::Fluke1529Ch1, 23.0, false)
                .expect("TC analysis");
        assert!(
            (tc_f1529.quad_alpha_ppm_per_c - (-0.60)).abs() < 0.02,
            "alpha={}",
            tc_f1529.quad_alpha_ppm_per_c
        );
        assert!(
            (tc_f1529.quad_beta_ppm_per_c2 - (-0.025)).abs() < 0.005,
            "beta={}",
            tc_f1529.quad_beta_ppm_per_c2
        );
        assert!(tc_f1529.quad_r2 > 0.999);
        assert!(tc_f1529.box_tc_ppm_per_c > 0.5);

        // Switching reference sensor to Ambient THP or TEC Internal works seamlessly
        let tc_amb =
            analyze_thermal_sweep(&samples, ThermalReferenceSensor::AmbientThp, 23.0, false)
                .expect("Ambient THP TC analysis");
        assert_eq!(tc_amb.reference_sensor, ThermalReferenceSensor::AmbientThp);
        assert!(tc_amb.t_span_c < tc_f1529.t_span_c);

        // DSV export & parse round-trip + PDF generation
        let tmp_dir = std::env::temp_dir().join("pandora_thermal_test");
        let dsv_path = tmp_dir.join("sweep.dsv");
        let pdf_path = tmp_dir.join("tc_report.pdf");
        let cfg = ThermalSweepConfig::default();
        export_thermal_dsv(&samples, &cfg, &dsv_path).expect("DSV export");
        let dsv_txt = std::fs::read_to_string(&dsv_path).expect("read DSV");
        let parsed = parse_thermal_dsv(&dsv_txt).expect("parse DSV");
        assert_eq!(parsed.len(), samples.len());
        write_thermal_tc_pdf_report(&samples, &tc_f1529, &cfg, &pdf_path).expect("PDF export");
        let pdf_bytes = std::fs::read(&pdf_path).expect("read PDF");
        assert!(pdf_bytes.starts_with(b"%PDF-"));
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn double_trapezoid_static_step_and_duration_units_evaluate_accurately() {
        // Double Trapezoid in Minutes: A=10, B=20, C=10, D=20, E=10, F=20, G=10, H=20, I=10 => 130 min = 7800 s
        let dt = ThermalSweepProfile {
            shape: ThermalSlopeShape::DoubleTrapezoid,
            duration_unit: ThermalDurationUnit::Minutes,
            sv_start_c: 20.0,  // T1
            peak_temp_c: 30.0, // T2
            t3_base2_c: 22.0,  // T3
            t4_peak2_c: 40.0,  // T4
            t5_base3_c: 24.0,  // T5
            time_start_h: 10.0,
            slope_pos_h: 20.0,
            time_hold_h: 10.0,
            slope_neg_h: 20.0,
            dt_hold_base2_e: 10.0,
            dt_ramp_up2_f: 20.0,
            dt_hold_peak2_g: 10.0,
            dt_ramp_down2_h: 20.0,
            time_end_h: 10.0,
            sample_period_s: 10.0,
            ..Default::default()
        };
        assert!((dt.total_duration_s() - 7800.0).abs() < 1e-6);
        assert_eq!(dt.evaluate_at(5.0 * 60.0), (20.0, ThermalPhase::StartHold));
        let (mid_b, ph_b) = dt.evaluate_at(20.0 * 60.0);
        assert_eq!(ph_b, ThermalPhase::RampUp);
        assert!((mid_b - 25.0).abs() < 1e-6);
        assert_eq!(dt.evaluate_at(35.0 * 60.0), (30.0, ThermalPhase::PeakHold));
        assert_eq!(dt.evaluate_at(65.0 * 60.0), (22.0, ThermalPhase::Base2Hold));
        assert_eq!(dt.evaluate_at(95.0 * 60.0), (40.0, ThermalPhase::Peak2Hold));
        assert_eq!(dt.evaluate_at(125.0 * 60.0), (24.0, ThermalPhase::EndHold));

        // Static Point in Samples (50 samples * 2.0 s = 100 s)
        let st = ThermalSweepProfile {
            shape: ThermalSlopeShape::StaticPoint,
            duration_unit: ThermalDurationUnit::Samples,
            sv_start_c: 25.5,
            time_start_h: 50.0,
            sample_period_s: 2.0,
            ..Default::default()
        };
        assert!((st.total_duration_s() - 100.0).abs() < 1e-6);
        assert_eq!(st.evaluate_at(40.0), (25.5, ThermalPhase::StaticHold));

        // Step Point in Seconds: T1=20C for 30s, then T2=35C for 45s
        let step = ThermalSweepProfile {
            shape: ThermalSlopeShape::StepPoint,
            duration_unit: ThermalDurationUnit::Seconds,
            sv_start_c: 20.0,
            peak_temp_c: 35.0,
            time_start_h: 30.0,
            time_hold_h: 45.0,
            sample_period_s: 1.0,
            ..Default::default()
        };
        assert!((step.total_duration_s() - 75.0).abs() < 1e-6);
        assert_eq!(step.evaluate_at(10.0), (20.0, ThermalPhase::Step1Hold));
        assert_eq!(step.evaluate_at(30.0), (35.0, ThermalPhase::Step2Hold));
        assert_eq!(step.evaluate_at(74.0), (35.0, ThermalPhase::Step2Hold));
        assert_eq!(step.evaluate_at(76.0), (35.0, ThermalPhase::Complete));
    }

    #[test]
    fn double_trapezoid_default_and_duration_unit_conversion() {
        let mut p = ThermalSweepProfile {
            duration_unit: ThermalDurationUnit::Hours,
            ..Default::default()
        };
        p.load_double_trapezoid_default();
        assert_eq!(p.shape, ThermalSlopeShape::DoubleTrapezoid);
        assert!((p.sv_start_c - 23.0).abs() < 1e-9);
        assert!((p.peak_temp_c - 28.0).abs() < 1e-9);
        assert!((p.t3_base2_c - 23.0).abs() < 1e-9);
        assert!((p.t4_peak2_c - 18.0).abs() < 1e-9);
        assert!((p.t5_base3_c - 23.0).abs() < 1e-9);
        assert!((p.time_start_h - 4.0).abs() < 1e-9);
        assert!((p.slope_pos_h - 8.0).abs() < 1e-9);
        assert!((p.time_hold_h - 2.0).abs() < 1e-9);
        assert!((p.time_end_h - 4.0).abs() < 1e-9);
        // Total = 4 + 8 + 2 + 8 + 2 + 8 + 2 + 8 + 4 = 46 hours
        assert!((p.total_duration_s() - 46.0 * 3600.0).abs() < 1e-6);
        assert_eq!(p.annotated_segments().len(), 9);

        // Convert Hours -> Minutes -> Seconds
        p.convert_duration_unit(ThermalDurationUnit::Minutes);
        assert!((p.time_start_h - 240.0).abs() < 1e-9);
        assert!((p.slope_pos_h - 480.0).abs() < 1e-9);
        assert!((p.time_hold_h - 120.0).abs() < 1e-9);
        assert!((p.total_duration_s() - 46.0 * 3600.0).abs() < 1e-6);

        p.convert_duration_unit(ThermalDurationUnit::Seconds);
        assert!((p.time_start_h - 14400.0).abs() < 1e-6);
        assert!((p.total_duration_s() - 46.0 * 3600.0).abs() < 1e-6);
    }
}
