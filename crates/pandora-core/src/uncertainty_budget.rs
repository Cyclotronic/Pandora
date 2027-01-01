//! Test Points Uncertainty Budget Editor model, per-point uncertainty recalculation
//! (source calibrator + reference meter + external shunt/divider + custom contributors),
//! and detailed multi-page Vector PDF Uncertainty Calculation Report generator.

use crate::datron_specs::{
    lookup_datron_cal_uncertainty, lookup_datron_spec, lookup_datron_zero_spec, DatronSpecInterval,
};
use crate::fluke57xx_specs::SpecConfidence;
use crate::manual_specs::{
    compute_tur, fluke_5790a_acv_uncert_ppm_checked, meter_3458a_uncertainty_for_tier,
    meter_3458a_zero_uncertainty_ppm_fs, CalInterval,
};
use crate::protocol::{CalibratorFamily, EditableTestPoint, PointDetectorChoice, RunConfiguration};
use crate::report::ReportError;
use chrono::Utc;
use pandora_instruments::datron1271::{
    datron1271_uncertainty_for_value, Datron1271CalWindow, Datron1271Function,
};
use pandora_instruments::datron1281::{
    datron1281_uncertainty_for_value, Datron1281CalWindow, Datron1281Function,
};
use pandora_instruments::datron4950::{
    datron4950_uncertainty_for_value, Datron4950CalWindow, Datron4950Function,
};
use pandora_instruments::fluke8508a::{
    fluke8508a_uncertainty_for_value, Fluke8508aCalWindow, Fluke8508aFunction,
};
use pandora_instruments::hp34420a::{
    hp34420a_uncertainty_for_value, Hp34420aCalWindow, Hp34420aFunction,
};
use pandora_instruments::keithley182::{keithley182_uncertainty_for_value, Keithley182CalWindow};
use pandora_instruments::keithley2001::{
    keithley2001_uncertainty_for_value, Keithley2001CalWindow, Keithley2001Function,
};
use pandora_instruments::keithley2002::{
    keithley2002_uncertainty_for_value, Keithley2002CalWindow, Keithley2002Function,
};
use pandora_instruments::keithley2182::{
    keithley2182_uncertainty_for_value, Keithley2182CalWindow, Keithley2182Function,
    Keithley2182Variant,
};
use pandora_instruments::siglent_sdm3065x::{
    sdm3065x_uncertainty_for_value, SiglentSdm3065xCalWindow, SiglentSdm3065xFunction,
};
use pandora_instruments::CalFunction;
use printpdf::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

const DEJAVU_SANS_MONO_TTF: &[u8] = include_bytes!("../assets/DejaVuSansMono.ttf");

/// Reference instrument model selected for uncertainty evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceInstrumentKind {
    /// HP / Agilent / Keysight 3458A (using configured `meter_ref_tier`).
    #[default]
    Hp3458A,
    /// Fluke 5790A / 5790B AC Measurement Standard (for ACV/ACI points; falls back to 3458A on DC/OHM).
    Fluke5790A,
    /// Keithley Model 2001 7.5-digit DMM (printed specs, plus Model 1801 preamp ranges).
    Keithley2001,
    /// Keithley Model 2002 8.5-digit DMM (printed Enhanced / Normal Mode RMS specs).
    Keithley2002,
    /// Datron / Wavetek Model 1271 8.5-digit Automated Systems DMM (printed specs).
    Datron1271,
    /// Datron / Wavetek Model 1281 8.5-digit Standards Lab DMM (printed specs).
    Datron1281,
    /// Datron / Wavetek Model 4950 Multifunction Transfer Standard (printed transfer-stability specs).
    Datron4950,
    /// Fluke 8508A 8.5-digit Reference Multimeter (printed specs).
    Fluke8508a,
    /// HP / Agilent / Keysight 34420A 7.5-digit NanoVolt / Micro-Ohm Meter (printed specs).
    Hp34420a,
    /// Keithley Model 182 / 182-M 6.5-digit Sensitive Digital Voltmeter (printed specs).
    Keithley182,
    /// Keithley Model 2182 7.5-digit Dual-Channel Nanovoltmeter (printed specs).
    Keithley2182,
    /// Keithley Model 2182A 7.5-digit Dual-Channel Nanovoltmeter (printed specs).
    Keithley2182A,
    /// Siglent SDM3065X 6.5-digit Digital Multimeter (published datasheet specs).
    SiglentSdm3065x,
}

impl ReferenceInstrumentKind {
    pub const fn from_primary_dmm(dmm: crate::PrimaryReferenceDmm) -> Self {
        match dmm {
            crate::PrimaryReferenceDmm::Hp3458A => Self::Hp3458A,
            crate::PrimaryReferenceDmm::Datron1271 => Self::Datron1271,
            crate::PrimaryReferenceDmm::Datron1281 => Self::Datron1281,
            crate::PrimaryReferenceDmm::Datron4950 => Self::Datron4950,
            crate::PrimaryReferenceDmm::Fluke8508a => Self::Fluke8508a,
            crate::PrimaryReferenceDmm::Keithley2001 => Self::Keithley2001,
            crate::PrimaryReferenceDmm::Keithley2002 => Self::Keithley2002,
            crate::PrimaryReferenceDmm::Hp34420a => Self::Hp34420a,
            crate::PrimaryReferenceDmm::Keithley182 => Self::Keithley182,
            crate::PrimaryReferenceDmm::Keithley2182 => Self::Keithley2182,
            crate::PrimaryReferenceDmm::SiglentSdm3065x => Self::SiglentSdm3065x,
        }
    }

    pub const ALL: [Self; 13] = [
        Self::Hp3458A,
        Self::Fluke5790A,
        Self::Keithley2001,
        Self::Keithley2002,
        Self::Datron1271,
        Self::Datron1281,
        Self::Datron4950,
        Self::Fluke8508a,
        Self::Hp34420a,
        Self::Keithley182,
        Self::Keithley2182,
        Self::Keithley2182A,
        Self::SiglentSdm3065x,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hp3458A => "HP 3458A",
            Self::Fluke5790A => "Fluke 5790A/B",
            Self::Keithley2001 => "Keithley 2001",
            Self::Keithley2002 => "Keithley 2002",
            Self::Datron1271 => "Datron 1271",
            Self::Datron1281 => "Datron 1281",
            Self::Datron4950 => "Datron 4950",
            Self::Fluke8508a => "Fluke 8508A",
            Self::Hp34420a => "HP 34420A",
            Self::Keithley182 => "Keithley 182",
            Self::Keithley2182 => "Keithley 2182",
            Self::Keithley2182A => "Keithley 2182A",
            Self::SiglentSdm3065x => "Siglent SDM3065X",
        }
    }
}

/// Named additional uncertainty contributor (e.g. external shunt, divider, thermal EMF,
/// calibration standard, or burden/lead contributor) evaluated as:
/// `u_ppm = (ppm_of_value + ppm_of_range * (range_si / |value|) + (floor_abs_si / |value|) * 1e6) / divisor`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UncertaintyContributor {
    pub name: String,
    /// Function filter: `"ALL"`, `"DCV"`, `"ACV"`, `"DCI"`, `"ACI"`, `"OHM"`, or `"OHM2W"`.
    #[serde(default = "default_all_filter")]
    pub function_filter: String,
    /// Proportional term in ppm of value.
    #[serde(default)]
    pub ppm_of_value: f64,
    /// Range-proportional term in ppm of active range (`range_si / |value|`).
    #[serde(default)]
    pub ppm_of_range: f64,
    /// Fixed floor term in base SI units (`V`, `A`, or `Ω`).
    #[serde(default)]
    pub floor_abs_si: f64,
    /// Coverage divisor (`1.0` when already expanded k=2 / 95%, `1.7320508` for rectangular half-width to 1-sigma then ×2).
    #[serde(default = "default_divisor")]
    pub divisor: f64,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

fn default_all_filter() -> String {
    "ALL".to_string()
}

fn default_divisor() -> f64 {
    1.0
}

fn default_true() -> bool {
    true
}

impl Default for UncertaintyContributor {
    fn default() -> Self {
        Self {
            name: "Custom Contributor".to_string(),
            function_filter: "ALL".to_string(),
            ppm_of_value: 0.0,
            ppm_of_range: 0.0,
            floor_abs_si: 0.0,
            divisor: 1.0,
            enabled: true,
        }
    }
}

impl UncertaintyContributor {
    pub fn applies_to(&self, func: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let f = self.function_filter.trim().to_ascii_uppercase();
        if f.is_empty() || f == "ALL" || f == "*" {
            return true;
        }
        let target = func.trim().to_ascii_uppercase();
        f == target
            || (f == "OHM"
                && matches!(
                    target.as_str(),
                    "OHM" | "OHMF" | "OHM2W" | "RES4W" | "RES2W"
                ))
    }

    pub fn evaluate_ppm(&self, nominal_si: f64, range_si: f64) -> f64 {
        let mag = nominal_si.abs();
        if !mag.is_finite() || mag <= 1e-15 {
            return 0.0;
        }
        let range_eff = if range_si.is_finite() && range_si > 0.0 {
            range_si
        } else {
            mag
        };
        let raw_ppm = self.ppm_of_value
            + self.ppm_of_range * (range_eff / mag)
            + (self.floor_abs_si / mag) * 1.0e6;
        let div = if self.divisor.is_finite() && self.divisor > 0.0 {
            self.divisor
        } else {
            1.0
        };
        (raw_ppm / div).max(0.0)
    }
}

