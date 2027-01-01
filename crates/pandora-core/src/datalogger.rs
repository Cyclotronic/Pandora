//! Multi-Meter HP/Agilent/Keysight 3458A Parallel Datalogger Data Model,
//! GUM Statistical & Distribution Engine, Vector PDF Report Generator (`printpdf`),
//! and Sandia PSL Suncal (`.yaml` + optional host `suncalf`) Exporter.

use crate::gum_mc::{run_host_suncal_on_yaml, SuncalHostArtifacts};
use chrono::{DateTime, Utc};
use pandora_instruments::hp3458a::{
    HP3458A_ACI_RANGES_A, HP3458A_ACV_RANGES_V, HP3458A_DCI_RANGES_A, HP3458A_DCV_RANGES_V,
    HP3458A_OHM_RANGES,
};
use pandora_instruments::thp_sensor::ThpSensorConfig;
use pandora_transport::EndpointConfig;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

/// Measurement function selectable per meter in the 3458A Datalogger pane.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DatalogFunction {
    #[default]
    DcVolts,
    AcVolts,
    Ohms2W,
    Ohms4W,
    DcCurrent,
    AcCurrent,
    Frequency,
}

impl DatalogFunction {
    pub const ALL: &'static [Self] = &[
        Self::DcVolts,
        Self::AcVolts,
        Self::Ohms2W,
        Self::Ohms4W,
        Self::DcCurrent,
        Self::AcCurrent,
        Self::Frequency,
    ];

    pub const fn hpl_cmd(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::Ohms2W => "OHM",
            Self::Ohms4W => "OHMF",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
            Self::Frequency => "FREQ",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DcVolts => "DC Volts (DCV)",
            Self::AcVolts => "AC Volts (ACV)",
            Self::Ohms2W => "2W Resistance (OHM)",
            Self::Ohms4W => "4W Resistance (OHMF)",
            Self::DcCurrent => "DC Current (DCI)",
            Self::AcCurrent => "AC Current (ACI)",
            Self::Frequency => "Frequency (FREQ)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::Ohms2W => "OHM 2W",
            Self::Ohms4W => "OHM 4W",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
            Self::Frequency => "FREQ",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::Ohms2W | Self::Ohms4W => "Ω",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Frequency => "Hz",
        }
    }

    pub const fn ascii_unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::Ohms2W | Self::Ohms4W => "Ohm",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Frequency => "Hz",
        }
    }

    /// Human-readable fixed full-scale ranges supported by HP 3458A for this function.
    pub const fn available_ranges(self) -> &'static [(f64, &'static str)] {
        match self {
            Self::DcVolts => HP3458A_DCV_RANGES_V,
            Self::AcVolts => HP3458A_ACV_RANGES_V,
            Self::Ohms2W | Self::Ohms4W => HP3458A_OHM_RANGES,
            Self::DcCurrent => HP3458A_DCI_RANGES_A,
            Self::AcCurrent => HP3458A_ACI_RANGES_A,
            Self::Frequency => &[],
        }
    }

    pub fn format_range(self, range: Option<f64>) -> String {
        match range {
            None => "AUTO".to_string(),
            Some(r) => {
                for &(fs, lbl) in self.available_ranges() {
                    if (r - fs).abs() <= fs * 0.05 {
                        return lbl.to_string();
                    }
                }
                format!("{r} {}", self.unit())
            }
        }
    }
}

/// HP 3458A DCV input impedance mode (`FIXEDZ ON` = 10 MΩ, `FIXEDZ OFF` = HiZ > 10 GΩ on <= 10 V).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DatalogInputImpedance {
    Fixed10M,
    #[default]
    HiZ,
}

impl DatalogInputImpedance {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fixed10M => "10 MΩ (FIXEDZ ON)",
            Self::HiZ => "HiZ (FIXEDZ OFF)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Fixed10M => "10M",
            Self::HiZ => "HiZ",
        }
    }

    pub const fn is_fixed_10m(self) -> bool {
        matches!(self, Self::Fixed10M)
    }
}

/// HP 3458A ACV sampling mode (`SETACV SYNC`, `SETACV RNDM`, `SETACV ANA`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum DatalogAcvMode {
    #[default]
    Sync,
    Random,
    Analog,
}

impl DatalogAcvMode {
    pub const ALL: &'static [Self] = &[Self::Sync, Self::Random, Self::Analog];

    pub const fn hpl_arg(self) -> &'static str {
        match self {
            Self::Sync => "SYNC",
            Self::Random => "RNDM",
            Self::Analog => "ANA",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Sync => "SYNC (Synchronous)",
            Self::Random => "Random (RNDM)",
            Self::Analog => "Analog (ANA)",
        }
    }
}

/// Unique per-meter configuration parameters for the HP 3458A Datalogger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogMeterConfig {
    pub slot_id: String,
    pub label: String,
    pub endpoint: EndpointConfig,
    pub enabled: bool,
    pub function: DatalogFunction,
    /// `None` = `AUTO`, `Some(fs)` = fixed full-scale range in SI units.
    pub range: Option<f64>,
    pub nplc: f64,
    pub ocomp: bool,
    pub delay_on: bool,
    pub delay_secs: f64,
    pub input_impedance: DatalogInputImpedance,
    pub acv_mode: DatalogAcvMode,
    /// Aperture in seconds (`0.0` = use NPLC; `> 0.0` = send `APER <secs>`).
    pub aperture_secs: f64,
    pub acband_low_hz: f64,
    pub acband_high_hz: f64,
}

impl DatalogMeterConfig {
    pub fn default_for_slot(
        slot_id: impl Into<String>,
        label: impl Into<String>,
        endpoint: EndpointConfig,
        enabled: bool,
    ) -> Self {
        Self {
            slot_id: slot_id.into(),
            label: label.into(),
            endpoint,
            enabled,
            function: DatalogFunction::DcVolts,
            range: Some(10.0),
            nplc: 10.0,
            ocomp: false,
            delay_on: false,
            delay_secs: 0.2,
            input_impedance: DatalogInputImpedance::HiZ,
            acv_mode: DatalogAcvMode::Sync,
            aperture_secs: 0.0,
            acband_low_hz: 20.0,
            acband_high_hz: 2_000_000.0,
        }
    }

    pub fn summary_line(&self) -> String {
        let timing = if self.aperture_secs > 0.0 {
            format!("APER {:.4}s", self.aperture_secs)
        } else {
            format!("NPLC {:.2}", self.nplc)
        };
        let ac_part = if matches!(
            self.function,
            DatalogFunction::AcVolts | DatalogFunction::AcCurrent
        ) {
            format!(
                " | {} ACBAND {:.0}-{:.0} Hz",
                self.acv_mode.hpl_arg(),
                self.acband_low_hz,
                self.acband_high_hz
            )
        } else {
            String::new()
        };
        format!(
            "{} {} | {} | Z={} | OCOMP={} | DELAY={}{}",
            self.function.short_label(),
            self.function.format_range(self.range),
            timing,
            self.input_impedance.short_label(),
            if self.ocomp { "ON" } else { "OFF" },
            if self.delay_on {
                format!("{:.2}s", self.delay_secs)
            } else {
                "OFF".to_string()
            },
            ac_part
        )
    }
}

/// Complete Datalogger session configuration passed to the background worker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogSessionConfig {
    pub sample_interval_secs: f64,
    pub io_timeout_secs: u32,
    pub thp_sensor: ThpSensorConfig,
    pub meters: Vec<DatalogMeterConfig>,
    #[serde(default)]
    pub samples_to_settle: crate::settling::SamplesToSettleConfig,
}

impl DatalogSessionConfig {
    /// Returns every duplicate physical endpoint conflict among enabled datalogger meters.
    pub fn duplicate_endpoint_conflicts(&self) -> Vec<pandora_transport::EndpointConflict> {
        let roles: Vec<(String, &EndpointConfig)> = self
            .meters
            .iter()
            .filter(|m| m.enabled)
            .map(|m| {
                let label = m.label.trim();
                let role = if label.is_empty() {
                    m.slot_id.clone()
                } else {
                    format!("{label} ({})", m.slot_id)
                };
                (role, &m.endpoint)
            })
            .collect();
        pandora_transport::detect_duplicate_endpoints(roles.iter().map(|(r, ep)| (r.as_str(), *ep)))
    }

