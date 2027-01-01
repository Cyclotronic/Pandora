//! Serializable Test Points Uncertainty Budget configuration & override schema.
//! Per-point uncertainty recalculation lives in `pandora_analysis::uncertainty_budget`.

use crate::fluke57xx_specs::SpecConfidence;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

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
    /// Per-point reference instrument absolute SI uncertainty overrides (in base unit V, A, Ω),
    /// keyed by [`point_uncertainty_key`]. Works on both zero points and non-zero points.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub per_point_ref_abs_overrides: BTreeMap<String, f64>,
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