/// Persisted operator uncertainty overrides & additional contributors edited in the
/// **Test Points Uncertainty Editor**.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct UncertaintyBudgetConfig {
    /// Confidence level for printed specifications (`95%` default per metrology policy).
    #[serde(default)]
    pub spec_confidence: SpecConfidence,
    /// Reference instrument model used in uncertainty calculations and PDF review reports.
    #[serde(default)]
    pub reference_instrument: ReferenceInstrumentKind,
    /// Optional global source calibration-standard uncertainty (ppm) combined with relative-to-standards specs
    /// (or overriding factory calibration uncertainty on Datron 4708/4808 absolute budgets).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cal_std_uncert_ppm: Option<f64>,
    /// Whether to automatically include printed factory Calibration Uncertainty in Datron 90d/1y absolute source budgets.
    #[serde(default = "default_true")]
    pub include_datron_factory_cal_uncert: bool,
    /// Optional global additional reference meter uncertainty (ppm, RSS-combined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ref_meter_extra_uncert_ppm: Option<f64>,
    /// Optional external current shunt uncertainty (ppm, applied to DCI & ACI points, RSS-combined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shunt_uncert_ppm: Option<f64>,
    /// Optional external voltage divider / transfer standard uncertainty (ppm, applied to DCV & ACV points, RSS-combined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divider_uncert_ppm: Option<f64>,
    /// Named additional uncertainty contributors (`ppm of value`, `ppm of range`, `floor SI`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_contributors: Vec<UncertaintyContributor>,
    /// Per-point source calibrator specification overrides (ppm), keyed by [`point_uncertainty_key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_point_source_overrides: BTreeMap<String, f64>,
    /// Per-point source calibrator absolute SI specification overrides (in base unit V, A, Ω),
    /// keyed by [`point_uncertainty_key`]. Works on both zero points and non-zero points.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_point_source_abs_overrides: BTreeMap<String, f64>,
    /// Per-point reference instrument uncertainty overrides (ppm), keyed by [`point_uncertainty_key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_point_ref_overrides: BTreeMap<String, f64>,
    /// Per-point additional uncertainty contributor (ppm, RSS-combined), keyed by [`point_uncertainty_key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_point_extra_overrides: BTreeMap<String, f64>,
}

/// Parsed user entry for a per-point uncertainty override (relative ppm/% or absolute SI).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UncertaintyOverrideValue {
    RelativePpm(f64),
    AbsoluteSi(f64),
}

/// Parses an operator uncertainty override string supporting:
/// - Relative: `"12.5"`, `"12.5 ppm"`, `"0.01%"` (1% = 10,000 ppm)
/// - Absolute SI / exponent: `"5 uV"`, `"5 µV"`, `"2.5 mV"`, `"1e-6 V"`, `"3 mOhm"`, `"3 mΩ"`, `"10 nA"`
///
/// On zero points (`is_zero == true`), bare numbers without `%` or `ppm` are treated as base SI units
/// (e.g. `"1e-6"` -> `1e-6` V/A/Ω).
pub fn parse_uncertainty_override_input(
    raw: &str,
    is_zero: bool,
) -> Option<UncertaintyOverrideValue> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let s_clean = s.trim_start_matches('±').trim_start_matches("+/-").trim();
    let mut split_at = 0usize;
    let bytes = s_clean.as_bytes();
    while split_at < bytes.len() {
        let b = bytes[split_at];
        if b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-' | b'e' | b'E') {
            split_at += 1;
        } else {
            break;
        }
    }
    if split_at == 0 {
        return None;
    }
    let num: f64 = s_clean[..split_at].parse().ok()?;
    if !num.is_finite() || num <= 0.0 {
        return None;
    }
    let unit = s_clean[split_at..].trim();
    if unit.is_empty() {
        return Some(if is_zero {
            UncertaintyOverrideValue::AbsoluteSi(num)
        } else {
            UncertaintyOverrideValue::RelativePpm(num)
        });
    }
    let u_low = unit.to_ascii_lowercase();
    if u_low == "ppm" {
        return Some(UncertaintyOverrideValue::RelativePpm(num));
    }
    if u_low == "%" || u_low == "pct" {
        return Some(UncertaintyOverrideValue::RelativePpm(num * 10_000.0));
    }
    // Check SI prefix + optional physical unit (V, A, Ohm, Ω, Hz)
    let prefix_mult = [
        ('p', 1e-12),
        ('n', 1e-9),
        ('u', 1e-6),
        ('µ', 1e-6),
        ('μ', 1e-6),
        ('m', 1e-3),
        ('k', 1e3),
        ('K', 1e3),
        ('M', 1e6),
        ('G', 1e9),
    ]
    .into_iter()
    .find_map(|(ch, mult)| unit.strip_prefix(ch).map(|rest| (mult, rest)));
    let is_base_unit = |rest: &str| {
        let r = rest.trim().to_ascii_lowercase();
        matches!(r.as_str(), "" | "v" | "a" | "ohm" | "ohms" | "ω" | "hz")
    };
    if let Some((mult, rest)) = prefix_mult {
        if is_base_unit(rest) {
            return Some(UncertaintyOverrideValue::AbsoluteSi(num * mult));
        }
    }
    if is_base_unit(unit) {
        return Some(UncertaintyOverrideValue::AbsoluteSi(num));
    }
    None
}

/// Canonical stable key for per-point uncertainty overrides (`"FUNC|nominal|freq_hz"`).
pub fn point_uncertainty_key(func: &str, nominal_si: f64, freq_hz: f64) -> String {
    format!(
        "{}|{:.9e}|{:.6e}",
        func.trim().to_ascii_uppercase(),
        nominal_si,
        freq_hz
    )
}

/// Complete recalculated uncertainty breakdown for a single test point.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PointUncertaintyBreakdown {
    pub point_key: String,
    pub function: String,
    pub range_token: String,
    pub nominal_si: f64,
    pub unit: String,
    pub freq_hz: f64,
    pub source_model_label: String,
    pub source_basis_label: String,
    pub source_gain_ppm: Option<f64>,
    pub source_floor_si: Option<f64>,
    pub source_printed_ppm: Option<f64>,
    pub source_cal_std_ppm: Option<f64>,
    pub source_override_ppm: Option<f64>,
    pub effective_source_ppm: Option<f64>,
    /// Absolute source tolerance in base SI units (`V`, `A`, or `Ω`) — populated for both
    /// non-zero points and exact zero points (`0 V`, `0 A`, `0 Ω` short) where relative ppm is undefined.
    #[serde(default)]
    pub source_tolerance_abs_si: Option<f64>,
    pub ref_instrument_label: String,
    pub ref_printed_ppm: Option<f64>,
    pub ref_override_ppm: Option<f64>,
    /// Absolute reference instrument uncertainty in base SI units (`V`, `A`, or `Ω`),
    /// including exact zero-point floor specifications.
    #[serde(default)]
    pub ref_tolerance_abs_si: Option<f64>,
    pub extra_contributors: Vec<(String, f64)>,
    pub extra_rss_ppm: f64,
    pub combined_ref_ppm: Option<f64>,
    pub tur: Option<f64>,
    pub formula_summary: String,
}

/// Formats a physical quantity in base SI units (`V`, `A`, `Ω`, `Hz`) using engineering prefixes
/// (`p`, `n`, `µ`, `m`, `""`, `k`, `M`, `G`) with clean significant digits.
pub fn format_engineering_si(value: f64, base_unit: &str) -> String {
    if !value.is_finite() {
        return "—".to_string();
    }
    let unit = base_unit.trim();
    let mag = value.abs();
    if mag == 0.0 {
        return if unit.is_empty() {
            "0.000".to_string()
        } else {
            format!("0.000 {unit}")
        };
    }
    let (scale, prefix) = if mag >= 1.0e9 {
        (1.0e9, "G")
    } else if mag >= 1.0e6 {
        (1.0e6, "M")
    } else if mag >= 1.0e3 {
        (1.0e3, "k")
    } else if mag >= 1.0 {
        (1.0, "")
    } else if mag >= 1.0e-3 {
        (1.0e-3, "m")
    } else if mag >= 1.0e-6 {
        (1.0e-6, "µ")
    } else if mag >= 1.0e-9 {
        (1.0e-9, "n")
    } else {
        (1.0e-12, "p")
    };
    let scaled = value / scale;
    let abs_scaled = scaled.abs();
    let decimals = if abs_scaled >= 100.0 {
        2
    } else if abs_scaled >= 10.0 {
        3
    } else {
        4
    };
    let num = format!("{scaled:.decimals$}");
    let trimmed = if num.contains('.') {
        let t = num.trim_end_matches('0').trim_end_matches('.');
        t.to_string()
    } else {
        num
    };
    if unit.is_empty() {
        format!("{trimmed}{prefix}")
    } else {
        format!("{trimmed} {prefix}{unit}")
    }
}

/// Formats a relative uncertainty/tolerance value automatically in `ppm` when `|ppm| <= 1000`,
/// or converted to `%` (`ppm / 10_000`) when `|ppm| > 1000`.
pub fn format_ppm_or_percent(ppm: f64) -> String {
    if !ppm.is_finite() {
        return "—".to_string();
    }
    if ppm.abs() > 1000.0 {
        let pct = ppm / 10_000.0;
        if pct.abs() >= 10.0 {
            format!("{pct:.2} %")
        } else if pct.abs() >= 1.0 {
            format!("{pct:.3} %")
        } else {
            format!("{pct:.4} %")
        }
    } else if ppm.abs() >= 100.0 {
        format!("{ppm:.1} ppm")
    } else {
        format!("{ppm:.2} ppm")
    }
}