    /// Rejects configurations where two enabled physical datalogger meters share the same endpoint.
    pub fn validate_unique_endpoints(&self) -> Result<(), String> {
        let conflicts = self.duplicate_endpoint_conflicts();
        if conflicts.is_empty() {
            Ok(())
        } else {
            Err(conflicts
                .into_iter()
                .map(|c| c.message)
                .collect::<Vec<_>>()
                .join("\n"))
        }
    }
}

/// Single timed sample captured from one HP 3458A meter in the Datalogger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatalogSample {
    pub timestamp_utc: DateTime<Utc>,
    pub elapsed_secs: f64,
    pub slot_id: String,
    pub value: f64,
    pub unit: String,
    pub function_label: String,
    pub env_temp_c: Option<f64>,
    pub env_rh_pct: Option<f64>,
    pub env_pressure_hpa: Option<f64>,
    pub resumed_after_acal: bool,
    /// Seconds since the previous good sample of this slot, set only on the first good sample
    /// after one or more failed reads. `None` when no read failed in between.
    #[serde(default)]
    pub gap_before_s: Option<f64>,
    /// Number of failed reads between the previous good sample and this one (set with
    /// `gap_before_s`).
    #[serde(default)]
    pub failed_reads_before: Option<u32>,
}

/// Tracks failed reads per slot so the first good sample after them can be marked as following
/// a gap. No placeholder samples are ever created.
#[derive(Debug, Default, Clone)]
pub struct DatalogGapTracker {
    last_good: std::collections::BTreeMap<String, DateTime<Utc>>,
    failed: std::collections::BTreeMap<String, u32>,
}

impl DatalogGapTracker {
    /// Forgets all history (a new or restarted session does not carry failures over).
    pub fn reset(&mut self) {
        self.last_good.clear();
        self.failed.clear();
    }

    /// Notes one failed read for `slot_id`.
    pub fn record_failure(&mut self, slot_id: &str) {
        *self.failed.entry(slot_id.to_string()).or_insert(0) += 1;
    }

    /// Notes a good sample at `at` and returns `(gap_before_s, failed_reads_before)` for it:
    /// both `Some` only when reads failed since the previous good sample of this slot.
    pub fn record_success(
        &mut self,
        slot_id: &str,
        at: DateTime<Utc>,
    ) -> (Option<f64>, Option<u32>) {
        let failed = self.failed.remove(slot_id).unwrap_or(0);
        let prev = self.last_good.insert(slot_id.to_string(), at);
        match prev {
            Some(p) if failed > 0 => (
                Some(((at - p).num_milliseconds() as f64 / 1000.0).max(0.0)),
                Some(failed),
            ),
            _ => (None, None),
        }
    }
}

/// Splits a sample series into index ranges that are drawn as separate line segments: a new
/// segment starts at every sample whose `gap_before_s` is set. An empty series gives no segments.
pub fn datalog_line_segments(samples: &[DatalogSample]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for (i, s) in samples.iter().enumerate() {
        if i > start && s.gap_before_s.is_some() {
            out.push(start..i);
            start = i;
        }
    }
    if !samples.is_empty() {
        out.push(start..samples.len());
    }
    out
}

/// GUM statistical & distribution summary for one Datalogger meter series.
#[derive(Debug, Clone)]
pub struct DatalogMeterStats {
    pub count: usize,
    pub mean: f64,
    pub baseline_median_first4: f64,
    pub mean_dev_ppm: Option<f64>,
    pub std_dev: f64,
    pub std_dev_ppm: Option<f64>,
    pub std_uncert_type_a: f64,
    pub std_uncert_type_a_ppm: Option<f64>,
    pub expanded_u_k2: f64,
    pub expanded_u_k2_ppm: Option<f64>,
    pub expanded_u_95: f64,
    pub expanded_u_95_ppm: Option<f64>,
    pub coverage_k_95: f64,
    pub min: f64,
    pub max: f64,
    pub pk_pk: f64,
    pub pk_pk_ppm: Option<f64>,
    pub spread_ppm: Option<f64>,
    pub interval_68: (f64, f64),
    pub interval_95: (f64, f64),
    pub interval_99: (f64, f64),
    pub bin_centers: Vec<f64>,
    pub bin_width: f64,
    pub bin_densities: Vec<f64>,
    pub gum_curve_points: Vec<[f64; 2]>,
    pub env_temp_mean: Option<f64>,
    pub env_rh_mean: Option<f64>,
    pub env_pressure_mean: Option<f64>,
}

/// Ordinary least-squares temperature coefficient (tempco) analysis for one Datalogger meter.
#[derive(Debug, Clone)]
pub struct DatalogTempcoAnalysis {
    pub n_pairs: usize,
    pub slope_si_per_c: f64,
    pub intercept_si: f64,
    pub slope_ppm_per_c: Option<f64>,
    pub r_squared: f64,
    pub temp_min_c: f64,
    pub temp_max_c: f64,
    pub baseline_median_first4: f64,
}

/// Optional manual axis overrides and time-axis mode for datalogger PDF charts.
#[derive(Debug, Clone, Copy, Default)]
pub struct DatalogSummaryChartBounds {
    pub x_min: Option<f64>,
    pub x_max: Option<f64>,
    pub y_min: Option<f64>,
    pub y_max: Option<f64>,
    pub time_axis_mode: crate::GraphTimeAxisMode,
}

#[inline]
pub fn datalog_sample_x(s: &DatalogSample, mode: crate::GraphTimeAxisMode) -> f64 {
    match mode {
        crate::GraphTimeAxisMode::Timestamp => crate::datetime_to_unix_secs(s.timestamp_utc),
        crate::GraphTimeAxisMode::ElapsedSinceEpoch => s.elapsed_secs,
    }
}

/// Selects an engineering time unit (`s`, `min`, `h`, `d`, `mo`) and its divisor in seconds
/// for the given elapsed-time span.
pub fn datalog_time_axis_unit(span_secs: f64) -> (&'static str, f64) {
    let span = span_secs.abs();
    if span < 120.0 {
        ("s", 1.0)
    } else if span < 7_200.0 {
        ("min", 60.0)
    } else if span < 172_800.0 {
        ("h", 3_600.0)
    } else if span < 5_184_000.0 {
        ("d", 86_400.0)
    } else {
        ("mo", 2_592_000.0)
    }
}

/// Computes equally-spaced major timescale ticks in seconds across `[t_min, t_max]`,
/// returning `(ticks_secs, unit_label, unit_divisor, step_in_unit)`.
pub fn choose_datalog_time_ticks(
    t_min: f64,
    t_max: f64,
    max_ticks: usize,
) -> (Vec<f64>, &'static str, f64, f64) {
    let span = (t_max - t_min).max(1e-6);
    let (unit, div) = datalog_time_axis_unit(span);
    let target_ticks = max_ticks.clamp(2, 12);
    let span_u = span / div;
    let raw_step = span_u / (target_ticks.saturating_sub(1).max(1) as f64);
    let exp = raw_step.max(1e-9).log10().floor();
    let mag = 10.0_f64.powf(exp);
    let frac = raw_step / mag;
    let nice_mult = if frac <= 1.0 {
        1.0
    } else if frac <= 2.0 {
        2.0
    } else if frac <= 5.0 {
        5.0
    } else {
        10.0
    };
    let mut step_u = nice_mult * mag;
    if step_u <= 0.0 || !step_u.is_finite() {
        step_u = 1.0;
    }
    let step_s = step_u * div;
    let mut start_k = (t_min / step_s).ceil() as i64;
    let mut end_k = (t_max / step_s).floor() as i64;
    while end_k >= start_k && (end_k - start_k + 1) as usize > target_ticks {
        step_u *= 2.0;
        let step_s2 = step_u * div;
        start_k = (t_min / step_s2).ceil() as i64;
        end_k = (t_max / step_s2).floor() as i64;
    }
    let step_s = step_u * div;
    let mut ticks = Vec::new();
    for k in start_k..=end_k {
        let t = (k as f64) * step_s;
        if t >= t_min - step_s * 1e-6 && t <= t_max + step_s * 1e-6 {
            ticks.push(t.clamp(t_min, t_max));
        }
    }
    if ticks.len() < 2 {
        ticks.clear();
        ticks.push(t_min);
        ticks.push(t_max);
    }
    (ticks, unit, div, step_u)
}

