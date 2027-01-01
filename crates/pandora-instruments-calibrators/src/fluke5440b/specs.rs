//! Published DC voltage uncertainty, stability, linearity, and range specifications
//! for the Fluke 5440A/B Direct Voltage Calibrator (Table 1-3, Fluke 5440B Operator Manual).

use serde::{Deserialize, Serialize};

/// Specification interval for the Fluke 5440A/B Direct Voltage Calibrator.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke5440bCalWindow {
    /// 24-hour stability (constant ambient ±1 °C, 0.1–1 Hz).
    Hours24,
    /// 30 days, ±5 °C from external calibration temperature.
    Days30,
    /// 90 days, ±5 °C from external calibration temperature (default).
    #[default]
    Days90,
    /// 180 days, ±5 °C from external calibration temperature.
    Days180,
    /// 1 year, ±5 °C from external calibration temperature.
    Year1,
}

/// Published Fluke 5440B DCV range specification record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fluke5440bRangeSpec {
    pub label: &'static str,
    pub divider_mode: bool,
    pub min_volts: f64,
    pub max_volts: f64,
    pub resolution_volts: f64,
    /// Relative uncertainty vs. calibration standards (±ppm of output).
    pub rel_24h_ppm: f64,
    pub rel_30d_ppm: f64,
    pub rel_90d_ppm: f64,
    pub rel_180d_ppm: f64,
    pub rel_1y_ppm: f64,
    /// Absolute floor (µV) for 24h stability vs. 30d/90d/180d/1y uncertainty.
    pub floor_24h_uv: f64,
    pub floor_uv: f64,
    /// Calibration standard traceability adder (Fluke 732A / 752A vs. National Standards, ±ppm).
    pub standard_traceability_ppm: f64,
    /// Linearity specification (±ppm of output + µV).
    pub linearity_ppm: f64,
    pub linearity_floor_uv: f64,
}

/// Published Fluke 5440B normal OUTPUT ranges (`0 V .. 1100 V`).
pub const FLUKE_5440B_NORMAL_RANGES: [Fluke5440bRangeSpec; 4] = [
    Fluke5440bRangeSpec {
        label: "0 V to 11 V",
        divider_mode: false,
        min_volts: 0.0,
        max_volts: 11.0,
        resolution_volts: 1e-6,
        rel_24h_ppm: 0.3,
        rel_30d_ppm: 1.5,
        rel_90d_ppm: 2.0,
        rel_180d_ppm: 2.5,
        rel_1y_ppm: 3.5,
        floor_24h_uv: 3.0,
        floor_uv: 5.0,
        standard_traceability_ppm: 1.5,
        linearity_ppm: 0.5,
        linearity_floor_uv: 1.5,
    },
    Fluke5440bRangeSpec {
        label: "11 V to 22 V",
        divider_mode: false,
        min_volts: 11.0,
        max_volts: 22.0,
        resolution_volts: 1e-6,
        rel_24h_ppm: 0.4,
        rel_30d_ppm: 1.5,
        rel_90d_ppm: 2.0,
        rel_180d_ppm: 2.5,
        rel_1y_ppm: 3.5,
        floor_24h_uv: 4.0,
        floor_uv: 8.0,
        standard_traceability_ppm: 1.5,
        linearity_ppm: 0.5,
        linearity_floor_uv: 3.0,
    },
    Fluke5440bRangeSpec {
        label: "22 V to 275 V",
        divider_mode: false,
        min_volts: 22.0,
        max_volts: 275.0,
        resolution_volts: 10e-6,
        rel_24h_ppm: 0.3,
        rel_30d_ppm: 2.5,
        rel_90d_ppm: 3.5,
        rel_180d_ppm: 4.5,
        rel_1y_ppm: 6.0,
        floor_24h_uv: 50.0,
        floor_uv: 100.0,
        standard_traceability_ppm: 1.7,
        linearity_ppm: 0.5,
        linearity_floor_uv: 40.0,
    },
    Fluke5440bRangeSpec {
        label: "275 V to 1100 V",
        divider_mode: false,
        min_volts: 275.0,
        max_volts: 1100.0,
        resolution_volts: 100e-6,
        rel_24h_ppm: 0.3,
        rel_30d_ppm: 2.5,
        rel_90d_ppm: 3.5,
        rel_180d_ppm: 4.5,
        rel_1y_ppm: 6.0,
        floor_24h_uv: 200.0,
        floor_uv: 400.0,
        standard_traceability_ppm: 2.0,
        linearity_ppm: 1.0,
        linearity_floor_uv: 200.0,
    },
];