fn datron_zero_range_fs_from_token(fc: &str, range_token: &str) -> f64 {
    let tok = range_token.trim().to_ascii_uppercase();
    let code = tok
        .strip_prefix('R')
        .and_then(|s| s.parse::<u8>().ok())
        .unwrap_or(0);
    match fc {
        "DCV" | "ACV" => match code {
            1 => 100.0e-6,
            2 => 1.0e-3,
            3 => 10.0e-3,
            4 => 100.0e-3,
            5 => 1.0,
            6 => 10.0,
            7 => 100.0,
            8 => 1000.0,
            _ => 10.0,
        },
        "DCI" | "ACI" => match code {
            1 => 100.0e-6,
            2 => 1.0e-3,
            3 => 10.0e-3,
            4 => 100.0e-3,
            5 => 1.0,
            6 => 10.0,
            _ => 10.0e-3,
        },
        _ => 0.0,
    }
}

fn map_cal_function(func: &str) -> Option<CalFunction> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(CalFunction::DcVolts),
        "ACV" => Some(CalFunction::AcVolts),
        "DCI" => Some(CalFunction::DcCurrent),
        "ACI" => Some(CalFunction::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(CalFunction::Resistance4W),
        "OHM2W" | "RES2W" => Some(CalFunction::Resistance2W),
        "WBV" | "WB" => Some(CalFunction::WidebandAc),
        _ => None,
    }
}

fn map_datron1271_function(func: &str, true_ohms: bool) -> Option<Datron1271Function> {
    match func.to_ascii_uppercase().as_str() {
        "DCV" => Some(Datron1271Function::DcVolts),
        "ACV" | "WBV" | "WB" => Some(Datron1271Function::AcVolts),
        "DCI" => Some(Datron1271Function::DcCurrent),
        "ACI" => Some(Datron1271Function::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(if true_ohms {
            Datron1271Function::TrueOhms
        } else {
            Datron1271Function::Resistance4W
        }),
        "OHM2W" | "RES2W" => Some(Datron1271Function::Resistance2W),
        _ => None,
    }
}

fn map_datron1271_window(interval: CalInterval) -> Datron1271CalWindow {
    match interval {
        CalInterval::Hours24 => Datron1271CalWindow::Hours24,
        CalInterval::Days90 => Datron1271CalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            Datron1271CalWindow::Year1
        }
    }
}

fn map_datron1281_function(func: &str, true_ohms: bool) -> Option<Datron1281Function> {
    match func.to_ascii_uppercase().as_str() {
        "DCV" => Some(Datron1281Function::DcVolts),
        "ACV" | "WBV" | "WB" => Some(Datron1281Function::AcVolts),
        "DCI" => Some(Datron1281Function::DcCurrent),
        "ACI" => Some(Datron1281Function::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(if true_ohms {
            Datron1281Function::TrueOhms
        } else {
            Datron1281Function::Resistance4W
        }),
        "OHM2W" | "RES2W" => Some(Datron1281Function::Resistance2W),
        _ => None,
    }
}

fn map_datron1281_window(interval: CalInterval) -> Datron1281CalWindow {
    match interval {
        CalInterval::Hours24 => Datron1281CalWindow::Hours24,
        CalInterval::Days90 => Datron1281CalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            Datron1281CalWindow::Year1
        }
    }
}

fn map_datron4950_function(func: &str, true_ohms: bool) -> Option<Datron4950Function> {
    match func.to_ascii_uppercase().as_str() {
        "DCV" => Some(Datron4950Function::DcVolts),
        "ACV" | "WBV" | "WB" => Some(Datron4950Function::AcVolts),
        "DCI" => Some(Datron4950Function::DcCurrent),
        "ACI" => Some(Datron4950Function::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(if true_ohms {
            Datron4950Function::TrueOhms
        } else {
            Datron4950Function::Resistance4W
        }),
        "OHM2W" | "RES2W" => Some(Datron4950Function::Resistance2W),
        _ => None,
    }
}

fn map_datron4950_window(interval: CalInterval) -> Datron4950CalWindow {
    match interval {
        CalInterval::Hours24 => Datron4950CalWindow::Hours24,
        CalInterval::Days90 => Datron4950CalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            Datron4950CalWindow::Year1
        }
    }
}

fn map_fluke8508a_function(func: &str, true_ohms: bool) -> Option<Fluke8508aFunction> {
    match func.to_ascii_uppercase().as_str() {
        "DCV" => Some(Fluke8508aFunction::DcVolts),
        "ACV" | "WBV" | "WB" => Some(Fluke8508aFunction::AcVolts),
        "DCI" => Some(Fluke8508aFunction::DcCurrent),
        "ACI" => Some(Fluke8508aFunction::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(if true_ohms {
            Fluke8508aFunction::TrueOhms
        } else {
            Fluke8508aFunction::Resistance4W
        }),
        "OHM2W" | "RES2W" => Some(Fluke8508aFunction::Resistance2W),
        _ => None,
    }
}

fn map_fluke8508a_window(interval: CalInterval) -> Fluke8508aCalWindow {
    match interval {
        CalInterval::Hours24 => Fluke8508aCalWindow::Hours24,
        CalInterval::Days90 => Fluke8508aCalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            Fluke8508aCalWindow::Year1
        }
    }
}

fn map_k2001_function(func: &str) -> Option<Keithley2001Function> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(Keithley2001Function::DcVolts),
        "ACV" | "WBV" | "WB" => Some(Keithley2001Function::AcVolts),
        "DCI" => Some(Keithley2001Function::DcCurrent),
        "ACI" => Some(Keithley2001Function::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(Keithley2001Function::Resistance4W),
        "OHM2W" | "RES2W" => Some(Keithley2001Function::Resistance2W),
        _ => None,
    }
}

fn map_k2001_window(interval: CalInterval) -> Keithley2001CalWindow {
    match interval {
        CalInterval::Hours24 => Keithley2001CalWindow::Hours24,
        CalInterval::Days90 => Keithley2001CalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            Keithley2001CalWindow::Year1
        }
    }
}

fn map_sdm3065x_function(func: &str) -> Option<SiglentSdm3065xFunction> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(SiglentSdm3065xFunction::DcVolts),
        "ACV" | "WBV" | "WB" => Some(SiglentSdm3065xFunction::AcVolts),
        "DCI" => Some(SiglentSdm3065xFunction::DcCurrent),
        "ACI" => Some(SiglentSdm3065xFunction::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(SiglentSdm3065xFunction::Resistance4W),
        "OHM2W" | "RES2W" => Some(SiglentSdm3065xFunction::Resistance2W),
        _ => None,
    }
}

fn map_sdm3065x_window(interval: CalInterval) -> SiglentSdm3065xCalWindow {
    match interval {
        CalInterval::Hours24 => SiglentSdm3065xCalWindow::Hours24,
        CalInterval::Days90 => SiglentSdm3065xCalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            SiglentSdm3065xCalWindow::Year1
        }
    }
}

fn map_hp34420a_function(func: &str) -> Option<Hp34420aFunction> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(Hp34420aFunction::DcVoltsCh1),
        "OHM" | "OHMF" | "RES4W" => Some(Hp34420aFunction::Ohms4W),
        "OHM2W" | "RES2W" => Some(Hp34420aFunction::Ohms2W),
        _ => None,
    }
}

fn map_hp34420a_window(interval: CalInterval) -> Hp34420aCalWindow {
    match interval {
        CalInterval::Hours24 => Hp34420aCalWindow::Hours24,
        CalInterval::Days90 => Hp34420aCalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => Hp34420aCalWindow::Year1,
    }
}

fn map_k2002_function(func: &str) -> Option<Keithley2002Function> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(Keithley2002Function::DcVolts),
        "ACV" | "WBV" | "WB" => Some(Keithley2002Function::AcVolts),
        "DCI" => Some(Keithley2002Function::DcCurrent),
        "ACI" => Some(Keithley2002Function::AcCurrent),
        "OHM" | "OHMF" | "RES4W" => Some(Keithley2002Function::Resistance4W),
        "OHM2W" | "RES2W" => Some(Keithley2002Function::Resistance2W),
        _ => None,
    }
}

fn map_k2002_window(interval: CalInterval) -> Keithley2002CalWindow {
    match interval {
        CalInterval::Hours24 => Keithley2002CalWindow::Hours24,
        CalInterval::Days90 => Keithley2002CalWindow::Days90,
        CalInterval::Days180 | CalInterval::Year1 => Keithley2002CalWindow::Year1,
        CalInterval::Years2 => Keithley2002CalWindow::Year2,
    }
}

fn map_datron_interval(interval: CalInterval) -> DatronSpecInterval {
    match interval {
        CalInterval::Hours24 => DatronSpecInterval::Hours24,
        CalInterval::Days90 => DatronSpecInterval::Days90,
        CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
            DatronSpecInterval::Year1
        }
    }
}