/// Formats an elapsed time tick in engineering units without trailing noise.
pub fn format_datalog_time_tick(secs: f64, unit: &str, divisor: f64, step_in_unit: f64) -> String {
    let val = secs / divisor.max(1e-9);
    let decimals = if step_in_unit >= 1.0 && (step_in_unit - step_in_unit.round()).abs() < 1e-6 {
        0
    } else if step_in_unit >= 0.1 {
        1
    } else {
        2
    };
    let cleaned = if val.abs() < 1e-9 { 0.0 } else { val };
    format!("{cleaned:.prec$} {unit}", prec = decimals)
}

/// Minimum signal-to-range fraction (`0.001%` = `1e-5`) required before showing relative
/// vertical ppm scales on charts. Below this threshold (e.g., zero/shorted-input measurements),
/// dividing by a near-zero baseline reports millions of ppm and is suppressed.
pub const MIN_RELATIVE_PPM_RANGE_FRACTION: f64 = 1e-5;

/// Resolves the effective full-scale range for a datalogger meter configuration.
/// Uses the explicitly configured fixed range when set; otherwise selects the smallest covering
/// HP 3458A range for `func` based on `max_abs_sample` (so even auto-range zero/shorted inputs
/// resolve to the function's lowest range, e.g. `100 mV` for DCV).
pub fn effective_datalog_range(
    func: DatalogFunction,
    configured_range: Option<f64>,
    max_abs_sample: f64,
) -> Option<f64> {
    if let Some(r) = configured_range {
        if r.is_finite() && r > 0.0 {
            return Some(r);
        }
    }
    let table: &[(f64, &str)] = match func {
        DatalogFunction::DcVolts => HP3458A_DCV_RANGES_V,
        DatalogFunction::AcVolts => HP3458A_ACV_RANGES_V,
        DatalogFunction::Ohms2W | DatalogFunction::Ohms4W => HP3458A_OHM_RANGES,
        DatalogFunction::DcCurrent => HP3458A_DCI_RANGES_A,
        DatalogFunction::AcCurrent => HP3458A_ACI_RANGES_A,
        DatalogFunction::Frequency => return None,
    };
    let mag = if max_abs_sample.is_finite() {
        max_abs_sample.abs()
    } else {
        0.0
    };
    for &(fs, _) in table {
        if mag <= fs * 1.05 {
            return Some(fs);
        }
    }
    table.last().map(|&(fs, _)| fs)
}

/// Returns `true` when `signal_baseline` is at least `0.001%` (`1e-5`) of `full_scale_range`
/// (or `> 1e-12` when no range is known).
pub fn signal_supports_relative_ppm(signal_baseline: f64, full_scale_range: Option<f64>) -> bool {
    if !signal_baseline.is_finite() {
        return false;
    }
    let abs_sig = signal_baseline.abs();
    match full_scale_range {
        Some(rng) if rng.is_finite() && rng > 0.0 => {
            abs_sig >= rng * MIN_RELATIVE_PPM_RANGE_FRACTION * (1.0 - 1e-12)
        }
        _ => abs_sig > 1e-12,
    }
}

/// Computes relative ppm deviation of `value` against `baseline`.
pub fn datalog_ppm_deviation(value: f64, baseline: f64) -> Option<f64> {
    (baseline.abs() > 1e-12 && value.is_finite() && baseline.is_finite())
        .then_some(((value - baseline) / baseline.abs()) * 1e6)
}

/// Computes relative ppm magnitude of an uncertainty or spread `delta` against `baseline`.
pub fn datalog_relative_ppm(delta: f64, baseline: f64) -> Option<f64> {
    (baseline.abs() > 1e-12 && delta.is_finite() && baseline.is_finite())
        .then_some((delta.abs() / baseline.abs()) * 1e6)
}

pub fn median_first_four(vals: &[f64]) -> f64 {
    if vals.is_empty() {
        return 0.0;
    }
    let mut head: Vec<f64> = vals.iter().take(4).copied().collect();
    head.sort_by(|a, b| a.total_cmp(b));
    let n = head.len();
    if n % 2 == 1 {
        head[n / 2]
    } else {
        0.5 * (head[n / 2 - 1] + head[n / 2])
    }
}