/// Published Fluke 5440B DIVIDED OUTPUT ranges (`0 mV .. 220 mV`, `0.22 V .. 2.2 V`).
pub const FLUKE_5440B_DIVIDER_RANGES: [Fluke5440bRangeSpec; 2] = [
    Fluke5440bRangeSpec {
        label: "0 mV to 220 mV (Divider)",
        divider_mode: true,
        min_volts: 0.0,
        max_volts: 0.22,
        resolution_volts: 1e-8,
        rel_24h_ppm: 0.5,
        rel_30d_ppm: 4.0,
        rel_90d_ppm: 5.0,
        rel_180d_ppm: 6.5,
        rel_1y_ppm: 10.0,
        floor_24h_uv: 0.2,
        floor_uv: 0.5,
        standard_traceability_ppm: 4.0,
        linearity_ppm: 0.5,
        linearity_floor_uv: 0.2,
    },
    Fluke5440bRangeSpec {
        label: "0.22 V to 2.2 V (Divider)",
        divider_mode: true,
        min_volts: 0.22,
        max_volts: 2.2,
        resolution_volts: 1e-7,
        rel_24h_ppm: 0.5,
        rel_30d_ppm: 3.5,
        rel_90d_ppm: 4.5,
        rel_180d_ppm: 6.0,
        rel_1y_ppm: 8.0,
        floor_24h_uv: 0.5,
        floor_uv: 1.0,
        standard_traceability_ppm: 2.0,
        linearity_ppm: 0.7,
        linearity_floor_uv: 0.3,
    },
];

/// Maximum DC voltage supported on the normal OUTPUT terminals.
pub const FLUKE_5440B_MAX_VOLTS: f64 = 1100.0;

/// Maximum DC voltage supported on the DIVIDED OUTPUT terminals.
pub const FLUKE_5440B_DIVIDER_MAX_VOLTS: f64 = 2.2;

/// Voltage threshold above which the 5440A/B trips to Standby upon `SOUT` (Section 4-16).
pub const FLUKE_5440B_HV_STBY_THRESHOLD_V: f64 = 22.0;

/// Look up the matching Fluke 5440B range specification for a given output voltage.
pub fn lookup_fluke5440b_range(
    volts: f64,
    divider_mode: bool,
) -> Option<&'static Fluke5440bRangeSpec> {
    if !volts.is_finite() {
        return None;
    }
    let abs = volts.abs();
    if divider_mode {
        if abs <= 0.22 + 1e-9 {
            Some(&FLUKE_5440B_DIVIDER_RANGES[0])
        } else if abs <= 2.2 + 1e-9 {
            Some(&FLUKE_5440B_DIVIDER_RANGES[1])
        } else {
            None
        }
    } else if abs <= 11.0 + 1e-9 {
        Some(&FLUKE_5440B_NORMAL_RANGES[0])
    } else if abs <= 22.0 + 1e-9 {
        Some(&FLUKE_5440B_NORMAL_RANGES[1])
    } else if abs <= 275.0 + 1e-9 {
        Some(&FLUKE_5440B_NORMAL_RANGES[2])
    } else if abs <= 1100.0 + 1e-9 {
        Some(&FLUKE_5440B_NORMAL_RANGES[3])
    } else {
        None
    }
}

/// Absolute DCV uncertainty in Volts for the Fluke 5440B at `volts` for `window`.
///
/// When `include_national_standards` is true (default for absolute calibration uncertainty),
/// adds the published Fluke 732A/752A traceability uncertainty algebraically per Table 1-3.
pub fn fluke5440b_uncertainty_abs_volts(
    volts: f64,
    window: Fluke5440bCalWindow,
    divider_mode: bool,
    include_national_standards: bool,
) -> Option<f64> {
    let spec = lookup_fluke5440b_range(volts, divider_mode)?;
    let (base_ppm, floor_uv) = match window {
        Fluke5440bCalWindow::Hours24 => (spec.rel_24h_ppm, spec.floor_24h_uv),
        Fluke5440bCalWindow::Days30 => (spec.rel_30d_ppm, spec.floor_uv),
        Fluke5440bCalWindow::Days90 => (spec.rel_90d_ppm, spec.floor_uv),
        Fluke5440bCalWindow::Days180 => (spec.rel_180d_ppm, spec.floor_uv),
        Fluke5440bCalWindow::Year1 => (spec.rel_1y_ppm, spec.floor_uv),
    };
    let total_ppm = if include_national_standards && window != Fluke5440bCalWindow::Hours24 {
        base_ppm + spec.standard_traceability_ppm
    } else {
        base_ppm
    };
    Some(volts.abs() * total_ppm * 1e-6 + floor_uv * 1e-6)
}

/// Relative DCV uncertainty in ppm for non-zero voltages (`None` at 0 V).
pub fn fluke5440b_uncertainty_ppm(
    volts: f64,
    window: Fluke5440bCalWindow,
    divider_mode: bool,
    include_national_standards: bool,
) -> Option<f64> {
    let abs = volts.abs();
    if abs < 1e-12 {
        return None;
    }
    let abs_v =
        fluke5440b_uncertainty_abs_volts(volts, window, divider_mode, include_national_standards)?;
    Some((abs_v / abs) * 1e6)
}