/// Evaluates the full printed + overridden + RSS uncertainty budget for a single test point.
pub fn evaluate_point_uncertainty(
    cfg: &RunConfiguration,
    pt: &EditableTestPoint,
) -> PointUncertaintyBreakdown {
    let budget = &cfg.uncertainty_budget;
    let fc = pt.function.trim().to_ascii_uppercase();
    let key = point_uncertainty_key(&fc, pt.value, pt.freq_hz);
    let source_interval = cfg.cal_spec_interval;
    let interval = cfg.ref_spec_interval;
    let conf = budget.spec_confidence;

    // 1. Source Calibrator Specification Lookup (printed tables)
    let source_model_label = cfg.calibrator_family.label().to_string();
    let (
        source_gain_ppm,
        source_floor_si,
        source_printed_ppm,
        source_cal_std_ppm,
        source_range_si,
        source_basis_label,
    ) = match cfg.calibrator_family {
        CalibratorFamily::Fluke5440B => {
            if !fc.eq_ignore_ascii_case("DCV") {
                (
                    None,
                    None,
                    None,
                    None,
                    0.0,
                    "Fluke 5440A/B (DCV only)".to_string(),
                )
            } else {
                let win = match source_interval {
                    CalInterval::Hours24 => pandora_instruments::Fluke5440bCalWindow::Hours24,
                    CalInterval::Days90 => pandora_instruments::Fluke5440bCalWindow::Days90,
                    CalInterval::Days180 => pandora_instruments::Fluke5440bCalWindow::Days180,
                    CalInterval::Year1 | CalInterval::Years2 => {
                        pandora_instruments::Fluke5440bCalWindow::Year1
                    }
                };
                let range_max = pandora_instruments::lookup_fluke5440b_range(pt.value, false)
                    .map(|r| r.max_volts)
                    .unwrap_or(0.0);
                let abs_v = pandora_instruments::fluke5440b_uncertainty_abs_volts(
                    pt.value, win, false, true,
                );
                let ppm =
                    pandora_instruments::fluke5440b_uncertainty_ppm(pt.value, win, false, true);
                let std_ppm = pandora_instruments::lookup_fluke5440b_range(pt.value, false)
                    .map(|r| r.standard_traceability_ppm);
                (
                    ppm,
                    abs_v,
                    ppm,
                    std_ppm,
                    range_max,
                    format!("Fluke 5440A/B DCV ({})", source_interval.as_str()),
                )
            }
        }
        CalibratorFamily::Fluke5450A => {
            let win = match source_interval {
                CalInterval::Hours24 => pandora_instruments::Fluke5450aCalWindow::Hours24,
                CalInterval::Days90 | CalInterval::Days180 => {
                    pandora_instruments::Fluke5450aCalWindow::Days90
                }
                CalInterval::Year1 | CalInterval::Years2 => {
                    pandora_instruments::Fluke5450aCalWindow::Year1
                }
            };
            let is_2w = fc.eq_ignore_ascii_case("OHM2W") || fc.eq_ignore_ascii_case("RES2W");
            let enhanced_24h = matches!(source_interval, CalInterval::Hours24);
            if let Some(ppm) =
                pandora_instruments::fluke5450a_uncertainty_ppm(pt.value, win, is_2w, enhanced_24h)
            {
                (
                    Some(ppm),
                    Some(0.0),
                    Some(ppm),
                    None,
                    pt.value.abs(),
                    format!(
                        "Fluke 5450A {} ({})",
                        if is_2w { "2W Comp" } else { "4W" },
                        source_interval.as_str()
                    ),
                )
            } else {
                (
                    None,
                    Some(0.0001),
                    None,
                    None,
                    0.0,
                    "Fluke 5450A SHORT (0.1 mΩ floor)".to_string(),
                )
            }
        }
        CalibratorFamily::Datron4708
        | CalibratorFamily::Datron4808
        | CalibratorFamily::Datron4200A => {
            let model = cfg.calibrator_family.to_datron_model();
            let d_intv = map_datron_interval(source_interval);
            let freq_opt = if pt.freq_hz > 0.0 {
                Some(pt.freq_hz)
            } else {
                None
            };
            if let Some(cal_fn) = map_cal_function(&fc) {
                let spec_opt = if pt.value.abs() <= 1e-15 {
                    let fs = datron_zero_range_fs_from_token(&fc, &pt.range_token);
                    lookup_datron_zero_spec(model, d_intv, cal_fn, fs)
                } else {
                    lookup_datron_spec(model, d_intv, cal_fn, pt.value, freq_opt)
                };
                if let Some(spec) = spec_opt {
                    let is_short = source_interval == CalInterval::Hours24;
                    let cal_std = if is_short {
                        None
                    } else if let Some(user_std) = budget.source_cal_std_uncert_ppm {
                        Some(user_std)
                    } else if budget.include_datron_factory_cal_uncert {
                        lookup_datron_cal_uncertainty(model, cal_fn, pt.value, freq_opt).map(
                            |(p, fl)| {
                                if pt.value.abs() > 1e-15 {
                                    p + (fl / pt.value.abs()) * 1.0e6
                                } else {
                                    p
                                }
                            },
                        )
                    } else {
                        None
                    };
                    let basis = if is_short {
                        "Printed Rel. to Stds (24h)".to_string()
                    } else if cal_std.is_some() {
                        format!("Printed Abs. ({}, Rel+CalStd)", source_interval.as_str())
                    } else {
                        format!("Printed Rel. to Stds ({})", source_interval.as_str())
                    };
                    (
                        Some(spec.gain_ppm),
                        Some(spec.floor_si),
                        spec.total_ppm,
                        cal_std,
                        pt.value.abs(),
                        basis,
                    )
                } else {
                    (
                        None,
                        None,
                        None,
                        None,
                        pt.value.abs(),
                        "Out of Spec".to_string(),
                    )
                }
            } else {
                (None, None, None, None, pt.value.abs(), "N/A".to_string())
            }
        }
        _ => {
            let use_5725a = cfg.current_post == crate::protocol::CurrentPostChoice::Boost5725A;
            if let Some(res) = crate::fluke57xx_specs::lookup_fluke57xx_spec_full(
                cfg.calibrator_family,
                &fc,
                pt.value,
                pt.freq_hz,
                source_interval,
                conf,
                use_5725a,
                pt.range_lock_from,
            ) {
                let basis = if res.is_relative_to_standards {
                    format!(
                        "Printed Rel. to Stds ({}, {})",
                        source_interval.as_str(),
                        conf.label()
                    )
                } else if res.is_extrapolated {
                    format!(
                        "Extrapolated Abs. ({}, {})",
                        source_interval.as_str(),
                        conf.label()
                    )
                } else {
                    format!(
                        "Printed Abs. ({}, {})",
                        source_interval.as_str(),
                        conf.label()
                    )
                };
                let rel_ppm = if pt.value.abs() <= 1e-15 {
                    None
                } else {
                    Some(res.total_ppm)
                };
                (
                    Some(res.gain_ppm),
                    Some(res.floor_si),
                    rel_ppm,
                    budget.source_cal_std_uncert_ppm,
                    res.range_si,
                    basis,
                )
            } else {
                (
                    None,
                    None,
                    None,
                    None,
                    pt.value.abs(),
                    "Out of Spec".to_string(),
                )
            }
        }
    };

    let source_override_abs_si = budget
        .per_point_source_abs_overrides
        .get(&key)
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0);
    let source_override_ppm = budget.per_point_source_overrides.get(&key).copied();
    let effective_source_ppm = if let Some(abs_ov) = source_override_abs_si {
        if pt.value.abs() > 1e-15 {
            Some((abs_ov / pt.value.abs()) * 1.0e6)
        } else {
            source_override_ppm
        }
    } else if let Some(ov) = source_override_ppm {
        Some(ov)
    } else {
        source_printed_ppm.map(|base| {
            if let Some(cal_std) = source_cal_std_ppm {
                if cal_std > 0.0 {
                    (base * base + cal_std * cal_std).sqrt()
                } else {
                    base
                }
            } else {
                base
            }
        })
    };

    // 2. Reference Instrument Specification Lookup
    let use_5790a = matches!(
        budget.reference_instrument,
        ReferenceInstrumentKind::Fluke5790A
    ) || matches!(pt.detector_override, PointDetectorChoice::Fluke5790A)
        || (fc == "ACV" && cfg.use_5790a_for_acv)
        || (fc == "ACI" && cfg.use_5790a_for_aci);

    let (ref_instrument_label, ref_printed_ppm) =
        if budget.reference_instrument == ReferenceInstrumentKind::Datron1271 {
            let lbl = "Datron 1271".to_string();
            let ppm = map_datron1271_function(&fc, cfg.datron1271_true_ohms).and_then(|dfn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(1.0))
                } else {
                    None
                };
                datron1271_uncertainty_for_value(
                    dfn,
                    pt.value,
                    freq_opt,
                    map_datron1271_window(interval),
                    pt.dmm_range_override,
                )
                .and_then(|u| u.ppm_uncertainty)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Datron1281 {
            let lbl = "Datron 1281".to_string();
            let ppm = map_datron1281_function(&fc, cfg.datron1281_true_ohms).and_then(|dfn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(1.0))
                } else {
                    None
                };
                datron1281_uncertainty_for_value(
                    dfn,
                    pt.value,
                    freq_opt,
                    map_datron1281_window(interval),
                    pt.dmm_range_override,
                )
                .and_then(|u| u.ppm_uncertainty)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Datron4950 {
            let lbl = "Datron 4950".to_string();
            let ppm = map_datron4950_function(&fc, cfg.datron4950_true_ohms).and_then(|dfn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(10.0))
                } else {
                    None
                };
                datron4950_uncertainty_for_value(
                    dfn,
                    pt.value,
                    freq_opt,
                    map_datron4950_window(interval),
                    pt.dmm_range_override,
                )
                .and_then(|u| u.ppm_uncertainty)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Fluke8508a {
            let lbl = "Fluke 8508A".to_string();
            let ppm = map_fluke8508a_function(&fc, cfg.fluke8508a_true_ohms).and_then(|ffn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(1.0))
                } else {
                    None
                };
                fluke8508a_uncertainty_for_value(
                    ffn,
                    pt.value,
                    freq_opt,
                    map_fluke8508a_window(interval),
                    pt.dmm_range_override,
                )
                .and_then(|u| u.ppm_uncertainty)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Keithley2001 {
            let use_1801 = cfg.keithley2001_preamp_1801;
            let lbl = if use_1801 {
                "Keithley 2001 + 1801".to_string()
            } else {
                "Keithley 2001".to_string()
            };
            let ppm = map_k2001_function(&fc).and_then(|kfn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(1.0))
                } else {
                    None
                };
                keithley2001_uncertainty_for_value(
                    kfn,
                    pt.value,
                    freq_opt,
                    map_k2001_window(interval),
                    pt.dmm_range_override,
                    use_1801,
                )
                .and_then(|u| u.ppm_uncertainty)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::SiglentSdm3065x {
            let lbl = "Siglent SDM3065X".to_string();
            let ppm = map_sdm3065x_function(&fc).and_then(|sfn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(1.0))
                } else {
                    None
                };
                sdm3065x_uncertainty_for_value(
                    sfn,
                    pt.value,
                    freq_opt,
                    map_sdm3065x_window(interval),
                    pt.dmm_range_override,
                )
                .ok()
                .and_then(|u| u.uncertainty_ppm)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Hp34420a {
            let lbl = "HP 34420A".to_string();
            let ppm = map_hp34420a_function(&fc).and_then(|hfn| {
                hp34420a_uncertainty_for_value(hfn, pt.value, map_hp34420a_window(interval))
                    .map(|u| u.total_ppm)
            });
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Keithley182 {
            let lbl = "Keithley 182".to_string();
            let ppm = if fc == "DCV" {
                let win = match interval {
                    CalInterval::Hours24 => Keithley182CalWindow::Hours24,
                    CalInterval::Days90 => Keithley182CalWindow::Days90,
                    CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                        Keithley182CalWindow::Year1
                    }
                };
                keithley182_uncertainty_for_value(pt.value, win).map(|u| u.total_ppm)
            } else {
                None
            };
            (lbl, ppm)
        } else if matches!(
            budget.reference_instrument,
            ReferenceInstrumentKind::Keithley2182 | ReferenceInstrumentKind::Keithley2182A
        ) {
            let variant = if budget.reference_instrument == ReferenceInstrumentKind::Keithley2182A {
                Keithley2182Variant::Model2182A
            } else {
                Keithley2182Variant::Model2182
            };
            let lbl = variant.label().to_string();
            let ppm = if fc == "DCV" {
                let win = match interval {
                    CalInterval::Hours24 => Keithley2182CalWindow::Hours24,
                    CalInterval::Days90 => Keithley2182CalWindow::Days90,
                    CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                        Keithley2182CalWindow::Year1
                    }
                };
                keithley2182_uncertainty_for_value(
                    variant,
                    Keithley2182Function::DcVoltsCh1,
                    pt.value,
                    win,
                )
                .map(|u| u.total_ppm)
            } else {
                None
            };
            (lbl, ppm)
        } else if budget.reference_instrument == ReferenceInstrumentKind::Keithley2002 {
            let lbl = "Keithley 2002".to_string();
            let ppm = map_k2002_function(&fc).and_then(|kfn| {
                let freq_opt = if matches!(fc.as_str(), "ACV" | "ACI" | "WBV" | "WB") {
                    Some(pt.freq_hz.max(20.0))
                } else {
                    None
                };
                keithley2002_uncertainty_for_value(
                    kfn,
                    pt.value,
                    freq_opt,
                    map_k2002_window(interval),
                    pt.dmm_range_override,
                )
                .and_then(|u| u.ppm_uncertainty)
            });
            (lbl, ppm)
        } else if use_5790a && matches!(fc.as_str(), "ACV" | "WBV" | "WB") {
            let lbl = match cfg.fluke_5790_model {
                pandora_instruments::Fluke5790Model::Fluke5790A => "Fluke 5790A".to_string(),
                pandora_instruments::Fluke5790Model::Fluke5790B => "Fluke 5790B".to_string(),
            };
            let ppm = fluke_5790a_acv_uncert_ppm_checked(pt.value.abs(), pt.freq_hz, interval);
            (lbl, ppm)
        } else {
            let lbl = cfg.meter_ref_tier.cert_label().to_string();
            let ppm = meter_3458a_uncertainty_for_tier(
                &fc,
                pt.value,
                pt.freq_hz,
                interval,
                cfg.meter_ref_tier,
                pt.dmm_range_override,
            );
            (lbl, ppm)
        };

    let ref_override_ppm = budget.per_point_ref_overrides.get(&key).copied();

    let base_ref_ppm = ref_override_ppm.or(ref_printed_ppm);

    // 3. Additional Uncertainty Contributors (RSS combined with reference instrument)
    let mut extra_contributors: Vec<(String, f64)> = Vec::new();
    if let Some(u) = budget.ref_meter_extra_uncert_ppm {
        if u > 0.0 {
            extra_contributors.push(("Ref Meter Extra".to_string(), u));
        }
    }
    if matches!(fc.as_str(), "DCI" | "ACI") {
        if let Some(u) = budget.shunt_uncert_ppm {
            if u > 0.0 {
                extra_contributors.push(("External Shunt".to_string(), u));
            }
        }
    }
    if matches!(fc.as_str(), "DCV" | "ACV" | "WBV" | "WB") {
        if let Some(u) = budget.divider_uncert_ppm {
            if u > 0.0 {
                extra_contributors.push(("External Divider".to_string(), u));
            }
        }
    }
    let range_for_extra = pt.dmm_range_override.unwrap_or(source_range_si);
    for contrib in &budget.extra_contributors {
        if contrib.applies_to(&fc) {
            let u = contrib.evaluate_ppm(pt.value, range_for_extra);
            if u > 0.0 {
                extra_contributors.push((contrib.name.clone(), u));
            }
        }
    }
    if let Some(u) = budget.per_point_extra_overrides.get(&key).copied() {
        if u > 0.0 {
            extra_contributors.push(("Point Extra".to_string(), u));
        }
    }

    let extra_rss_sq: f64 = extra_contributors.iter().map(|(_, u)| u * u).sum();
    let extra_rss_ppm = extra_rss_sq.sqrt();

    let combined_ref_ppm = base_ref_ppm.map(|b| (b * b + extra_rss_sq).sqrt());
    let source_tolerance_abs_si = if let Some(abs_ov) = source_override_abs_si {
        Some(abs_ov)
    } else if pt.value.abs() <= 1e-15 {
        if let Some(ov_ppm) = source_override_ppm.filter(|v| v.is_finite() && *v > 0.0) {
            let z_rng = if source_range_si > 0.0 {
                source_range_si
            } else {
                0.1
            };
            Some(ov_ppm * 1.0e-6 * z_rng)
        } else {
            source_floor_si.filter(|v| v.is_finite() && *v > 0.0)
        }
    } else {
        effective_source_ppm
            .map(|p| p * 1.0e-6 * pt.value.abs())
            .or(source_floor_si)
            .filter(|v| v.is_finite() && *v > 0.0)
    };
    let ref_tolerance_abs_si = if pt.value.abs() <= 1e-15 {
        let zero_range = pt
            .dmm_range_override
            .filter(|r| r.is_finite() && *r > 0.0)
            .unwrap_or(if source_range_si > 0.0 {
                source_range_si
            } else {
                0.1
            });
        // Zero-point reference meter absolute floor uncertainty from OEM specs on the active range.
        match budget.reference_instrument {
            ReferenceInstrumentKind::Datron1271 => {
                map_datron1271_function(&fc, cfg.datron1271_true_ohms).and_then(|dfn| {
                    datron1271_uncertainty_for_value(
                        dfn,
                        0.0,
                        None,
                        map_datron1271_window(interval),
                        Some(zero_range),
                    )
                    .map(|u| u.abs_uncertainty)
                })
            }
            ReferenceInstrumentKind::Datron1281 => {
                map_datron1281_function(&fc, cfg.datron1281_true_ohms).and_then(|dfn| {
                    datron1281_uncertainty_for_value(
                        dfn,
                        0.0,
                        None,
                        map_datron1281_window(interval),
                        Some(zero_range),
                    )
                    .map(|u| u.abs_uncertainty)
                })
            }
            ReferenceInstrumentKind::Datron4950 => {
                map_datron4950_function(&fc, cfg.datron4950_true_ohms).and_then(|dfn| {
                    datron4950_uncertainty_for_value(
                        dfn,
                        0.0,
                        None,
                        map_datron4950_window(interval),
                        Some(zero_range),
                    )
                    .map(|u| u.abs_uncertainty)
                })
            }
            ReferenceInstrumentKind::Fluke8508a => {
                map_fluke8508a_function(&fc, cfg.fluke8508a_true_ohms).and_then(|ffn| {
                    fluke8508a_uncertainty_for_value(
                        ffn,
                        0.0,
                        None,
                        map_fluke8508a_window(interval),
                        Some(zero_range),
                    )
                    .map(|u| u.abs_uncertainty)
                })
            }
            ReferenceInstrumentKind::Keithley2001 => map_k2001_function(&fc).and_then(|kfn| {
                keithley2001_uncertainty_for_value(
                    kfn,
                    0.0,
                    None,
                    map_k2001_window(interval),
                    Some(zero_range),
                    cfg.keithley2001_preamp_1801,
                )
                .map(|u| u.abs_uncertainty)
            }),
            ReferenceInstrumentKind::Keithley2002 => map_k2002_function(&fc).and_then(|kfn| {
                keithley2002_uncertainty_for_value(
                    kfn,
                    0.0,
                    None,
                    map_k2002_window(interval),
                    Some(zero_range),
                )
                .map(|u| u.abs_uncertainty)
            }),
            ReferenceInstrumentKind::SiglentSdm3065x => {
                map_sdm3065x_function(&fc).and_then(|sfn| {
                    sdm3065x_uncertainty_for_value(
                        sfn,
                        0.0,
                        None,
                        map_sdm3065x_window(interval),
                        Some(zero_range),
                    )
                    .ok()
                    .map(|u| u.uncertainty_abs)
                })
            }
            _ => {
                // HP 3458A zero-point range-floor uncertainty from OEM published range-floor specs
                // (passing explicit `pt.dmm_range_override` when set, otherwise selecting the
                // lowest native 3458A range for the active function: 10 Ω / 0.1 V / 100 µA).
                let default_dmm_range = match fc.as_str() {
                    "OHM" | "OHMF" | "OHM2W" | "RES4W" | "RES2W" | "OHM-DCC" => 10.0,
                    "DCI" | "ACI" => 1.0e-4,
                    _ => 0.1,
                };
                let dmm_range = pt
                    .dmm_range_override
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(default_dmm_range);
                meter_3458a_zero_uncertainty_ppm_fs(
                    &fc,
                    dmm_range,
                    dmm_range,
                    interval,
                    cfg.meter_ref_tier,
                )
                .map(|ppm| ppm * 1.0e-6 * dmm_range)
            }
        }
        .filter(|v| v.is_finite() && *v > 0.0)
    } else {
        combined_ref_ppm
            .map(|p| p * 1.0e-6 * pt.value.abs())
            .filter(|v| v.is_finite() && *v > 0.0)
    };
    let tur = if cfg.swap_standard_dut_roles {
        match (combined_ref_ppm, effective_source_ppm) {
            (Some(r), Some(s)) => compute_tur(r, s),
            _ => match (ref_tolerance_abs_si, source_tolerance_abs_si) {
                (Some(r_abs), Some(s_abs)) if s_abs > 0.0 => Some(r_abs / s_abs),
                _ => None,
            },
        }
    } else {
        match (effective_source_ppm, combined_ref_ppm) {
            (Some(s), Some(r)) => compute_tur(s, r),
            _ => match (source_tolerance_abs_si, ref_tolerance_abs_si) {
                (Some(s_abs), Some(r_abs)) if r_abs > 0.0 => Some(s_abs / r_abs),
                _ => None,
            },
        }
    };

    // 4. Human-readable formula summary for manual review & PDF report
    let src_expr = if let Some(ov) = source_override_ppm {
        format!("Src=Ov({ov:.2})")
    } else if let (Some(g), Some(fl), Some(sp)) =
        (source_gain_ppm, source_floor_si, source_printed_ppm)
    {
        if let Some(cs) = source_cal_std_ppm {
            format!("Src=RSS({g:.2}+{fl:.2e}/|V|={sp:.2}, CalStd={cs:.2})")
        } else {
            format!("Src={g:.2}+{fl:.2e}/|V|={sp:.2}")
        }
    } else {
        "Src=N/A".to_string()
    };

    let ref_expr = match (base_ref_ppm, extra_rss_ppm > 0.0) {
        (Some(b), true) => format!("Ref=RSS({b:.2}, Ext={extra_rss_ppm:.2})"),
        (Some(b), false) => format!("Ref={b:.2}"),
        (None, _) => "Ref=N/A".to_string(),
    };

    let formula_summary = format!("{src_expr}; {ref_expr}");

    PointUncertaintyBreakdown {
        point_key: key,
        function: fc,
        range_token: pt.range_token.clone(),
        nominal_si: pt.value,
        unit: pt.unit.clone(),
        freq_hz: pt.freq_hz,
        source_model_label,
        source_basis_label,
        source_gain_ppm,
        source_floor_si,
        source_printed_ppm,
        source_cal_std_ppm,
        source_override_ppm,
        effective_source_ppm,
        source_tolerance_abs_si,
        ref_instrument_label,
        ref_printed_ppm,
        ref_override_ppm,
        ref_tolerance_abs_si,
        extra_contributors,
        extra_rss_ppm,
        combined_ref_ppm,
        tur,
        formula_summary,
    }
}