/// Computes OLS temperature coefficient (`slope_si_per_c`, `slope_ppm_per_c`, `R²`) from samples
/// that carry ambient THP temperature readings.
pub fn compute_datalog_tempco(samples: &[DatalogSample]) -> Option<DatalogTempcoAnalysis> {
    let vals: Vec<f64> = samples
        .iter()
        .map(|s| s.value)
        .filter(|v| v.is_finite())
        .collect();
    let baseline = median_first_four(&vals);
    let pairs: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| {
            let t = s.env_temp_c?;
            (t.is_finite() && s.value.is_finite()).then_some((t, s.value))
        })
        .collect();
    if pairs.len() < 2 {
        return None;
    }
    let n = pairs.len() as f64;
    let t_min = pairs.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let t_max = pairs.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let t_mean = pairs.iter().map(|p| p.0).sum::<f64>() / n;
    let y_mean = pairs.iter().map(|p| p.1).sum::<f64>() / n;
    let mut s_tt = 0.0;
    let mut s_ty = 0.0;
    let mut s_yy = 0.0;
    for &(t, y) in &pairs {
        let dt = t - t_mean;
        let dy = y - y_mean;
        s_tt += dt * dt;
        s_ty += dt * dy;
        s_yy += dy * dy;
    }
    if s_tt <= 1e-12 {
        return None;
    }
    let slope = s_ty / s_tt;
    let intercept = y_mean - slope * t_mean;
    let r_squared = if s_yy > 1e-24 {
        ((s_ty * s_ty) / (s_tt * s_yy)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let slope_ppm_per_c = (baseline.abs() > 1e-12).then_some((slope / baseline.abs()) * 1e6);
    Some(DatalogTempcoAnalysis {
        n_pairs: pairs.len(),
        slope_si_per_c: slope,
        intercept_si: intercept,
        slope_ppm_per_c,
        r_squared,
        temp_min_c: t_min,
        temp_max_c: t_max,
        baseline_median_first4: baseline,
    })
}

pub fn fmt_ppm_bracket(ppm: Option<f64>) -> String {
    match ppm {
        Some(p) => {
            let v = if p.abs() < 0.0005 { 0.0 } else { p };
            format!("[{v:.3} ppm]")
        }
        None => "[N/A]".to_string(),
    }
}

pub fn fmt_signed_ppm_bracket(ppm: Option<f64>) -> String {
    match ppm {
        Some(p) => {
            let v = if p.abs() < 0.0005 { 0.0 } else { p };
            format!("[{v:+.3} ppm]")
        }
        None => "[N/A]".to_string(),
    }
}

fn student_t_95_factor(dof: usize) -> f64 {
    if dof == 0 {
        2.0
    } else {
        crate::student_t_crit_95(dof as f64)
    }
}

/// Computes GUM Type A uncertainty, Student-`t` coverage intervals, histogram bins,
/// and Gaussian/GUM PDF curve for a Datalogger sample series.
pub fn compute_datalog_stats(samples: &[DatalogSample]) -> DatalogMeterStats {
    let vals: Vec<f64> = samples
        .iter()
        .map(|s| s.value)
        .filter(|v| v.is_finite())
        .collect();
    let count = vals.len();
    if count == 0 {
        return DatalogMeterStats {
            count: 0,
            mean: 0.0,
            baseline_median_first4: 0.0,
            mean_dev_ppm: None,
            std_dev: 0.0,
            std_dev_ppm: None,
            std_uncert_type_a: 0.0,
            std_uncert_type_a_ppm: None,
            expanded_u_k2: 0.0,
            expanded_u_k2_ppm: None,
            expanded_u_95: 0.0,
            expanded_u_95_ppm: None,
            coverage_k_95: 2.0,
            min: 0.0,
            max: 0.0,
            pk_pk: 0.0,
            pk_pk_ppm: None,
            spread_ppm: None,
            interval_68: (0.0, 0.0),
            interval_95: (0.0, 0.0),
            interval_99: (0.0, 0.0),
            bin_centers: Vec::new(),
            bin_width: 0.0,
            bin_densities: Vec::new(),
            gum_curve_points: Vec::new(),
            env_temp_mean: None,
            env_rh_mean: None,
            env_pressure_mean: None,
        };
    }

    let nf = count as f64;
    let mean = vals.iter().sum::<f64>() / nf;
    let baseline_median_first4 = median_first_four(&vals);
    let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let pk_pk = (max - min).max(0.0);
    let std_dev = if count >= 2 {
        let var = vals.iter().map(|&x| (x - mean).powi(2)).sum::<f64>() / (nf - 1.0);
        var.max(0.0).sqrt()
    } else {
        0.0
    };
    let std_uncert_type_a = if count >= 2 { std_dev / nf.sqrt() } else { 0.0 };
    let k95 = student_t_95_factor(count.saturating_sub(1));
    let expanded_u_k2 = 2.0 * std_uncert_type_a;
    let expanded_u_95 = k95 * std_uncert_type_a;
    let ppm_ref = if baseline_median_first4.abs() > 1e-12 {
        baseline_median_first4
    } else {
        mean
    };
    let mean_dev_ppm = datalog_ppm_deviation(mean, baseline_median_first4);
    let std_dev_ppm = datalog_relative_ppm(std_dev, ppm_ref);
    let pk_pk_ppm = datalog_relative_ppm(pk_pk, ppm_ref);
    let std_uncert_type_a_ppm = datalog_relative_ppm(std_uncert_type_a, ppm_ref);
    let expanded_u_k2_ppm = datalog_relative_ppm(expanded_u_k2, ppm_ref);
    let expanded_u_95_ppm = datalog_relative_ppm(expanded_u_95, ppm_ref);
    let spread_ppm = std_dev_ppm;

    let sigma_plot = std_dev.max(pk_pk / 6.0).max(mean.abs() * 1e-9).max(1e-12);
    let interval_68 = (mean - sigma_plot, mean + sigma_plot);
    let interval_95 = (mean - 1.96 * sigma_plot, mean + 1.96 * sigma_plot);
    let interval_99 = (mean - 2.576 * sigma_plot, mean + 2.576 * sigma_plot);

    let mut bin_centers = Vec::new();
    let mut bin_densities = Vec::new();
    let mut gum_curve_points = Vec::new();
    let mut bin_width = 0.0;

    if count >= 2 {
        let lo = (min.min(mean - 3.5 * sigma_plot)).min(mean - 1e-12);
        let hi = (max.max(mean + 3.5 * sigma_plot)).max(mean + 1e-12);
        let span = (hi - lo).max(1e-12);
        let n_bins = ((count as f64).sqrt().round() as usize).clamp(6, 28);
        bin_width = span / (n_bins as f64);
        let mut counts = vec![0usize; n_bins];
        for &v in &vals {
            let idx =
                (((v - lo) / bin_width).floor() as isize).clamp(0, (n_bins - 1) as isize) as usize;
            counts[idx] += 1;
        }
        for (i, &c) in counts.iter().enumerate() {
            bin_centers.push(lo + (i as f64 + 0.5) * bin_width);
            bin_densities.push((c as f64) / (nf * bin_width));
        }

        let norm = 1.0 / (sigma_plot * (2.0 * std::f64::consts::PI).sqrt());
        for i in 0..=80 {
            let x = lo + span * (i as f64 / 80.0);
            let z = (x - mean) / sigma_plot;
            let y = norm * (-0.5 * z * z).exp();
            gum_curve_points.push([x, y]);
        }
    }

    let mean_opt = |iter: Vec<f64>| -> Option<f64> {
        (!iter.is_empty()).then(|| iter.iter().sum::<f64>() / iter.len() as f64)
    };
    let env_temp_mean = mean_opt(samples.iter().filter_map(|s| s.env_temp_c).collect());
    let env_rh_mean = mean_opt(samples.iter().filter_map(|s| s.env_rh_pct).collect());
    let env_pressure_mean = mean_opt(samples.iter().filter_map(|s| s.env_pressure_hpa).collect());

    DatalogMeterStats {
        count,
        mean,
        baseline_median_first4,
        mean_dev_ppm,
        std_dev,
        std_dev_ppm,
        std_uncert_type_a,
        std_uncert_type_a_ppm,
        expanded_u_k2,
        expanded_u_k2_ppm,
        expanded_u_95,
        expanded_u_95_ppm,
        coverage_k_95: k95,
        min,
        max,
        pk_pk,
        pk_pk_ppm,
        spread_ppm,
        interval_68,
        interval_95,
        interval_99,
        bin_centers,
        bin_width,
        bin_densities,
        gum_curve_points,
        env_temp_mean,
        env_rh_mean,
        env_pressure_mean,
    }
}

/// Result of exporting Datalogger PDF reports (individual per meter + combined summary).
#[derive(Debug, Clone)]
pub struct DatalogPdfExportBundle {
    pub individual_pdfs: Vec<(String, PathBuf)>,
    pub combined_pdf: PathBuf,
}

/// Result of exporting Datalogger Suncal reports (individual per meter + combined summary).
#[derive(Debug, Clone)]
pub struct DatalogSuncalExportBundle {
    pub individual_yamls: Vec<(String, PathBuf)>,
    pub combined_yaml: PathBuf,
    pub html_reports: Vec<(String, PathBuf)>,
    pub host_reports: Vec<(String, SuncalHostArtifacts)>,
}

pub fn sanitize_filename_part(s: &str) -> String {
    let out: String = s
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if out.is_empty() {
        "meter".to_string()
    } else {
        out
    }
}

fn fmt_signed_sci(val: f64) -> String {
    if val.is_nan() {
        return ".nan".to_string();
    }
    if val.is_infinite() {
        return if val.is_sign_positive() {
            ".inf".to_string()
        } else {
            "-.inf".to_string()
        };
    }
    let v = if val == 0.0 { 0.0 } else { val };
    let raw = format!("{v:.9e}");
    if let Some((mant, exp)) = raw.split_once('e') {
        if let Ok(e) = exp.parse::<i32>() {
            return format!("{mant}e{e:+03}");
        }
    }
    raw
}

fn suncal_pint_unit(func: DatalogFunction) -> &'static str {
    match func {
        DatalogFunction::DcVolts | DatalogFunction::AcVolts => "V",
        DatalogFunction::Ohms2W | DatalogFunction::Ohms4W => "ohm",
        DatalogFunction::DcCurrent | DatalogFunction::AcCurrent => "A",
        DatalogFunction::Frequency => "Hz",
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn build_single_meter_suncal_yaml(cfg: &DatalogMeterConfig, samples: &[DatalogSample]) -> String {
    let st = compute_datalog_stats(samples);
    let unit = suncal_pint_unit(cfg.function);
    let dof = st.count.saturating_sub(1).max(1);
    let u_a = st.std_uncert_type_a.max(1e-12);
    let safe_label = cfg.label.replace('"', "'");
    let safe_slot = sanitize_filename_part(&cfg.slot_id);
    let mean_s = fmt_signed_sci(st.mean);
    let std_s = fmt_signed_sci(st.std_dev);
    let ua_s = fmt_signed_sci(u_a);
    let fn_short = cfg.function.short_label();
    let cfg_sum = cfg.summary_line();
    let n = st.count;
    format!(
        "# Sandia PSL SunCAL Project (Pandora-3458A Datalogger)\n\
# Meter: {safe_label} ({safe_slot})\n\
# Config: {cfg_sum}\n\
# Samples: {n} | Mean: {mean_s} {unit} | s: {std_s} {unit}\n\
- mode: uncertainty\n  name: \"{safe_slot}\"\n  desc: \"{safe_label} ({fn_short})\"\n  samples: 100000\n  seed: 3458\n  functions:\n    - name: y\n      expr: x_meas\n      units: {unit}\n      desc: \"{safe_label} ({fn_short})\"\n  inputs:\n    - name: x_meas\n      mean: {mean_s}\n      units: {unit}\n      desc: \"3458A Datalogger Mean ({n} samples)\"\n      uncerts:\n        - name: u_type_a\n          desc: \"Type A Repeatability (s / sqrt(N))\"\n          dist: normal\n          std: {ua_s}\n          degf: {dof}\n          units: {unit}\n"
    )
}

fn build_combined_suncal_yaml(meters: &[(DatalogMeterConfig, Vec<DatalogSample>)]) -> String {
    let mut out = String::from(
        "# Sandia PSL SunCAL Combined Multi-Meter Project (Pandora-3458A Datalogger)\n- mode: uncertainty\n  name: \"datalog_combined_summary\"\n  desc: \"Pandora-3458A Parallel Multi-Meter Datalogger Summary\"\n  samples: 100000\n  seed: 3458\n  functions:\n",
    );
    for (idx, (cfg, _)) in meters.iter().enumerate() {
        let var = format!("m{}", idx + 1);
        let unit = suncal_pint_unit(cfg.function);
        let safe_label = cfg.label.replace('"', "'");
        let fn_short = cfg.function.short_label();
        out.push_str(&format!(
            "    - name: y_{var}\n      expr: {var}\n      units: {unit}\n      desc: \"{safe_label} ({fn_short})\"\n"
        ));
    }
    out.push_str("  inputs:\n");
    for (idx, (cfg, samples)) in meters.iter().enumerate() {
        let st = compute_datalog_stats(samples);
        let var = format!("m{}", idx + 1);
        let unit = suncal_pint_unit(cfg.function);
        let safe_label = cfg.label.replace('"', "'");
        let dof = st.count.saturating_sub(1).max(1);
        let u_a = st.std_uncert_type_a.max(1e-12);
        let mean_s = fmt_signed_sci(st.mean);
        let ua_s = fmt_signed_sci(u_a);
        let n = st.count;
        out.push_str(&format!(
            "    - name: {var}\n      mean: {mean_s}\n      units: {unit}\n      desc: \"{safe_label} ({n} samples)\"\n      uncerts:\n        - name: u_a_{var}\n          desc: \"Type A Repeatability (s / sqrt(N))\"\n          dist: normal\n          std: {ua_s}\n          degf: {dof}\n          units: {unit}\n"
        ));
    }
    out
}

fn write_fallback_suncal_html(
    html_path: &Path,
    title: &str,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
    yaml_filename: &str,
) -> Result<(), String> {
    let ts_now = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let mut rows = String::new();
    for (cfg, samples) in meters {
        let st = compute_datalog_stats(samples);
        let unit = html_escape(cfg.function.unit());
        let tc_str = match compute_datalog_tempco(samples) {
            Some(tc) => format!(
                "{} (R²={:.4})",
                tc.slope_ppm_per_c
                    .map(|p| format!("{p:+.4} ppm/°C"))
                    .unwrap_or_else(|| "N/A".to_string()),
                tc.r_squared
            ),
            None => "—".to_string(),
        };
        rows.push_str(&format!(
            "<tr>\
<td>{}</td>\
<td>{} {}</td>\
<td>{}</td>\
<td>{:.9} {} {}</td>\
<td>{:.4e} {} {}</td>\
<td>{:.4e} {} {}</td>\
<td>{:.4e} {} {}</td>\
<td>{:.4e} {} {} (k={:.2})</td>\
<td>{}</td>\
</tr>\n",
            html_escape(&cfg.label),
            html_escape(cfg.function.short_label()),
            html_escape(&cfg.function.format_range(cfg.range)),
            st.count,
            st.mean,
            unit,
            html_escape(&fmt_signed_ppm_bracket(st.mean_dev_ppm)),
            st.std_dev,
            unit,
            html_escape(&fmt_ppm_bracket(st.std_dev_ppm)),
            st.std_uncert_type_a,
            unit,
            html_escape(&fmt_ppm_bracket(st.std_uncert_type_a_ppm)),
            st.expanded_u_k2,
            unit,
            html_escape(&fmt_ppm_bracket(st.expanded_u_k2_ppm)),
            st.expanded_u_95,
            unit,
            html_escape(&fmt_ppm_bracket(st.expanded_u_95_ppm)),
            st.coverage_k_95,
            html_escape(&tc_str),
        ));
    }
    let html = format!(
        "<!DOCTYPE html>\n\
<html lang=\"en\">\n\
<head>\n\
<meta charset=\"utf-8\">\n\
<title>{title_esc}</title>\n\
<style>\n\
body {{ font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, monospace; background: #ffffff; color: #0f172a; margin: 24px; }}\n\
h1 {{ color: #0f294a; border-bottom: 2px solid #1e3a5f; padding-bottom: 6px; font-size: 20px; }}\n\
p.meta {{ color: #334155; font-size: 13px; }}\n\
table {{ border-collapse: collapse; width: 100%; margin-top: 14px; font-size: 13px; }}\n\
th, td {{ border: 1px solid #cbd5e1; padding: 7px 9px; text-align: left; font-variant-numeric: tabular-nums; }}\n\
th {{ background: #e2e8f0; color: #0f172a; }}\n\
tr:nth-child(even) {{ background: #f8fafc; }}\n\
</style>\n\
</head>\n\
<body>\n\
<h1>{title_esc}</h1>\n\
<p class=\"meta\">Generated: {ts_now} | SunCAL Project YAML: <code>{yaml_esc}</code> | Relative ppm baseline: median of first 4 captured values.</p>\n\
<table>\n\
<thead><tr><th>Meter</th><th>Function / Range</th><th>N</th><th>Mean [Δppm]</th><th>Std Dev s [ppm]</th><th>GUM u_A [ppm]</th><th>Expanded U (k=2) [ppm]</th><th>Expanded U_95 [ppm]</th><th>Tempco</th></tr></thead>\n\
<tbody>\n{rows}</tbody>\n\
</table>\n\
</body>\n\
</html>\n",
        title_esc = html_escape(title),
        yaml_esc = html_escape(yaml_filename),
    );
    std::fs::write(html_path, html)
        .map_err(|e| format!("Write Suncal HTML {}: {e}", html_path.display()))
}

/// Exports individual per-meter Suncal `.yaml` projects AND a combined multi-meter Suncal `.yaml`
/// project, invokes host `suncalf` (when installed) to generate Sandia HTML/PDF reports, and
/// guarantees an `.html` results file is generated alongside every `.yaml`.
pub fn export_datalog_suncal_reports(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<DatalogSuncalExportBundle, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();

    let mut individual_yamls = Vec::with_capacity(meters.len());
    let mut html_reports = Vec::with_capacity(meters.len() + 1);
    let mut host_reports = Vec::new();

    for (cfg, samples) in meters {
        let fname = format!(
            "datalog_{}_{ts}_suncal.yaml",
            sanitize_filename_part(&cfg.slot_id)
        );
        let yaml_path = resolved.join(&fname);
        let yaml = build_single_meter_suncal_yaml(cfg, samples);
        std::fs::write(&yaml_path, yaml)
            .map_err(|e| format!("Write Suncal YAML {}: {e}", yaml_path.display()))?;
        let mut produced_html = None;
        if let Ok(art) = run_host_suncal_on_yaml(&yaml_path) {
            produced_html = art.html_path.clone();
            host_reports.push((cfg.label.clone(), art));
        }
        let html_path = match produced_html {
            Some(p) if p.is_file() => p,
            _ => {
                let fallback = yaml_path.with_extension("html");
                write_fallback_suncal_html(
                    &fallback,
                    &format!("Pandora-3458A SunCAL GUM Results — {}", cfg.label),
                    &[(cfg.clone(), samples.clone())],
                    &fname,
                )?;
                fallback
            }
        };
        html_reports.push((cfg.label.clone(), html_path));
        individual_yamls.push((cfg.label.clone(), yaml_path));
    }

    let comb_fname = format!("datalog_combined_summary_{ts}_suncal.yaml");
    let combined_yaml = resolved.join(&comb_fname);
    std::fs::write(&combined_yaml, build_combined_suncal_yaml(meters)).map_err(|e| {
        format!(
            "Write combined Suncal YAML {}: {e}",
            combined_yaml.display()
        )
    })?;
    let mut comb_html = None;
    if let Ok(art) = run_host_suncal_on_yaml(&combined_yaml) {
        comb_html = art.html_path.clone();
        host_reports.push(("Combined Summary".to_string(), art));
    }
    let comb_html_path = match comb_html {
        Some(p) if p.is_file() => p,
        _ => {
            let fallback = combined_yaml.with_extension("html");
            write_fallback_suncal_html(
                &fallback,
                "Pandora-3458A SunCAL GUM Results — Combined Multi-Meter Summary",
                meters,
                &comb_fname,
            )?;
            fallback
        }
    };
    html_reports.push(("Combined Summary".to_string(), comb_html_path));

    Ok(DatalogSuncalExportBundle {
        individual_yamls,
        combined_yaml,
        html_reports,
        host_reports,
    })
}

pub use pandora_records::{
    detect_datalog_log_version, upgrade_datalog_log_text, DATALOG_CSV_V1_HEADER,
    DATALOG_LOG_HEADER, DATALOG_LOG_SCHEMA_VERSION,
};

/// Formats one [`DatalogSample`] as a schema-v2 pipe-delimited (`|`) log line with lossless
/// escaping for embedded `|`, `\`, `\r`, and `\n`.
pub fn format_datalog_sample_pipe_line(s: &DatalogSample) -> String {
    let ts = s.timestamp_utc.to_rfc3339();
    let elapsed = format!("{:.3}", s.elapsed_secs);
    let val = if !s.value.is_finite() {
        s.value.to_string()
    } else if s.value == 0.0 {
        "0.0000000000".to_string()
    } else if s.value.abs() >= 1.0 && s.value.abs() < 1.0e12 {
        format!("{:.10}", s.value)
    } else {
        // Preserve >= 11 significant digits at sub-unit and very large magnitudes
        // (e.g. 8.5-digit nA / uA / mV readings) without fixed-decimal truncation.
        format!("{:.10e}", s.value)
    };
    let et = s.env_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default();
    let er = s.env_rh_pct.map(|v| format!("{v:.2}")).unwrap_or_default();
    let ep = s
        .env_pressure_hpa
        .map(|v| format!("{v:.2}"))
        .unwrap_or_default();
    let resumed = if s.resumed_after_acal { "1" } else { "0" };
    let gap = s
        .gap_before_s
        .map(|v| format!("{v:.3}"))
        .unwrap_or_default();
    pandora_transport::join_pipe_fields(&[
        ts.as_str(),
        elapsed.as_str(),
        s.slot_id.as_str(),
        s.function_label.as_str(),
        val.as_str(),
        s.unit.as_str(),
        et.as_str(),
        er.as_str(),
        ep.as_str(),
        resumed,
        gap.as_str(),
    ])
}

/// Appends a batch of [`DatalogSample`] entries to a 100 MiB line-boundary rotating
/// pipe-delimited (`|`) datalogger session log (`# pandora_schema_version=2`).
pub fn append_datalog_samples_pipe_log(
    base_path: &Path,
    samples: &[DatalogSample],
) -> std::io::Result<()> {
    if samples.is_empty() {
        return Ok(());
    }
    let headers = vec![
        pandora_transport::format_schema_version_header(DATALOG_LOG_SCHEMA_VERSION),
        DATALOG_LOG_HEADER.to_string(),
    ];
    let mut writer = pandora_transport::RotatingLineWriter::open(base_path.to_path_buf())?
        .with_sync_on_write(true)
        .with_header_lines(headers);
    for s in samples {
        let line = format_datalog_sample_pipe_line(s);
        writer.write_line(&line)?;
    }
    Ok(())
}

/// Exports individual per-meter CSV logs + a timestamp-aligned wide-format combined CSV file
/// where each active meter occupies its own data column and common environmental data is shared.
/// (Explicit user-initiated spreadsheet CSV export.)
pub fn export_datalog_csv(
    dir: &Path,
    meters: &[(DatalogMeterConfig, Vec<DatalogSample>)],
) -> Result<Vec<PathBuf>, String> {
    if meters.is_empty() {
        return Err("No active meters with datalogger data to export.".to_string());
    }
    let resolved = pandora_transport::resolve_app_path(dir);
    std::fs::create_dir_all(&resolved)
        .map_err(|e| format!("Create directory {}: {e}", resolved.display()))?;
    let ts = Utc::now().format("%Y%m%d_%H%M%S").to_string();
    let mut written = Vec::new();

    struct AlignedRow {
        timestamp_utc: DateTime<Utc>,
        elapsed_secs: f64,
        values: Vec<Option<f64>>,
        env_temp_c: Option<f64>,
        env_rh_pct: Option<f64>,
        env_pressure_hpa: Option<f64>,
        resumed_after_acal: bool,
        gap_before_s: Option<f64>,
    }

    let mut aligned: std::collections::BTreeMap<i64, AlignedRow> =
        std::collections::BTreeMap::new();
    let n_meters = meters.len();

    for (m_idx, (cfg, samples)) in meters.iter().enumerate() {
        let p = resolved.join(format!(
            "datalog_{}_{ts}.csv",
            sanitize_filename_part(&cfg.slot_id)
        ));
        let mut f = BufWriter::new(
            File::create(&p).map_err(|e| format!("Create CSV {}: {e}", p.display()))?,
        );
        writeln!(
            f,
            "timestamp_utc,elapsed_secs,slot_id,function,value,unit,env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s"
        )
        .map_err(|e| e.to_string())?;
        for s in samples {
            let et = s.env_temp_c.map(|v| format!("{v:.3}")).unwrap_or_default();
            let er = s.env_rh_pct.map(|v| format!("{v:.2}")).unwrap_or_default();
            let ep = s
                .env_pressure_hpa
                .map(|v| format!("{v:.2}"))
                .unwrap_or_default();
            let gap = s
                .gap_before_s
                .map(|v| format!("{v:.3}"))
                .unwrap_or_default();
            writeln!(
                f,
                "{},{:.3},{},{},{:.10},{},{},{},{},{},{}",
                s.timestamp_utc.to_rfc3339(),
                s.elapsed_secs,
                crate::csv_escape_text(&s.slot_id),
                crate::csv_escape_text(&s.function_label),
                s.value,
                crate::csv_escape_text(cfg.function.ascii_unit()),
                et,
                er,
                ep,
                s.resumed_after_acal,
                gap
            )
            .map_err(|e| e.to_string())?;

            let ts_key = s.timestamp_utc.timestamp_millis();
            let row = aligned.entry(ts_key).or_insert_with(|| AlignedRow {
                timestamp_utc: s.timestamp_utc,
                elapsed_secs: s.elapsed_secs,
                values: vec![None; n_meters],
                env_temp_c: s.env_temp_c,
                env_rh_pct: s.env_rh_pct,
                env_pressure_hpa: s.env_pressure_hpa,
                resumed_after_acal: s.resumed_after_acal,
                gap_before_s: s.gap_before_s,
            });
            row.values[m_idx] = Some(s.value);
            if row.env_temp_c.is_none() {
                row.env_temp_c = s.env_temp_c;
            }
            if row.env_rh_pct.is_none() {
                row.env_rh_pct = s.env_rh_pct;
            }
            if row.env_pressure_hpa.is_none() {
                row.env_pressure_hpa = s.env_pressure_hpa;
            }
            row.resumed_after_acal |= s.resumed_after_acal;
            if let Some(g) = s.gap_before_s {
                row.gap_before_s = Some(row.gap_before_s.map_or(g, |cur| cur.max(g)));
            }
        }
        written.push(p);
    }

    let combined_path = resolved.join(format!("datalog_combined_{ts}.csv"));
    let mut comb = BufWriter::new(
        File::create(&combined_path)
            .map_err(|e| format!("Create CSV {}: {e}", combined_path.display()))?,
    );
    let mut header = String::from("timestamp_utc,elapsed_secs");
    for (cfg, _) in meters {
        let col_hdr = format!(
            "{} ({} {})",
            cfg.label.replace(',', " "),
            cfg.function.short_label(),
            cfg.function.ascii_unit()
        );
        header.push(',');
        header.push_str(&crate::csv_escape_text(&col_hdr));
    }
    header.push_str(",env_temp_c,env_rh_pct,env_pressure_hpa,resumed_after_acal,gap_before_s");
    writeln!(comb, "{header}").map_err(|e| e.to_string())?;

    for row in aligned.values() {
        let mut line = format!("{},{:.3}", row.timestamp_utc.to_rfc3339(), row.elapsed_secs);
        for val in &row.values {
            line.push(',');
            if let Some(v) = val {
                line.push_str(&format!("{v:.10}"));
            }
        }
        let et = row
            .env_temp_c
            .map(|v| format!("{v:.3}"))
            .unwrap_or_default();
        let er = row
            .env_rh_pct
            .map(|v| format!("{v:.2}"))
            .unwrap_or_default();
        let ep = row
            .env_pressure_hpa
            .map(|v| format!("{v:.2}"))
            .unwrap_or_default();
        let gap = row
            .gap_before_s
            .map(|v| format!("{v:.3}"))
            .unwrap_or_default();
        line.push_str(&format!(",{et},{er},{ep},{},{gap}", row.resumed_after_acal));
        writeln!(comb, "{line}").map_err(|e| e.to_string())?;
    }

    written.push(combined_path);
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pandora_instruments::hp3458a::{
        validate_3458a_calstr, HP3458A_ACAL_ALL_TIMEOUT_SECS, HP3458A_CAL_10K_TIMEOUT_SECS,
        HP3458A_CAL_10V_TIMEOUT_SECS, HP3458A_CAL_ZERO_TIMEOUT_SECS, HP3458A_SCAL_TIMEOUT_SECS,
    };

    fn make_sample(slot_id: &str, t: f64, val: f64) -> DatalogSample {
        DatalogSample {
            timestamp_utc: Utc::now(),
            elapsed_secs: t,
            slot_id: slot_id.to_string(),
            value: val,
            unit: "V".to_string(),
            function_label: "DCV".to_string(),
            env_temp_c: Some(23.15),
            env_rh_pct: Some(45.2),
            env_pressure_hpa: Some(1013.2),
            resumed_after_acal: false,
            gap_before_s: None,
            failed_reads_before: None,
        }
    }

    #[test]
    fn adjustment_timeouts_and_calstr_validation_match_manual() {
        assert_eq!(HP3458A_CAL_ZERO_TIMEOUT_SECS, 600);
        assert_eq!(HP3458A_CAL_10V_TIMEOUT_SECS, 180);
        assert_eq!(HP3458A_CAL_10K_TIMEOUT_SECS, 680);
        assert_eq!(HP3458A_SCAL_TIMEOUT_SECS, 15);
        const { assert!(HP3458A_ACAL_ALL_TIMEOUT_SECS >= 900) };

        let exact_75 = "A".repeat(75);
        assert!(validate_3458a_calstr(&exact_75).is_ok());
        let too_long_76 = "A".repeat(76);
        assert!(validate_3458a_calstr(&too_long_76).is_err());
        assert!(validate_3458a_calstr("   ").is_err());
        assert!(validate_3458a_calstr("BAD'QUOTE").is_err());
        assert!(validate_3458a_calstr("BAD;CMD").is_err());
        assert!(validate_3458a_calstr("2026-12-16 732B/742A CALNUM=42").is_ok());
    }

    #[test]
    fn datalog_stats_pdf_suncal_and_csv_exports_succeed() {
        let ep1 = EndpointConfig::Simulated {
            profile: "hp3458a".to_string(),
            pad: 22,
        };
        let ep2 = EndpointConfig::Simulated {
            profile: "hp3458a".to_string(),
            pad: 23,
        };
        let cfg1 = DatalogMeterConfig::default_for_slot("slot_a", "3458A-A", ep1, true);
        let mut cfg2 = DatalogMeterConfig::default_for_slot("slot_b", "3458A-B", ep2, true);
        cfg2.function = DatalogFunction::Ohms4W;
        cfg2.range = Some(10e3);
        cfg2.ocomp = true;
        cfg2.delay_on = true;

        let s1: Vec<DatalogSample> = (0..12)
            .map(|i| {
                make_sample(
                    "slot_a",
                    i as f64 * 2.0,
                    10.000_000 + (i as f64 - 5.5) * 1e-6,
                )
            })
            .collect();
        let s2: Vec<DatalogSample> = (0..12)
            .map(|i| {
                make_sample(
                    "slot_b",
                    i as f64 * 2.0,
                    10_000.000 + (i as f64 - 5.5) * 2e-3,
                )
            })
            .collect();

        let st1 = compute_datalog_stats(&s1);
        assert_eq!(st1.count, 12);
        assert!((st1.mean - 10.0).abs() < 1e-6);
        assert!(st1.std_dev > 0.0);
        assert!(st1.expanded_u_k2 > 0.0);
        assert!(!st1.bin_centers.is_empty());
        assert!(!st1.gum_curve_points.is_empty());
        assert!((st1.env_temp_mean.unwrap() - 23.15).abs() < 1e-9);

        let tmp = std::env::temp_dir().join(format!(
            "pandora_datalog_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let payload = vec![(cfg1, s1), (cfg2, s2)];

        let suncal = export_datalog_suncal_reports(&tmp, &payload).expect("Suncal export");
        assert_eq!(suncal.individual_yamls.len(), 2);
        let comb_yaml = std::fs::read_to_string(&suncal.combined_yaml).expect("read combined yaml");
        assert!(comb_yaml.contains("datalog_combined_summary"));
        assert!(comb_yaml.contains("y_m1"));
        assert!(comb_yaml.contains("y_m2"));

        let csvs = export_datalog_csv(&tmp, &payload).expect("CSV export");
        assert_eq!(csvs.len(), 3);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// Runs `ticks` (offset in seconds from a fixed start, read succeeded) through the gap
    /// tracker the way the engine does, and returns the samples of the good reads.
    fn run_ticks(ticks: &[(i64, bool)]) -> Vec<DatalogSample> {
        let start = DateTime::parse_from_rfc3339("2026-03-14T13:00:00+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let mut tracker = DatalogGapTracker::default();
        let mut out = Vec::new();
        for &(off, ok) in ticks {
            if ok {
                let at = start + chrono::Duration::seconds(off);
                let mut s = make_sample("slot_a", off as f64, 10.0 + off as f64 * 1e-6);
                s.timestamp_utc = at;
                let (gap, failed) = tracker.record_success("slot_a", at);
                s.gap_before_s = gap;
                s.failed_reads_before = failed;
                out.push(s);
            } else {
                tracker.record_failure("slot_a");
            }
        }
        out
    }

    #[test]
    fn gap_is_recorded_on_first_good_sample_after_failed_reads() {
        let s = run_ticks(&[(0, true), (10, false), (20, false), (30, true), (40, true)]);
        assert_eq!(s.len(), 3);
        assert_eq!(s[0].gap_before_s, None);
        assert_eq!(s[1].gap_before_s, Some(30.0));
        assert_eq!(s[1].failed_reads_before, Some(2));
        assert_eq!(s[2].gap_before_s, None);
        assert_eq!(s[2].failed_reads_before, None);
    }

    #[test]
    fn no_failures_means_no_gap_marks() {
        let s = run_ticks(&[(0, true), (10, true), (20, true)]);
        assert!(s
            .iter()
            .all(|x| x.gap_before_s.is_none() && x.failed_reads_before.is_none()));
    }

    #[test]
    fn failures_before_the_first_good_sample_and_after_a_reset_are_not_gaps() {
        let s = run_ticks(&[(0, false), (10, true)]);
        assert_eq!(s[0].gap_before_s, None);

        let mut t = DatalogGapTracker::default();
        let at = Utc::now();
        t.record_success("slot_a", at);
        t.record_failure("slot_a");
        t.reset();
        assert_eq!(t.record_success("slot_a", at), (None, None));
    }

    #[test]
    fn line_segments_split_at_gaps_only() {
        let none = run_ticks(&[(0, true), (10, true), (20, true)]);
        assert_eq!(datalog_line_segments(&none), vec![0..3]);

        let gaps = run_ticks(&[
            (0, true),
            (10, true),
            (20, false),
            (30, true),
            (40, true),
            (50, false),
            (60, true),
        ]);
        assert_eq!(datalog_line_segments(&gaps), vec![0..2, 2..4, 4..5]);
        assert!(datalog_line_segments(&[]).is_empty());
    }

    #[test]
    fn statistics_do_not_depend_on_gap_marks() {
        let with_gap = run_ticks(&[(0, true), (10, false), (20, true), (30, true)]);
        let mut plain = with_gap.clone();
        for s in &mut plain {
            s.gap_before_s = None;
            s.failed_reads_before = None;
        }
        let a = compute_datalog_stats(&with_gap);
        let b = compute_datalog_stats(&plain);
        assert_eq!(a.count, 3);
        assert_eq!(a.count, b.count);
        assert_eq!(a.mean, b.mean);
        assert_eq!(a.std_dev, b.std_dev);
        assert_eq!(a.expanded_u_k2, b.expanded_u_k2);
    }

    #[test]
    fn csv_export_fills_gap_column_only_on_the_marked_row() {
        let samples = run_ticks(&[(0, true), (10, false), (20, false), (30, true), (40, true)]);
        let cfg = DatalogMeterConfig::default_for_slot(
            "slot_a",
            "3458A-A",
            EndpointConfig::Simulated {
                profile: "hp3458a".to_string(),
                pad: 22,
            },
            true,
        );
        let tmp = std::env::temp_dir().join(format!(
            "pandora_datalog_gap_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let files = export_datalog_csv(&tmp, &[(cfg, samples)]).expect("CSV export");
        for f in &files {
            let text = std::fs::read_to_string(f).unwrap();
            let lines: Vec<&str> = text.lines().collect();
            assert!(lines[0].ends_with(",resumed_after_acal,gap_before_s"));
            assert_eq!(lines.len(), 4);
            let last_col = |l: &str| l.rsplit(',').next().unwrap().to_string();
            assert_eq!(last_col(lines[1]), "");
            assert_eq!(last_col(lines[2]), "30.000");
            assert_eq!(last_col(lines[3]), "");
        }
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn six_meter_pdf_suncal_html_time_ticks_ppm_tempco_and_wide_csv() {
        // 1. Engineering time axis units across s, min, h, d, mo
        assert_eq!(datalog_time_axis_unit(45.0).0, "s");
        assert_eq!(datalog_time_axis_unit(900.0).0, "min");
        assert_eq!(datalog_time_axis_unit(36_000.0).0, "h");
        assert_eq!(datalog_time_axis_unit(500_000.0).0, "d");
        assert_eq!(datalog_time_axis_unit(10_000_000.0).0, "mo");
        let (ticks, unit, div, step_u) = choose_datalog_time_ticks(0.0, 3600.0, 6);
        assert_eq!(unit, "min");
        assert!(ticks.len() >= 2 && ticks.len() <= 6);
        assert!(format_datalog_time_tick(ticks[0], unit, div, step_u).ends_with(" min"));

        // 2. Six active meters with shared timestamps and varying ambient temperature
        let t0 = DateTime::parse_from_rfc3339("2026-12-17T01:00:00+00:00")
            .unwrap()
            .with_timezone(&Utc);
        let mut payload = Vec::new();
        for m in 1..=6usize {
            let ep = EndpointConfig::Simulated {
                profile: "hp3458a".to_string(),
                pad: 20 + m as u8,
            };
            let cfg = DatalogMeterConfig::default_for_slot(
                format!("slot_{m}"),
                format!("3458A-{m}"),
                ep,
                true,
            );
            let samples: Vec<DatalogSample> = (0..10)
                .map(|i| {
                    let temp = 22.0 + 0.25 * (i as f64);
                    // Exact +0.5 ppm/C linear tempco on 10 V
                    let val = 10.0 * (1.0 + 0.5e-6 * (temp - 22.0)) + (m as f64) * 1e-6;
                    DatalogSample {
                        timestamp_utc: t0 + chrono::Duration::seconds((i * 10) as i64),
                        elapsed_secs: (i * 10) as f64,
                        slot_id: format!("slot_{m}"),
                        value: val,
                        unit: "V".to_string(),
                        function_label: "DCV".to_string(),
                        env_temp_c: Some(temp),
                        env_rh_pct: Some(45.0),
                        env_pressure_hpa: Some(1013.2),
                        resumed_after_acal: false,
                        gap_before_s: None,
                        failed_reads_before: None,
                    }
                })
                .collect();
            payload.push((cfg, samples));
        }

        // Verify median of first 4 values and tempco regression
        let st = compute_datalog_stats(&payload[0].1);
        assert!(st.std_dev_ppm.is_some());
        assert!(st.expanded_u_k2_ppm.is_some());
        assert!(st.mean_dev_ppm.is_some());
        let tc = compute_datalog_tempco(&payload[0].1).expect("tempco analysis");
        assert!((tc.slope_ppm_per_c.unwrap() - 0.5).abs() < 1e-3);
        assert!(tc.r_squared > 0.999);

        let tmp = std::env::temp_dir().join(format!(
            "pandora_datalog_6m_test_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));

        // 4. Suncal export -> valid indented YAML + HTML results for all 6 meters + combined
        let suncal = export_datalog_suncal_reports(&tmp, &payload).expect("Suncal export");
        assert_eq!(suncal.individual_yamls.len(), 6);
        assert_eq!(suncal.html_reports.len(), 7);
        let single_yaml = std::fs::read_to_string(&suncal.individual_yamls[0].1).unwrap();
        assert!(single_yaml.contains("\n  functions:\n    - name: y\n      expr: x_meas\n"));
        assert!(single_yaml.contains("\n      uncerts:\n        - name: u_type_a\n"));
        let comb_yaml = std::fs::read_to_string(&suncal.combined_yaml).unwrap();
        assert!(comb_yaml.contains("\n  functions:\n    - name: y_m1\n      expr: m1\n"));
        assert!(comb_yaml.contains("y_m6"));
        for (_, html_p) in &suncal.html_reports {
            let html = std::fs::read_to_string(html_p).expect("read Suncal HTML");
            assert!(html.to_ascii_lowercase().contains("<html"));
        }

        // 5. Combined CSV -> wide format, timestamp-aligned with 6 meter columns
        let csvs = export_datalog_csv(&tmp, &payload).expect("CSV export");
        assert_eq!(csvs.len(), 7);
        let comb_csv = std::fs::read_to_string(csvs.last().unwrap()).unwrap();
        let lines: Vec<&str> = comb_csv.lines().collect();
        assert_eq!(lines.len(), 11, "1 header + 10 aligned timestamps");
        assert!(lines[0].contains("3458A-1 (DCV V),3458A-2 (DCV V)"));
        assert!(lines[0].contains("3458A-6 (DCV V),env_temp_c,env_rh_pct,env_pressure_hpa"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn relative_ppm_suppressed_below_0_001_percent_of_range() {
        // 10 V range: 0.001% = 100 uV (1e-4 V).
        assert!(!signal_supports_relative_ppm(0.0, Some(10.0)));
        assert!(!signal_supports_relative_ppm(1.0e-7, Some(10.0)));
        assert!(!signal_supports_relative_ppm(-9.9e-5, Some(10.0)));
        assert!(signal_supports_relative_ppm(1.0e-4, Some(10.0)));
        assert!(signal_supports_relative_ppm(-1.0e-4, Some(10.0)));
        assert!(signal_supports_relative_ppm(10.0, Some(10.0)));

        // Auto-range DCV with shorted input (~0.2 uV) resolves to 100 mV range (0.001% = 1 uV).
        let auto_dcv = effective_datalog_range(DatalogFunction::DcVolts, None, 2.0e-7);
        assert_eq!(auto_dcv, Some(0.1));
        assert!(!signal_supports_relative_ppm(2.0e-7, auto_dcv));
        assert!(signal_supports_relative_ppm(1.0e-6, auto_dcv));

        // Non-finite signals never enable relative ppm.
        assert!(!signal_supports_relative_ppm(f64::NAN, Some(10.0)));
        assert!(!signal_supports_relative_ppm(f64::INFINITY, Some(10.0)));
    }

    #[test]
    fn datalogger_student_t_factor_and_pipe_log_preserve_jcgm_k_and_9_sig_digits() {
        let refs = [
            (11usize, 2.200_99_f64),
            (12, 2.178_81),
            (16, 2.119_91),
            (26, 2.055_53),
            (30, 2.042_27),
            (51, 2.007_58),
            (121, 1.979_76),
            (500, 1.964_72),
        ];
        for (dof, expected) in refs {
            let k = student_t_95_factor(dof);
            assert!(
                k >= expected * (1.0 - 1.0e-5) && (k - expected).abs() / expected < 5.0e-4,
                "student_t_95_factor({dof}) = {k}, expected {expected}"
            );
        }

        let vals = [
            0.001_000_000_123_f64,
            0.001_000_001_23,
            1.000_001_23e-5,
            1.234_567_89e-7,
            1.234_567_89e-9,
            10.000_000_123,
        ];
        for v in vals {
            let sample = DatalogSample {
                timestamp_utc: Utc::now(),
                elapsed_secs: 1.0,
                slot_id: "slot_0".into(),
                function_label: "DCV".into(),
                value: v,
                unit: "V".into(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                resumed_after_acal: false,
                gap_before_s: None,
                failed_reads_before: None,
            };
            let line = format_datalog_sample_pipe_line(&sample);
            let fields: Vec<&str> = line.split('|').collect();
            let parsed: f64 = fields[4].parse().expect("parse formatted value");
            let rel_err = (parsed - v).abs() / v.abs();
            assert!(
                rel_err < 1.0e-9,
                "value {v:e} logged as '{}' lost precision (rel_err={rel_err:e})",
                fields[4]
            );
        }
    }
}