/// Evaluates the full uncertainty budget across all non-gate enabled test points.
pub fn evaluate_plan_uncertainty(
    cfg: &RunConfiguration,
    points: &[EditableTestPoint],
) -> Vec<PointUncertaintyBreakdown> {
    points
        .iter()
        .filter(|p| p.enabled && !p.is_gate_row())
        .map(|p| evaluate_point_uncertainty(cfg, p))
        .collect()
}

fn fmt_opt_ppm(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => {
            if x >= 100.0 {
                format!("{x:.1}")
            } else {
                format!("{x:.2}")
            }
        }
        _ => "—".to_string(),
    }
}

fn fmt_nominal(val: f64, unit: &str) -> String {
    if val == 0.0 {
        return format!("0 {unit}");
    }
    let a = val.abs();
    if a >= 1e6 {
        format!("{:.3} M{unit}", val / 1e6)
    } else if a >= 1e3 {
        format!("{:.3} k{unit}", val / 1e3)
    } else if a >= 1.0 {
        format!("{:.4} {unit}", val)
    } else if a >= 1e-3 {
        format!("{:.3} m{unit}", val * 1e3)
    } else {
        format!("{:.2} u{unit}", val * 1e6)
    }
}

fn fmt_freq(f: f64) -> String {
    if f <= 0.0 {
        "DC".to_string()
    } else if f >= 1e6 {
        format!("{:.2} MHz", f / 1e6)
    } else if f >= 1e3 {
        format!("{:.2} kHz", f / 1e3)
    } else {
        format!("{:.0} Hz", f)
    }
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('~');
        out
    }
}

/// Generates a detailed Landscape A4 Vector PDF Uncertainty Calculation Report for manual review,
/// documenting printed manufacturer specification limits, confidence basis, user overrides,
/// additional uncertainty contributors (shunts, dividers, calibration standards), RSS combination,
/// and resulting TUR for every test point.
pub fn write_uncertainty_budget_pdf_report(
    path: &Path,
    cfg: &RunConfiguration,
    breakdowns: &[PointUncertaintyBreakdown],
) -> Result<(), ReportError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }

    let (doc, page1, layer1) = PdfDocument::new(
        "Pandora Uncertainty Calculation & Specification Review Report",
        Mm(297.0),
        Mm(210.0),
        "Layer 1",
    );
    let font = doc
        .add_external_font(std::io::Cursor::new(DEJAVU_SANS_MONO_TTF))
        .map_err(|e| ReportError::Pdf(e.to_string()))?;

    let budget = &cfg.uncertainty_budget;
    let ts = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let total_pts = breakdowns.len();
    let rows_per_first_page = 24usize;
    let rows_per_cont_page = 34usize;

    let mut page_slices: Vec<(usize, usize)> = Vec::new();
    if total_pts == 0 {
        page_slices.push((0, 0));
    } else {
        let first_end = total_pts.min(rows_per_first_page);
        page_slices.push((0, first_end));
        let mut idx = first_end;
        while idx < total_pts {
            let end = (idx + rows_per_cont_page).min(total_pts);
            page_slices.push((idx, end));
            idx = end;
        }
    }
    let total_pages = page_slices.len();

    let draw_filled_rect = |layer: &printpdf::PdfLayerReference,
                            x: f32,
                            y_bot: f32,
                            w: f32,
                            h: f32,
                            rgb: (f32, f32, f32)| {
        let pts = vec![
            (printpdf::Point::new(Mm(x), Mm(y_bot)), false),
            (printpdf::Point::new(Mm(x + w), Mm(y_bot)), false),
            (printpdf::Point::new(Mm(x + w), Mm(y_bot + h)), false),
            (printpdf::Point::new(Mm(x), Mm(y_bot + h)), false),
        ];
        let poly = printpdf::Polygon {
            rings: vec![pts],
            mode: printpdf::path::PaintMode::Fill,
            winding_order: printpdf::path::WindingOrder::NonZero,
        };
        layer.set_fill_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
        layer.add_polygon(poly);
    };

    let draw_hline = |layer: &printpdf::PdfLayerReference,
                      x1: f32,
                      x2: f32,
                      y_pos: f32,
                      rgb: (f32, f32, f32)| {
        let line = printpdf::Line {
            points: vec![
                (printpdf::Point::new(Mm(x1), Mm(y_pos)), false),
                (printpdf::Point::new(Mm(x2), Mm(y_pos)), false),
            ],
            is_closed: false,
        };
        layer.set_outline_color(Color::Rgb(Rgb::new(rgb.0, rgb.1, rgb.2, None)));
        layer.set_outline_thickness(0.4);
        layer.add_line(line);
    };

    for (page_idx, &(start, end)) in page_slices.iter().enumerate() {
        let layer = if page_idx == 0 {
            doc.get_page(page1).get_layer(layer1)
        } else {
            let (p, l) = doc.add_page(Mm(297.0), Mm(210.0), format!("Page {}", page_idx + 1));
            doc.get_page(p).get_layer(l)
        };

        // Top navy banner matching Pandora Results PDF certificate style
        draw_filled_rect(&layer, 0.0, 192.0, 297.0, 18.0, (0.06, 0.11, 0.20));
        crate::report::draw_pandora_pdf_mark(&layer, 278.0, 195.5, 9.5);
        layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        layer.use_text(
            "PANDORA  —  UNCERTAINTY CALCULATION & SPECIFICATION REVIEW REPORT",
            11.0,
            Mm(10.0),
            Mm(199.0),
            &font,
        );
        layer.set_fill_color(Color::Rgb(Rgb::new(0.78, 0.85, 0.94, None)));
        layer.use_text(
            format!("Page {} / {}   |   {}", page_idx + 1, total_pages, ts),
            7.4,
            Mm(210.0),
            Mm(199.5),
            &font,
        );
        let mut y = 186.5_f32;

        if page_idx == 0 {
            // Subtle metadata summary panel
            draw_filled_rect(&layer, 10.0, 166.5, 277.0, 22.0, (0.95, 0.97, 0.99));
            draw_hline(&layer, 10.0, 287.0, 188.5, (0.76, 0.82, 0.89));
            draw_hline(&layer, 10.0, 287.0, 166.5, (0.76, 0.82, 0.89));
            layer.set_fill_color(Color::Rgb(Rgb::new(0.08, 0.12, 0.18, None)));

            let basis_note = if cfg.ref_spec_interval == CalInterval::Hours24 {
                "Short-term (<=24h): Relative-to-Standards"
            } else {
                "Long-term (90d/1y/2y): Absolute Limits"
            };
            let role_note = if cfg.swap_standard_dut_roles {
                "Roles: A=Standard / B=DUT"
            } else {
                "Roles: A=DUT / B=Standard"
            };
            layer.use_text(
                format!(
                    "Source: {}  |  Reference: {}  |  Interval: {}  |  Confidence: {}  |  {}  |  {}",
                    cfg.calibrator_family.label(),
                    budget.reference_instrument.label(),
                    cfg.ref_spec_interval.as_str(),
                    budget.spec_confidence.label(),
                    basis_note,
                    role_note,
                ),
                7.0,
                Mm(12.5),
                Mm(183.5),
                &font,
            );

            layer.use_text(
                format!(
                    "Global Contributors: CalStd={} ppm | RefExtra={} ppm | Shunt={} ppm | Divider={} ppm | Custom={} | Point Overrides: Src={} Ref={} Ext={}",
                    fmt_opt_ppm(budget.source_cal_std_uncert_ppm),
                    fmt_opt_ppm(budget.ref_meter_extra_uncert_ppm),
                    fmt_opt_ppm(budget.shunt_uncert_ppm),
                    fmt_opt_ppm(budget.divider_uncert_ppm),
                    budget.extra_contributors.iter().filter(|c| c.enabled).count(),
                    budget.per_point_source_overrides.len(),
                    budget.per_point_ref_overrides.len(),
                    budget.per_point_extra_overrides.len(),
                ),
                6.7,
                Mm(12.5),
                Mm(178.0),
                &font,
            );

            layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.33, 0.44, None)));
            layer.use_text(
                "Formulas: U_src(ppm) = ppm_output + (floor_SI / |V|)*1e6 [RSS w/ CalStd]; U_ref_comb = sqrt(U_ref^2 + sum(U_extra_i^2)); TUR = U_DUT / U_STD (absolute SI on zero points)",
                6.4,
                Mm(12.5),
                Mm(172.8),
                &font,
            );

            let active_extras: Vec<&UncertaintyContributor> = budget
                .extra_contributors
                .iter()
                .filter(|c| c.enabled)
                .take(4)
                .collect();
            if !active_extras.is_empty() {
                let desc = active_extras
                    .iter()
                    .map(|c| {
                        format!(
                            "{}[{}]: {:.2}ppmV+{:.2}ppmR+{:.2e}SI/{:.2}",
                            truncate_chars(&c.name, 14),
                            c.function_filter,
                            c.ppm_of_value,
                            c.ppm_of_range,
                            c.floor_abs_si,
                            c.divisor
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" ; ");
                layer.use_text(
                    format!("Active Extra Contributors: {}", truncate_chars(&desc, 144)),
                    6.3,
                    Mm(12.5),
                    Mm(168.3),
                    &font,
                );
            }
            y = 161.5;
        }

        // Styled dark-slate table header bar
        draw_filled_rect(&layer, 10.0, y - 1.8, 277.0, 6.2, (0.14, 0.22, 0.34));
        layer.set_fill_color(Color::Rgb(Rgb::new(1.0, 1.0, 1.0, None)));
        let header = format!(
            "{:<6} {:<13} {:<9} {:>10} {:>10} {:>10} {:>8} {:>10} {:>8}  {}",
            "FUNC",
            "APPLIED",
            "FREQ",
            "PRINT SRC",
            "EFF SRC",
            "PRINT REF",
            "EXT RSS",
            "COMB REF",
            "TUR",
            "CALCULATION FORMULA"
        );
        layer.use_text(header, 6.4, Mm(11.5), Mm(y), &font);
        y -= 6.2;

        if breakdowns.is_empty() {
            layer.set_fill_color(Color::Rgb(Rgb::new(0.25, 0.30, 0.38, None)));
            layer.use_text(
                "No enabled test points in active verification plan.",
                8.0,
                Mm(12.0),
                Mm(y),
                &font,
            );
        } else {
            for (row_i, row) in breakdowns[start..end].iter().enumerate() {
                if row_i % 2 == 1 {
                    draw_filled_rect(&layer, 10.0, y - 1.5, 277.0, 4.7, (0.96, 0.97, 0.99));
                }
                let is_zero = row.nominal_si.abs() <= 1e-15;
                let src_prt_s = if is_zero {
                    row.source_tolerance_abs_si
                        .map(|v| format!("±{}", fmt_nominal(v, &row.unit)))
                        .unwrap_or_else(|| "—".to_string())
                } else {
                    fmt_opt_ppm(row.source_printed_ppm)
                };
                let src_eff_s = if is_zero {
                    src_prt_s.clone()
                } else {
                    fmt_opt_ppm(row.effective_source_ppm)
                };
                let ref_prt_s = if is_zero {
                    row.ref_tolerance_abs_si
                        .map(|v| format!("±{}", fmt_nominal(v, &row.unit)))
                        .unwrap_or_else(|| "—".to_string())
                } else {
                    fmt_opt_ppm(row.ref_override_ppm.or(row.ref_printed_ppm))
                };
                let ref_comb_s = if is_zero {
                    ref_prt_s.clone()
                } else {
                    fmt_opt_ppm(row.combined_ref_ppm)
                };
                let tur_s = match row.tur {
                    Some(t) if t.is_finite() => format!("{t:.2}:1"),
                    _ => "—".to_string(),
                };
                layer.set_fill_color(Color::Rgb(Rgb::new(0.08, 0.11, 0.16, None)));
                let line = format!(
                    "{:<6} {:<13} {:<9} {:>10} {:>10} {:>10} {:>8} {:>10} {:>8}  {}",
                    truncate_chars(&row.function, 6),
                    truncate_chars(&fmt_nominal(row.nominal_si, &row.unit), 13),
                    truncate_chars(&fmt_freq(row.freq_hz), 9),
                    truncate_chars(&src_prt_s, 10),
                    truncate_chars(&src_eff_s, 10),
                    truncate_chars(&ref_prt_s, 10),
                    if row.extra_rss_ppm > 0.0 {
                        format!("{:.2}", row.extra_rss_ppm)
                    } else {
                        "0.00".to_string()
                    },
                    truncate_chars(&ref_comb_s, 10),
                    tur_s,
                    truncate_chars(&row.formula_summary, 52),
                );
                layer.use_text(line, 6.2, Mm(11.5), Mm(y), &font);
                draw_hline(&layer, 10.0, 287.0, y - 1.5, (0.88, 0.91, 0.95));
                y -= 4.7;
            }
        }
    }

    let file = File::create(path)?;
    doc.save(&mut BufWriter::new(file))
        .map_err(|e| ReportError::Pdf(e.to_string()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_pt(func: &str, val: f64, unit: &str, freq_hz: f64) -> EditableTestPoint {
        EditableTestPoint {
            enabled: true,
            function: func.to_string(),
            range_token: "AUTO".to_string(),
            value: val,
            unit: unit.to_string(),
            freq_hz,
            range_lock_from: None,
            custom_ref_uncert_ppm: None,
            dmm_range_override: None,
            samples_override: None,
            reject_override: None,
            nplc_override: None,
            aper_override: None,
            soak_delay_secs: None,
            detector_override: PointDetectorChoice::Auto,
            max_retries: 2,
            gate_before: None,
            wiring_group: None,
            parallel_triggers: Vec::new(),
            sense_mode: crate::protocol::SenseModeChoice::Auto,
            mil6010b_override: None,
            source_footprint_id: None,
            zero_null_action: Default::default(),
        }
    }

    #[test]
    fn evaluates_printed_specs_overrides_and_rss_contributors() {
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            ref_spec_interval: CalInterval::Days90,
            ..Default::default()
        };
        cfg.uncertainty_budget.spec_confidence = SpecConfidence::Conf95;
        cfg.uncertainty_budget.shunt_uncert_ppm = Some(15.0);
        cfg.uncertainty_budget
            .extra_contributors
            .push(UncertaintyContributor {
                name: "Thermal EMF".to_string(),
                function_filter: "DCV".to_string(),
                ppm_of_value: 0.0,
                ppm_of_range: 0.0,
                floor_abs_si: 0.5e-6,
                divisor: 1.0,
                enabled: true,
            });

        let pt_dcv = sample_pt("DCV", 10.0, "V", 0.0);
        let b_dcv = evaluate_point_uncertainty(&cfg, &pt_dcv);
        assert!(b_dcv.source_printed_ppm.unwrap() > 0.0);
        assert!((b_dcv.extra_rss_ppm - 0.05).abs() < 1e-9);
        assert!(b_dcv.tur.unwrap() > 0.0);

        let pt_dci = sample_pt("DCI", 0.1, "A", 0.0);
        let b_dci = evaluate_point_uncertainty(&cfg, &pt_dci);
        assert!((b_dci.extra_rss_ppm - 15.0).abs() < 1e-9);

        // Per-point source override replaces printed spec
        let key = point_uncertainty_key("DCV", 10.0, 0.0);
        cfg.uncertainty_budget
            .per_point_source_overrides
            .insert(key, 12.5);
        let b_ov = evaluate_point_uncertainty(&cfg, &pt_dcv);
        assert!((b_ov.effective_source_ppm.unwrap() - 12.5).abs() < 1e-9);
    }

    #[test]
    fn evaluates_datron_and_keithley2002_and_writes_pdf() {
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Datron4708,
            ref_spec_interval: CalInterval::Days90,
            ..Default::default()
        };
        cfg.uncertainty_budget.reference_instrument = ReferenceInstrumentKind::Keithley2002;
        cfg.uncertainty_budget.include_datron_factory_cal_uncert = false;

        let pts = vec![
            sample_pt("DCV", 10.0, "V", 0.0),
            sample_pt("ACV", 0.2, "V", 1000.0),
            sample_pt("DCI", 100e-6, "A", 0.0),
            sample_pt("ACI", 100e-6, "A", 1000.0),
        ];
        let rows = evaluate_plan_uncertainty(&cfg, &pts);
        assert_eq!(rows.len(), 4);
        assert!((rows[1].ref_printed_ppm.unwrap() - 300.0).abs() < 1e-9);
        assert!((rows[2].source_printed_ppm.unwrap() - 70.0).abs() < 1e-9);
        assert!((rows[3].source_printed_ppm.unwrap() - 180.0).abs() < 1e-9);

        let pdf_path = std::env::temp_dir().join("pandora_test_uncertainty_budget.pdf");
        write_uncertainty_budget_pdf_report(&pdf_path, &cfg, &rows).expect("write PDF");
        let meta = std::fs::metadata(&pdf_path).expect("PDF metadata");
        assert!(meta.len() > 2000);
        let _ = std::fs::remove_file(&pdf_path);
    }

    #[test]
    fn evaluates_datron1271_printed_specs_across_functions() {
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            ref_spec_interval: CalInterval::Hours24,
            primary_dmm: crate::PrimaryReferenceDmm::Datron1271,
            ..Default::default()
        };
        cfg.uncertainty_budget.reference_instrument = ReferenceInstrumentKind::Datron1271;

        let pts = vec![
            sample_pt("DCV", 10.0, "V", 0.0),
            sample_pt("ACV", 10.0, "V", 1000.0),
            sample_pt("OHM", 10e3, "Ohm", 0.0),
            sample_pt("DCI", 10e-3, "A", 0.0),
            sample_pt("ACI", 10e-3, "A", 1000.0),
        ];
        let rows = evaluate_plan_uncertainty(&cfg, &pts);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].ref_instrument_label, "Datron 1271");
        assert!((rows[0].ref_printed_ppm.unwrap() - 0.9).abs() < 1e-9);
        assert!((rows[1].ref_printed_ppm.unwrap() - 50.0).abs() < 1e-9);
        assert!((rows[2].ref_printed_ppm.unwrap() - 4.5).abs() < 1e-9);
        assert!((rows[3].ref_printed_ppm.unwrap() - 27.0).abs() < 1e-9);
        assert!((rows[4].ref_printed_ppm.unwrap() - 225.0).abs() < 1e-9);
    }

    #[test]
    fn evaluates_datron1281_printed_specs_across_functions() {
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            ref_spec_interval: CalInterval::Hours24,
            primary_dmm: crate::PrimaryReferenceDmm::Datron1281,
            ..Default::default()
        };
        cfg.uncertainty_budget.reference_instrument = ReferenceInstrumentKind::Datron1281;

        let pts = vec![
            sample_pt("DCV", 10.0, "V", 0.0),
            sample_pt("ACV", 10.0, "V", 1000.0),
            sample_pt("OHM", 10e3, "Ohm", 0.0),
            sample_pt("DCI", 10e-3, "A", 0.0),
            sample_pt("ACI", 10e-3, "A", 1000.0),
        ];
        let rows = evaluate_plan_uncertainty(&cfg, &pts);
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].ref_instrument_label, "Datron 1281");
        assert!((rows[0].ref_printed_ppm.unwrap() - 0.6).abs() < 1e-9);
        assert!((rows[1].ref_printed_ppm.unwrap() - 40.0).abs() < 1e-9);
        assert!((rows[2].ref_printed_ppm.unwrap() - 4.0).abs() < 1e-9);
        assert!((rows[3].ref_printed_ppm.unwrap() - 22.0).abs() < 1e-9);
        assert!((rows[4].ref_printed_ppm.unwrap() - 200.0).abs() < 1e-9);
    }

    #[test]
    fn evaluates_keithley2001_and_1801_printed_specs() {
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            ref_spec_interval: CalInterval::Hours24,
            primary_dmm: crate::PrimaryReferenceDmm::Keithley2001,
            ..Default::default()
        };
        cfg.uncertainty_budget.reference_instrument = ReferenceInstrumentKind::Keithley2001;

        let pts = vec![
            sample_pt("DCV", 10.0, "V", 0.0),
            sample_pt("OHM", 10e3, "Ohm", 0.0),
        ];
        let rows = evaluate_plan_uncertainty(&cfg, &pts);
        assert_eq!(rows[0].ref_instrument_label, "Keithley 2001");
        assert!((rows[0].ref_printed_ppm.unwrap() - 15.0).abs() < 1e-9);

        cfg.keithley2001_preamp_1801 = true;
        cfg.ref_spec_interval = CalInterval::Days90;
        let preamp_pts = vec![sample_pt("DCV", 20e-6, "V", 0.0)];
        let preamp_rows = evaluate_plan_uncertainty(&cfg, &preamp_pts);
        assert_eq!(preamp_rows[0].ref_instrument_label, "Keithley 2001 + 1801");
        assert!((preamp_rows[0].ref_printed_ppm.unwrap() - 510.0).abs() < 1e-9);
    }

    #[test]
    fn engineering_si_and_ppm_percent_and_zero_point_abs_tolerance() {
        assert_eq!(format_engineering_si(0.0, "V"), "0.000 V");
        assert_eq!(format_engineering_si(0.1, "V"), "100 mV");
        assert_eq!(format_engineering_si(10.0, "V"), "10 V");
        assert_eq!(format_engineering_si(10_000.0, "Ω"), "10 kΩ");
        assert_eq!(format_engineering_si(1.2e-6, "V"), "1.2 µV");

        assert_eq!(format_ppm_or_percent(3.5), "3.50 ppm");
        assert_eq!(format_ppm_or_percent(1000.0), "1000.0 ppm");
        assert_eq!(format_ppm_or_percent(1500.0), "0.1500 %");
        assert_eq!(format_ppm_or_percent(25_000.0), "2.500 %");

        // Zero-point DCV on Fluke 5720A must yield None relative ppm and finite positive abs tol
        let cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5720A,
            cal_spec_interval: CalInterval::Year1,
            ref_spec_interval: CalInterval::Year1,
            primary_dmm: crate::PrimaryReferenceDmm::Hp3458A,
            ..Default::default()
        };
        let zero_pt = sample_pt("DCV", 0.0, "V", 0.0);
        let rows = evaluate_plan_uncertainty(&cfg, &[zero_pt]);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].source_printed_ppm.is_none());
        assert!(rows[0].source_tolerance_abs_si.is_some_and(|v| v > 0.0));
        assert!(rows[0].ref_tolerance_abs_si.is_some_and(|v| v > 0.0));

        // Zero-point DCV on Datron 4808 R6 (10 V range)
        let mut d_cfg = cfg.clone();
        d_cfg.calibrator_family = CalibratorFamily::Datron4808;
        let mut d_zero = sample_pt("DCV", 0.0, "V", 0.0);
        d_zero.range_token = "R6".to_string();
        let d_rows = evaluate_plan_uncertainty(&d_cfg, &[d_zero]);
        assert!(d_rows[0].source_printed_ppm.is_none());
        assert!(d_rows[0].source_tolerance_abs_si.is_some_and(|v| v > 0.0));
    }

    #[test]
    fn fluke_5450a_dut_and_ref_intervals_are_independent_and_short_zero_floor_is_exact() {
        let mut cfg = RunConfiguration {
            calibrator_family: CalibratorFamily::Fluke5450A,
            cal_spec_interval: CalInterval::Year1,
            ref_spec_interval: CalInterval::Year1,
            primary_dmm: crate::PrimaryReferenceDmm::Hp3458A,
            ..Default::default()
        };
        let mut short_pt = sample_pt("OHM", 0.0, "OHM", 0.0);
        short_pt.dmm_range_override = Some(10.0);
        let one_k_pt = sample_pt("OHM", 1_000.0, "OHM", 0.0);

        let base = evaluate_plan_uncertainty(&cfg, &[short_pt.clone(), one_k_pt.clone()]);
        let src_1y = base[1].source_printed_ppm.unwrap();
        let ref_1y = base[1].ref_printed_ppm.unwrap();
        // HP 3458A 10 Ω 4W 1y range floor = 5 ppm × 10 Ω = 50 µΩ
        assert!(
            (base[0].ref_tolerance_abs_si.unwrap() - 50.0e-6).abs() < 1e-12,
            "expected 50 uOhm, got {:?}",
            base[0].ref_tolerance_abs_si
        );

        // Changing DUT interval ONLY must change source_printed_ppm, leaving ref_printed_ppm unchanged
        cfg.cal_spec_interval = CalInterval::Hours24;
        let dut_24h = evaluate_plan_uncertainty(&cfg, &[short_pt.clone(), one_k_pt.clone()]);
        let src_24h = dut_24h[1].source_printed_ppm.unwrap();
        assert!(
            src_24h < src_1y,
            "expected 5450A 24h ({src_24h}) < 1y ({src_1y})"
        );
        assert!(
            (dut_24h[1].ref_printed_ppm.unwrap() - ref_1y).abs() < 1e-12,
            "changing DUT interval must not alter reference uncertainty"
        );

        // Changing Reference interval ONLY must change ref_printed_ppm and zero floor, leaving source_printed_ppm unchanged
        cfg.ref_spec_interval = CalInterval::Hours24;
        let ref_24h = evaluate_plan_uncertainty(&cfg, &[short_pt, one_k_pt]);
        assert!(
            (ref_24h[1].source_printed_ppm.unwrap() - src_24h).abs() < 1e-12,
            "changing Reference interval must not alter DUT uncertainty"
        );
        assert!(
            ref_24h[1].ref_printed_ppm.unwrap() < ref_1y,
            "expected 3458A 24h < 1y"
        );
        // HP 3458A 10 Ω 4W 24h range floor = 3 ppm × 10 Ω = 30 µΩ
        assert!(
            (ref_24h[0].ref_tolerance_abs_si.unwrap() - 30.0e-6).abs() < 1e-12,
            "expected 30 uOhm, got {:?}",
            ref_24h[0].ref_tolerance_abs_si
        );
    }
}
