//! Live post-capture uncertainty recalculation engine for Pandora 0.8.x (Phase 2).
//!
//! Separates immutable capture-time hardware context ([`CaptureHardwareContext`]) from the
//! active post-capture [`EvaluationProfile`] so changing any instrument's specification profile
//! (published interval or attached [`DigitalCalReport`]) globally recalculates all non-user-
//! overridden uncertainties, TURs, `% of Spec` ratios, and `SpecGrade` verdicts across:
//!
//! * Main Verification Results ([`RangePointResult`])
//! * DUT AC Flatness & WBV sweeps ([`AcFlatnessPointRecord`])
//! * Linearity / INL sweeps ([`LinearityPointRecord`])
//!
//! Per-point operator overrides are keyed by `(point_id, footprint_id)` so live recalculation
//! never clobbers explicit user overrides and never collides across multi-instrument setups.

use crate::cal_report::{DigitalCalReport, MeasureFunction};
use crate::datron_specs::{lookup_datron_cal_uncertainty, lookup_datron_spec, DatronSpecInterval};
use crate::fluke57xx_specs::{lookup_fluke57xx_spec_with_booster, SpecConfidence};
use crate::manual_specs::{
    compute_tur, fluke_5790a_acv_uncert_ppm_checked, meter_3458a_uncertainty_for_tier,
    meter_3458a_zero_uncertainty_ppm_fs, CalInterval, Meter3458ARefTier,
};
use crate::protocol::{
    AcFlatnessPointRecord, CalibratorFamily, LinearityPointRecord, Meter5790AInputChoice,
    RangePointResult, ReadbackSource,
};
use crate::uncertainty_budget::UncertaintyContributor;
use crate::SpecGrade;
use chrono::{DateTime, Utc};
use pandora_instruments::datron1271::{
    datron1271_uncertainty_for_value, Datron1271CalWindow, Datron1271Function,
};
use pandora_instruments::datron1281::{
    datron1281_uncertainty_for_value, Datron1281CalWindow, Datron1281Function,
};
use pandora_instruments::datron4708::DatronModel;
use pandora_instruments::datron4950::{
    datron4950_uncertainty_for_value, Datron4950CalWindow, Datron4950Function,
};
use pandora_instruments::fluke8508a::{
    fluke8508a_uncertainty_for_value, Fluke8508aCalWindow, Fluke8508aFunction,
};
use pandora_instruments::hp34420a::{
    hp34420a_uncertainty_for_value, Hp34420aCalWindow, Hp34420aFunction,
};
use pandora_instruments::ial::FootprintId;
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
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Active measurement mode flags recorded at capture time that affect datasheet specification
/// table lookups during post-capture recalculation.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptureModeFlags {
    /// True-Ohms / Offset-Compensated Ohms (OCOMP) active on the reference meter.
    #[serde(default)]
    pub true_ohms: bool,
    /// Fluke 5725A high-current/high-voltage amplifier booster active on the source calibrator.
    #[serde(default)]
    pub use_5725a_booster: bool,
    /// Keithley 1801 nanovolt preamp active on a Keithley 2001 reference DMM.
    #[serde(default)]
    pub keithley2001_preamp_1801: bool,
    /// HP/Agilent/Keysight 3458A stability tier active at capture time (Standard / Opt 002 / HFL).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_3458a_tier: Option<Meter3458ARefTier>,
    /// Fluke 5790A/B input terminal selection active at capture time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluke_5790_input: Option<Meter5790AInputChoice>,
    /// Fluke 5790A/B HiRes mode state at capture time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fluke_5790_hires: Option<bool>,
    /// External / A40B current shunt resistance in ohms active at capture time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_shunt_ohms: Option<f64>,
    /// Optional AC filter band, aperture, or LFRMS mode descriptor recorded at capture time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ac_filter_band: Option<String>,
}

/// Immutable hardware context captured alongside each measured datapoint so post-capture
/// uncertainty recalculation has exact participating Footprints, SI ranges, and mode flags.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CaptureHardwareContext {
    /// Footprint ID of the source / DUT instrument for this datapoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_footprint_id: Option<FootprintId>,
    /// Footprint ID of the measurement reference instrument for this datapoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_footprint_id: Option<FootprintId>,
    /// Active interconnect, shunt, or divider Footprint IDs in the signal path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub interconnect_footprint_ids: Vec<FootprintId>,
    /// Active auxiliary sensor Footprint IDs (e.g. lab THP logger, airbath thermometer).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub auxiliary_footprint_ids: Vec<FootprintId>,
    /// IAL driver identifier of the source / DUT instrument (e.g. `"datron_4808"`, `"fluke_5720a"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_driver_id: Option<String>,
    /// IAL driver identifier of the measurement reference instrument (e.g. `"datron_1281"`, `"hp_3458a"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_driver_id: Option<String>,
    /// Actual numeric hardware range on the source / DUT instrument in base SI units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_range_si: Option<f64>,
    /// Hardware range token on the source / DUT instrument (e.g. `"R10V"`, `"10V"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_range_token: Option<String>,
    /// Actual numeric hardware range on the reference instrument in base SI units.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_range_si: Option<f64>,
    /// Hardware range token / label on the reference instrument (e.g. `"10 V"`, `"10 kΩ"`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_range_token: Option<String>,
    /// Active hardware measurement mode flags at capture time.
    #[serde(default)]
    pub mode_flags: CaptureModeFlags,
}

/// Specification source selected for a single Footprint in an [`EvaluationProfile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FootprintSpecSelection {
    /// Published manufacturer specification table for the given calibration interval.
    PublishedInterval(CalInterval),
    /// As-calibrated uncertainty from the [`DigitalCalReport`] attached to this Footprint.
    AsCalibratedReport,
    /// Explicit fixed specification / uncertainty limit in ppm for this Footprint.
    CustomFixedPpm(f64),
}

impl Default for FootprintSpecSelection {
    fn default() -> Self {
        Self::PublishedInterval(CalInterval::Year1)
    }
}

/// Per-instrument specification profile inside an [`EvaluationProfile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootprintSpecProfile {
    pub footprint_id: FootprintId,
    /// IAL driver identifier (e.g. `"datron_4808"`, `"datron_1281"`, `"hp_3458a"`).
    pub driver_id: String,
    #[serde(default)]
    pub selection: FootprintSpecSelection,
    /// Confidence level for published manufacturer specifications (`95%` default).
    #[serde(default)]
    pub spec_confidence: SpecConfidence,
    /// Include printed factory Calibration Uncertainty in Datron 4708/4808 90d/1y absolute budgets.
    #[serde(default = "default_true")]
    pub include_factory_cal_uncert: bool,
    /// Optional source calibration-standard uncertainty (ppm) RSS-combined with published specs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_cal_std_uncert_ppm: Option<f64>,
    /// Optional HP 3458A stability tier override for evaluation (falls back to capture-time tier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter_3458a_tier: Option<Meter3458ARefTier>,
}

fn default_true() -> bool {
    true
}

impl FootprintSpecProfile {
    pub fn published(
        footprint_id: FootprintId,
        driver_id: impl Into<String>,
        interval: CalInterval,
    ) -> Self {
        Self {
            footprint_id,
            driver_id: driver_id.into(),
            selection: FootprintSpecSelection::PublishedInterval(interval),
            spec_confidence: SpecConfidence::default(),
            include_factory_cal_uncert: true,
            source_cal_std_uncert_ppm: None,
            meter_3458a_tier: None,
        }
    }

    pub fn as_calibrated(footprint_id: FootprintId, driver_id: impl Into<String>) -> Self {
        Self {
            footprint_id,
            driver_id: driver_id.into(),
            selection: FootprintSpecSelection::AsCalibratedReport,
            spec_confidence: SpecConfidence::default(),
            include_factory_cal_uncert: true,
            source_cal_std_uncert_ppm: None,
            meter_3458a_tier: None,
        }
    }
}

/// Explicit operator per-point override that live recalculation preserves without clobbering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UserPointOverride {
    pub value_ppm: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl UserPointOverride {
    pub fn new(value_ppm: f64) -> Self {
        Self {
            value_ppm,
            note: None,
        }
    }

    pub fn with_note(value_ppm: f64, note: impl Into<String>) -> Self {
        Self {
            value_ppm,
            note: Some(note.into()),
        }
    }
}

/// Builds a collision-free override map key from `(point_id, footprint_id)`.
pub fn point_footprint_override_key(point_id: &str, footprint_id: &str) -> String {
    format!("{}|{}", point_id.trim(), footprint_id.trim())
}

/// Post-capture evaluation profile decoupled from the immutable physical [`ResolvedTestPlan`].
///
/// Changing any instrument's [`FootprintSpecProfile`] and calling [`recalculate_all`] recomputes
/// all non-user-overridden uncertainties, TURs, `% of Spec`, and `SpecGrade` verdicts globally.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EvaluationProfile {
    pub profile_name: String,
    pub evaluated_at_utc: DateTime<Utc>,
    /// Per-instrument specification profiles keyed by [`FootprintId`].
    #[serde(default)]
    pub footprint_profiles: BTreeMap<FootprintId, FootprintSpecProfile>,
    /// Attached machine-readable calibration certificates keyed by [`FootprintId`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cal_reports: BTreeMap<FootprintId, DigitalCalReport>,
    /// Per-point, per-footprint operator overrides keyed by [`point_footprint_override_key`].
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub user_overrides: BTreeMap<String, UserPointOverride>,
    /// Optional per-point additional RSS uncertainty overrides keyed by `point_id`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub point_extra_overrides: BTreeMap<String, UserPointOverride>,
    /// Additional named uncertainty contributors (interconnects, thermal EMF, shunts, dividers).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_contributors: Vec<UncertaintyContributor>,
    /// Optional global additional reference uncertainty (ppm, RSS-combined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global_ref_extra_ppm: Option<f64>,
    /// Optional external current shunt uncertainty (ppm, applied to DCI/ACI, RSS-combined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shunt_uncert_ppm: Option<f64>,
    /// Optional external voltage divider uncertainty (ppm, applied to DCV/ACV, RSS-combined).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub divider_uncert_ppm: Option<f64>,
}

impl Default for EvaluationProfile {
    fn default() -> Self {
        Self {
            profile_name: "Default Evaluation".to_string(),
            evaluated_at_utc: Utc::now(),
            footprint_profiles: BTreeMap::new(),
            cal_reports: BTreeMap::new(),
            user_overrides: BTreeMap::new(),
            point_extra_overrides: BTreeMap::new(),
            extra_contributors: Vec::new(),
            global_ref_extra_ppm: None,
            shunt_uncert_ppm: None,
            divider_uncert_ppm: None,
        }
    }
}

impl EvaluationProfile {
    pub fn new(profile_name: impl Into<String>) -> Self {
        Self {
            profile_name: profile_name.into(),
            ..Self::default()
        }
    }

    pub fn set_footprint_profile(&mut self, profile: FootprintSpecProfile) {
        self.footprint_profiles
            .insert(profile.footprint_id.clone(), profile);
    }

    pub fn attach_cal_report(&mut self, footprint_id: FootprintId, report: DigitalCalReport) {
        self.cal_reports.insert(footprint_id, report);
    }

    pub fn set_user_override(
        &mut self,
        point_id: &str,
        footprint_id: &FootprintId,
        override_val: UserPointOverride,
    ) {
        self.user_overrides.insert(
            point_footprint_override_key(point_id, footprint_id.as_str()),
            override_val,
        );
    }

    pub fn clear_user_override(&mut self, point_id: &str, footprint_id: &FootprintId) {
        self.user_overrides.remove(&point_footprint_override_key(
            point_id,
            footprint_id.as_str(),
        ));
    }

    pub fn get_user_override(
        &self,
        point_id: &str,
        footprint_id: &FootprintId,
    ) -> Option<&UserPointOverride> {
        self.user_overrides.get(&point_footprint_override_key(
            point_id,
            footprint_id.as_str(),
        ))
    }

    /// Resolves the active [`FootprintSpecProfile`] for a footprint ID, or falls back to the
    /// first profile matching `driver_id` when evaluating legacy records without explicit IDs.
    pub fn resolve_profile(
        &self,
        footprint_id: Option<&FootprintId>,
        driver_id: Option<&str>,
    ) -> Option<&FootprintSpecProfile> {
        if let Some(fp) = footprint_id {
            if let Some(p) = self.footprint_profiles.get(fp) {
                return Some(p);
            }
        }
        if let Some(drv) = driver_id {
            return self
                .footprint_profiles
                .values()
                .find(|p| p.driver_id.eq_ignore_ascii_case(drv));
        }
        None
    }
}

/// Outcome of recalculating a single captured datapoint.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PointRecalcOutcome {
    pub updated: bool,
    pub source_override_preserved: bool,
    pub reference_override_preserved: bool,
}

/// Summary returned by [`recalculate_all`] across all result families.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecalculationSummary {
    pub main_points_updated: usize,
    pub ac_flatness_points_updated: usize,
    pub linearity_points_updated: usize,
    pub preserved_user_overrides: usize,
}

fn map_measure_function(func: &str) -> Option<MeasureFunction> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(MeasureFunction::Dcv),
        "ACV" | "WBV" | "WB" => Some(MeasureFunction::Acv),
        "DCI" => Some(MeasureFunction::Dci),
        "ACI" => Some(MeasureFunction::Aci),
        "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => Some(MeasureFunction::Ohm4W),
        "OHM2W" | "RES2W" => Some(MeasureFunction::Ohm2W),
        "FREQ" | "HZ" => Some(MeasureFunction::Freq),
        "TEMP" => Some(MeasureFunction::Temp),
        "RATIO" => Some(MeasureFunction::Ratio),
        _ => None,
    }
}

fn map_cal_function(func: &str) -> Option<CalFunction> {
    match func.trim().to_ascii_uppercase().as_str() {
        "DCV" => Some(CalFunction::DcVolts),
        "ACV" => Some(CalFunction::AcVolts),
        "DCI" => Some(CalFunction::DcCurrent),
        "ACI" => Some(CalFunction::AcCurrent),
        "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => Some(CalFunction::Resistance4W),
        "OHM2W" | "RES2W" => Some(CalFunction::Resistance2W),
        "WBV" | "WB" => Some(CalFunction::WidebandAc),
        _ => None,
    }
}

/// Infers an IAL `driver_id` from a free-text model/role label (used for legacy 0.7.x records
/// that predate [`CaptureHardwareContext`]).
pub fn infer_driver_id_from_label(label: &str) -> Option<&'static str> {
    let up = label.to_ascii_uppercase();
    if up.contains("4808") {
        Some("datron_4808")
    } else if up.contains("4708") {
        Some("datron_4708")
    } else if up.contains("4200") {
        Some("datron_4200a")
    } else if up.contains("5730") {
        Some("fluke_5730a")
    } else if up.contains("5720") {
        Some("fluke_5720a")
    } else if up.contains("5700A/EP") || up.contains("5700AEP") {
        Some("fluke_5700aep")
    } else if up.contains("5700") {
        Some("fluke_5700a")
    } else if up.contains("5440") {
        Some("fluke_5440b")
    } else if up.contains("5450") {
        Some("fluke_5450a")
    } else if up.contains("3458") {
        Some("hp_3458a")
    } else if up.contains("5790") {
        Some("fluke_5790a")
    } else if up.contains("1281") {
        Some("datron_1281")
    } else if up.contains("1271") {
        Some("datron_1271")
    } else if up.contains("4950") {
        Some("datron_4950")
    } else if up.contains("8508") {
        Some("fluke_8508a")
    } else if up.contains("2002") {
        Some("keithley_2002")
    } else if up.contains("2001") {
        Some("keithley_2001")
    } else if up.contains("3065") {
        Some("siglent_sdm3065x")
    } else if up.contains("34420") {
        Some("hp_34420a")
    } else if up.contains("2182A") {
        Some("keithley_2182a")
    } else if up.contains("2182") {
        Some("keithley_2182")
    } else if up.contains("182") {
        Some("keithley_182")
    } else if up.contains("6010") {
        Some("mil_6010b")
    } else {
        None
    }
}

/// Evaluates the specification or uncertainty (in ppm) for a single instrument driver under the
/// selected [`FootprintSpecProfile`], returning `(ppm, human_readable_source_label)`.
#[allow(clippy::too_many_arguments)]
pub fn lookup_driver_spec_ppm(
    driver_id: &str,
    func: &str,
    nominal_si: f64,
    freq_hz: f64,
    range_si: Option<f64>,
    profile: &FootprintSpecProfile,
    mode_flags: &CaptureModeFlags,
    cal_report: Option<&DigitalCalReport>,
) -> Option<(f64, String)> {
    let fc = func.trim().to_ascii_uppercase();
    let drv = driver_id.trim().to_ascii_lowercase();

    match profile.selection {
        FootprintSpecSelection::CustomFixedPpm(ppm) => {
            if ppm.is_finite() && ppm >= 0.0 {
                Some((ppm, format!("Custom Fixed ({ppm:.3} ppm)")))
            } else {
                None
            }
        }
        FootprintSpecSelection::AsCalibratedReport => {
            let report = cal_report?;
            let mfn = map_measure_function(&fc)?;
            let hit = report.lookup_point(mfn, nominal_si, freq_hz)?;
            let denom = if nominal_si.abs() > 1e-15 {
                nominal_si.abs()
            } else {
                range_si.filter(|r| r.is_finite() && *r > 1e-15)?
            };
            let ppm = (hit.expanded_unc_si.abs() / denom) * 1.0e6;
            let match_tag = if hit.exact_match { "exact" } else { "nearest" };
            Some((
                ppm,
                format!(
                    "Cal Certificate {} ({}, {match_tag})",
                    report.cert_id, report.cal_date
                ),
            ))
        }
        FootprintSpecSelection::PublishedInterval(interval) => lookup_published_driver_spec_ppm(
            &drv, &fc, nominal_si, freq_hz, range_si, interval, profile, mode_flags,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn lookup_published_driver_spec_ppm(
    drv: &str,
    fc: &str,
    nominal_si: f64,
    freq_hz: f64,
    range_si: Option<f64>,
    interval: CalInterval,
    profile: &FootprintSpecProfile,
    mode_flags: &CaptureModeFlags,
) -> Option<(f64, String)> {
    let ac_freq_opt = |min_hz: f64| -> Option<f64> {
        if matches!(fc, "ACV" | "ACI" | "WBV" | "WB") {
            Some(freq_hz.max(min_hz))
        } else {
            None
        }
    };

    match drv {
        "fluke_5700a" | "fluke_5700aep" | "fluke_5720a" | "fluke_5730a" => {
            let fam = match drv {
                "fluke_5700a" => CalibratorFamily::Fluke5700A,
                "fluke_5700aep" => CalibratorFamily::Fluke5700Aep,
                "fluke_5720a" => CalibratorFamily::Fluke5720A,
                _ => CalibratorFamily::Fluke5730A,
            };
            let res = lookup_fluke57xx_spec_with_booster(
                fam,
                fc,
                nominal_si,
                freq_hz,
                interval,
                profile.spec_confidence,
                mode_flags.use_5725a_booster,
            )?;
            let mut ppm = res.total_ppm;
            if let Some(cal_std) = profile.source_cal_std_uncert_ppm {
                if cal_std > 0.0 && cal_std.is_finite() {
                    ppm = (ppm * ppm + cal_std * cal_std).sqrt();
                }
            }
            Some((
                ppm,
                format!(
                    "{} ({}, {})",
                    fam.label(),
                    interval.as_str(),
                    profile.spec_confidence.label()
                ),
            ))
        }
        "fluke_5440b" => {
            if fc != "DCV" {
                return None;
            }
            let win = match interval {
                CalInterval::Hours24 => pandora_instruments::Fluke5440bCalWindow::Hours24,
                CalInterval::Days90 => pandora_instruments::Fluke5440bCalWindow::Days90,
                CalInterval::Days180 => pandora_instruments::Fluke5440bCalWindow::Days180,
                CalInterval::Year1 | CalInterval::Years2 => {
                    pandora_instruments::Fluke5440bCalWindow::Year1
                }
            };
            let include_nat =
                profile.include_factory_cal_uncert && profile.source_cal_std_uncert_ppm.is_none();
            let mut ppm = if nominal_si.abs() > 1e-12 {
                pandora_instruments::fluke5440b_uncertainty_ppm(
                    nominal_si,
                    win,
                    false,
                    include_nat,
                )?
            } else {
                let denom = range_si.filter(|r| r.is_finite() && *r > 1e-12)?;
                let abs_v = pandora_instruments::fluke5440b_uncertainty_abs_volts(
                    0.0,
                    win,
                    false,
                    include_nat,
                )?;
                (abs_v / denom) * 1.0e6
            };
            if let Some(cal_std) = profile.source_cal_std_uncert_ppm {
                if cal_std > 0.0 && cal_std.is_finite() {
                    ppm = (ppm * ppm + cal_std * cal_std).sqrt();
                }
            }
            Some((ppm, format!("Fluke 5440A/B ({})", interval.as_str())))
        }
        "fluke_5450a" => {
            let is_two_wire = matches!(fc, "OHM2W" | "RES2W");
            let is_four_wire = matches!(fc, "OHM" | "OHM4W" | "OHMF" | "RES4W" | "OHM-DCC");
            if !is_two_wire && !is_four_wire {
                return None;
            }
            let win = match interval {
                CalInterval::Hours24 => pandora_instruments::Fluke5450aCalWindow::Hours24,
                CalInterval::Days90 | CalInterval::Days180 => {
                    pandora_instruments::Fluke5450aCalWindow::Days90
                }
                CalInterval::Year1 | CalInterval::Years2 => {
                    pandora_instruments::Fluke5450aCalWindow::Year1
                }
            };
            let enhanced_24h = matches!(interval, CalInterval::Hours24);
            let mut ppm = if nominal_si.abs() < 1e-6 {
                let short_spec = pandora_instruments::fluke5450a_spec_for_nominal(0.0)?;
                let denom = range_si
                    .filter(|r| r.is_finite() && *r > 1e-9)
                    .unwrap_or(10.0);
                (short_spec.short_abs_mohm * 1.0e-3 / denom) * 1.0e6
            } else {
                pandora_instruments::fluke5450a_uncertainty_ppm(
                    nominal_si,
                    win,
                    is_two_wire,
                    enhanced_24h,
                )?
            };
            if let Some(cal_std) = profile.source_cal_std_uncert_ppm {
                if cal_std > 0.0 && cal_std.is_finite() {
                    ppm = (ppm * ppm + cal_std * cal_std).sqrt();
                }
            }
            let mode_lbl = if is_two_wire { "2W Comp" } else { "4W" };
            Some((
                ppm,
                format!("Fluke 5450A {mode_lbl} ({})", interval.as_str()),
            ))
        }
        "datron_4708" | "datron_4808" | "datron_4200a" => {
            let model = match drv {
                "datron_4708" => DatronModel::Datron4708,
                "datron_4200a" => DatronModel::Datron4200A,
                _ => DatronModel::Datron4808,
            };
            let d_intv = match interval {
                CalInterval::Hours24 => DatronSpecInterval::Hours24,
                CalInterval::Days90 => DatronSpecInterval::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    DatronSpecInterval::Year1
                }
            };
            let cal_fn = map_cal_function(fc)?;
            let freq_opt = if freq_hz > 0.0 { Some(freq_hz) } else { None };
            let spec = lookup_datron_spec(model, d_intv, cal_fn, nominal_si, freq_opt)?;
            let mut ppm = spec.total_ppm?;
            if interval != CalInterval::Hours24 {
                let cal_std = if let Some(user_std) = profile.source_cal_std_uncert_ppm {
                    Some(user_std)
                } else if profile.include_factory_cal_uncert {
                    lookup_datron_cal_uncertainty(model, cal_fn, nominal_si, freq_opt).map(
                        |(p, fl)| {
                            if nominal_si.abs() > 1e-15 {
                                p + (fl / nominal_si.abs()) * 1.0e6
                            } else {
                                p
                            }
                        },
                    )
                } else {
                    None
                };
                if let Some(c) = cal_std {
                    if c > 0.0 && c.is_finite() {
                        ppm = (ppm * ppm + c * c).sqrt();
                    }
                }
            }
            let lbl = match drv {
                "datron_4708" => "Datron 4708",
                "datron_4200a" => "Datron 4200A",
                _ => "Datron 4808",
            };
            Some((ppm, format!("{lbl} ({})", interval.as_str())))
        }
        "hp_3458a" => {
            let tier = profile
                .meter_3458a_tier
                .or(mode_flags.meter_3458a_tier)
                .unwrap_or_default();
            let ppm = if nominal_si.abs() <= 1e-15 {
                let default_rng = match fc {
                    "OHM" | "OHMF" | "OHM2W" | "RES4W" | "RES2W" | "OHM-DCC" => 10.0,
                    "DCI" | "ACI" => 1.0e-4,
                    _ => 0.1,
                };
                let dmm_rng = range_si
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(default_rng);
                meter_3458a_zero_uncertainty_ppm_fs(fc, dmm_rng, dmm_rng, interval, tier)?
            } else {
                meter_3458a_uncertainty_for_tier(fc, nominal_si, freq_hz, interval, tier, range_si)?
            };
            Some((
                ppm,
                format!("{} ({})", tier.cert_label(), interval.as_str()),
            ))
        }
        "fluke_5790a" | "fluke_5790b" => {
            if matches!(fc, "ACV" | "WBV" | "WB") {
                let ppm = fluke_5790a_acv_uncert_ppm_checked(nominal_si.abs(), freq_hz, interval)?;
                let lbl = if drv == "fluke_5790b" {
                    "Fluke 5790B"
                } else {
                    "Fluke 5790A"
                };
                Some((ppm, format!("{lbl} ({})", interval.as_str())))
            } else {
                None
            }
        }
        "datron_1281" => {
            let dfn = match fc {
                "DCV" => Datron1281Function::DcVolts,
                "ACV" | "WBV" | "WB" => Datron1281Function::AcVolts,
                "DCI" => Datron1281Function::DcCurrent,
                "ACI" => Datron1281Function::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => {
                    if mode_flags.true_ohms {
                        Datron1281Function::TrueOhms
                    } else {
                        Datron1281Function::Resistance4W
                    }
                }
                "OHM2W" | "RES2W" => Datron1281Function::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Datron1281CalWindow::Hours24,
                CalInterval::Days90 => Datron1281CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Datron1281CalWindow::Year1
                }
            };
            let u =
                datron1281_uncertainty_for_value(dfn, nominal_si, ac_freq_opt(1.0), win, range_si)?;
            let ppm = u.ppm_uncertainty.or_else(|| {
                let z_rng = range_si
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(u.range);
                (z_rng > 1e-15 && u.abs_uncertainty.is_finite())
                    .then_some((u.abs_uncertainty / z_rng) * 1.0e6)
            })?;
            Some((ppm, format!("Datron 1281 ({})", interval.as_str())))
        }
        "datron_1271" => {
            let dfn = match fc {
                "DCV" => Datron1271Function::DcVolts,
                "ACV" | "WBV" | "WB" => Datron1271Function::AcVolts,
                "DCI" => Datron1271Function::DcCurrent,
                "ACI" => Datron1271Function::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => {
                    if mode_flags.true_ohms {
                        Datron1271Function::TrueOhms
                    } else {
                        Datron1271Function::Resistance4W
                    }
                }
                "OHM2W" | "RES2W" => Datron1271Function::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Datron1271CalWindow::Hours24,
                CalInterval::Days90 => Datron1271CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Datron1271CalWindow::Year1
                }
            };
            let u =
                datron1271_uncertainty_for_value(dfn, nominal_si, ac_freq_opt(1.0), win, range_si)?;
            let ppm = u.ppm_uncertainty.or_else(|| {
                let z_rng = range_si
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(u.range);
                (z_rng > 1e-15 && u.abs_uncertainty.is_finite())
                    .then_some((u.abs_uncertainty / z_rng) * 1.0e6)
            })?;
            Some((ppm, format!("Datron 1271 ({})", interval.as_str())))
        }
        "datron_4950" => {
            let dfn = match fc {
                "DCV" => Datron4950Function::DcVolts,
                "ACV" | "WBV" | "WB" => Datron4950Function::AcVolts,
                "DCI" => Datron4950Function::DcCurrent,
                "ACI" => Datron4950Function::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => {
                    if mode_flags.true_ohms {
                        Datron4950Function::TrueOhms
                    } else {
                        Datron4950Function::Resistance4W
                    }
                }
                "OHM2W" | "RES2W" => Datron4950Function::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Datron4950CalWindow::Hours24,
                CalInterval::Days90 => Datron4950CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Datron4950CalWindow::Year1
                }
            };
            let u = datron4950_uncertainty_for_value(
                dfn,
                nominal_si,
                ac_freq_opt(10.0),
                win,
                range_si,
            )?;
            let ppm = u.ppm_uncertainty.or_else(|| {
                let z_rng = range_si
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(u.range);
                (z_rng > 1e-15 && u.abs_uncertainty.is_finite())
                    .then_some((u.abs_uncertainty / z_rng) * 1.0e6)
            })?;
            Some((ppm, format!("Datron 4950 ({})", interval.as_str())))
        }
        "fluke_8508a" => {
            let ffn = match fc {
                "DCV" => Fluke8508aFunction::DcVolts,
                "ACV" | "WBV" | "WB" => Fluke8508aFunction::AcVolts,
                "DCI" => Fluke8508aFunction::DcCurrent,
                "ACI" => Fluke8508aFunction::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => {
                    if mode_flags.true_ohms {
                        Fluke8508aFunction::TrueOhms
                    } else {
                        Fluke8508aFunction::Resistance4W
                    }
                }
                "OHM2W" | "RES2W" => Fluke8508aFunction::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Fluke8508aCalWindow::Hours24,
                CalInterval::Days90 => Fluke8508aCalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Fluke8508aCalWindow::Year1
                }
            };
            let u =
                fluke8508a_uncertainty_for_value(ffn, nominal_si, ac_freq_opt(1.0), win, range_si)?;
            let ppm = u.ppm_uncertainty.or_else(|| {
                let z_rng = range_si
                    .filter(|r| r.is_finite() && *r > 0.0)
                    .unwrap_or(u.range);
                (z_rng > 1e-15 && u.abs_uncertainty.is_finite())
                    .then_some((u.abs_uncertainty / z_rng) * 1.0e6)
            })?;
            Some((ppm, format!("Fluke 8508A ({})", interval.as_str())))
        }
        "keithley_2002" => {
            let kfn = match fc {
                "DCV" => Keithley2002Function::DcVolts,
                "ACV" | "WBV" | "WB" => Keithley2002Function::AcVolts,
                "DCI" => Keithley2002Function::DcCurrent,
                "ACI" => Keithley2002Function::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => Keithley2002Function::Resistance4W,
                "OHM2W" | "RES2W" => Keithley2002Function::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Keithley2002CalWindow::Hours24,
                CalInterval::Days90 => Keithley2002CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 => Keithley2002CalWindow::Year1,
                CalInterval::Years2 => Keithley2002CalWindow::Year2,
            };
            let ppm = keithley2002_uncertainty_for_value(
                kfn,
                nominal_si,
                ac_freq_opt(20.0),
                win,
                range_si,
            )?
            .ppm_uncertainty?;
            Some((ppm, format!("Keithley 2002 ({})", interval.as_str())))
        }
        "keithley_2001" => {
            let kfn = match fc {
                "DCV" => Keithley2001Function::DcVolts,
                "ACV" | "WBV" | "WB" => Keithley2001Function::AcVolts,
                "DCI" => Keithley2001Function::DcCurrent,
                "ACI" => Keithley2001Function::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => Keithley2001Function::Resistance4W,
                "OHM2W" | "RES2W" => Keithley2001Function::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Keithley2001CalWindow::Hours24,
                CalInterval::Days90 => Keithley2001CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Keithley2001CalWindow::Year1
                }
            };
            let ppm = keithley2001_uncertainty_for_value(
                kfn,
                nominal_si,
                ac_freq_opt(1.0),
                win,
                range_si,
                mode_flags.keithley2001_preamp_1801,
            )?
            .ppm_uncertainty?;
            Some((ppm, format!("Keithley 2001 ({})", interval.as_str())))
        }
        "siglent_sdm3065x" => {
            let sfn = match fc {
                "DCV" => SiglentSdm3065xFunction::DcVolts,
                "ACV" | "WBV" | "WB" => SiglentSdm3065xFunction::AcVolts,
                "DCI" => SiglentSdm3065xFunction::DcCurrent,
                "ACI" => SiglentSdm3065xFunction::AcCurrent,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => SiglentSdm3065xFunction::Resistance4W,
                "OHM2W" | "RES2W" => SiglentSdm3065xFunction::Resistance2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => SiglentSdm3065xCalWindow::Hours24,
                CalInterval::Days90 => SiglentSdm3065xCalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    SiglentSdm3065xCalWindow::Year1
                }
            };
            let ppm =
                sdm3065x_uncertainty_for_value(sfn, nominal_si, ac_freq_opt(1.0), win, range_si)
                    .ok()?
                    .uncertainty_ppm?;
            Some((ppm, format!("Siglent SDM3065X ({})", interval.as_str())))
        }
        "hp_34420a" => {
            let hfn = match fc {
                "DCV" => Hp34420aFunction::DcVoltsCh1,
                "OHM" | "OHMF" | "RES4W" | "OHM-DCC" => Hp34420aFunction::Ohms4W,
                "OHM2W" | "RES2W" => Hp34420aFunction::Ohms2W,
                _ => return None,
            };
            let win = match interval {
                CalInterval::Hours24 => Hp34420aCalWindow::Hours24,
                CalInterval::Days90 => Hp34420aCalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Hp34420aCalWindow::Year1
                }
            };
            let ppm = hp34420a_uncertainty_for_value(hfn, nominal_si, win)?.total_ppm;
            Some((ppm, format!("HP 34420A ({})", interval.as_str())))
        }
        "keithley_182" => {
            if fc != "DCV" {
                return None;
            }
            let win = match interval {
                CalInterval::Hours24 => Keithley182CalWindow::Hours24,
                CalInterval::Days90 => Keithley182CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Keithley182CalWindow::Year1
                }
            };
            let ppm = keithley182_uncertainty_for_value(nominal_si, win)?.total_ppm;
            Some((ppm, format!("Keithley 182 ({})", interval.as_str())))
        }
        "keithley_2182" | "keithley_2182a" => {
            if fc != "DCV" {
                return None;
            }
            let variant = if drv == "keithley_2182a" {
                Keithley2182Variant::Model2182A
            } else {
                Keithley2182Variant::Model2182
            };
            let win = match interval {
                CalInterval::Hours24 => Keithley2182CalWindow::Hours24,
                CalInterval::Days90 => Keithley2182CalWindow::Days90,
                CalInterval::Days180 | CalInterval::Year1 | CalInterval::Years2 => {
                    Keithley2182CalWindow::Year1
                }
            };
            let ppm = keithley2182_uncertainty_for_value(
                variant,
                Keithley2182Function::DcVoltsCh1,
                nominal_si,
                win,
            )?
            .total_ppm;
            Some((ppm, format!("{} ({})", variant.label(), interval.as_str())))
        }
        _ => None,
    }
}

fn combine_extra_rss_ppm(
    profile: &EvaluationProfile,
    point_id: &str,
    func: &str,
    nominal_si: f64,
    range_si: f64,
) -> f64 {
    let fc = func.trim().to_ascii_uppercase();
    let mut sum_sq = 0.0_f64;
    if let Some(g) = profile.global_ref_extra_ppm {
        if g > 0.0 && g.is_finite() {
            sum_sq += g * g;
        }
    }
    if matches!(fc.as_str(), "DCI" | "ACI") {
        if let Some(s) = profile.shunt_uncert_ppm {
            if s > 0.0 && s.is_finite() {
                sum_sq += s * s;
            }
        }
    }
    if matches!(fc.as_str(), "DCV" | "ACV" | "WBV" | "WB") {
        if let Some(d) = profile.divider_uncert_ppm {
            if d > 0.0 && d.is_finite() {
                sum_sq += d * d;
            }
        }
    }
    for c in &profile.extra_contributors {
        if c.applies_to(&fc) {
            let v = c.evaluate_ppm(nominal_si, range_si);
            if v > 0.0 && v.is_finite() {
                sum_sq += v * v;
            }
        }
    }
    if let Some(ov) = profile.point_extra_overrides.get(point_id) {
        if ov.value_ppm > 0.0 && ov.value_ppm.is_finite() {
            sum_sq += ov.value_ppm * ov.value_ppm;
        }
    }
    sum_sq.sqrt()
}

fn resolve_source_and_ref_ids(
    ctx: Option<&CaptureHardwareContext>,
    legacy_source_label: Option<&str>,
    legacy_ref_label: Option<&str>,
    legacy_readback: Option<ReadbackSource>,
) -> (
    Option<FootprintId>,
    Option<String>,
    Option<FootprintId>,
    Option<String>,
) {
    let src_fp = ctx.and_then(|c| c.source_footprint_id.clone());
    let src_drv = ctx.and_then(|c| c.source_driver_id.clone()).or_else(|| {
        legacy_source_label
            .and_then(infer_driver_id_from_label)
            .map(String::from)
    });

    let ref_fp = ctx.and_then(|c| c.reference_footprint_id.clone());
    let ref_drv = ctx
        .and_then(|c| c.reference_driver_id.clone())
        .or_else(|| {
            legacy_ref_label
                .and_then(infer_driver_id_from_label)
                .map(String::from)
        })
        .or_else(|| match legacy_readback {
            Some(ReadbackSource::Hp3458A | ReadbackSource::SimulatedHp3458A) => {
                Some("hp_3458a".to_string())
            }
            Some(ReadbackSource::Fluke5790A | ReadbackSource::SimulatedFluke5790A) => {
                Some("fluke_5790a".to_string())
            }
            Some(ReadbackSource::Datron1271 | ReadbackSource::SimulatedDatron1271) => {
                Some("datron_1271".to_string())
            }
            Some(ReadbackSource::Datron1281 | ReadbackSource::SimulatedDatron1281) => {
                Some("datron_1281".to_string())
            }
            Some(ReadbackSource::Datron4950 | ReadbackSource::SimulatedDatron4950) => {
                Some("datron_4950".to_string())
            }
            Some(ReadbackSource::Fluke8508a | ReadbackSource::SimulatedFluke8508a) => {
                Some("fluke_8508a".to_string())
            }
            Some(ReadbackSource::Keithley2001 | ReadbackSource::SimulatedKeithley2001) => {
                Some("keithley_2001".to_string())
            }
            Some(ReadbackSource::Keithley2002 | ReadbackSource::SimulatedKeithley2002) => {
                Some("keithley_2002".to_string())
            }
            Some(ReadbackSource::Hp34420a | ReadbackSource::SimulatedHp34420a) => {
                Some("hp_34420a".to_string())
            }
            Some(ReadbackSource::Keithley182 | ReadbackSource::SimulatedKeithley182) => {
                Some("keithley_182".to_string())
            }
            Some(ReadbackSource::Keithley2182 | ReadbackSource::SimulatedKeithley2182) => {
                Some("keithley_2182a".to_string())
            }
            Some(ReadbackSource::SiglentSdm3065x | ReadbackSource::SimulatedSiglentSdm3065x) => {
                Some("siglent_sdm3065x".to_string())
            }
            None => None,
        });

    (src_fp, src_drv, ref_fp, ref_drv)
}

/// Recalculates a single [`RangePointResult`] under `profile`, respecting per-point user overrides.
pub fn recalculate_range_point(
    record: &mut RangePointResult,
    profile: &EvaluationProfile,
) -> PointRecalcOutcome {
    let mut outcome = PointRecalcOutcome::default();
    let point_id = record.effective_point_id();
    let nominal = record.nominal_setpoint.unwrap_or(record.nominal);
    let default_flags = CaptureModeFlags::default();
    let ctx = record.capture_context.as_ref();
    let mode_flags = ctx.map(|c| &c.mode_flags).unwrap_or(&default_flags);

    let (src_fp, src_drv, ref_fp, ref_drv) = resolve_source_and_ref_ids(
        ctx,
        record
            .instrument_roles
            .as_ref()
            .and_then(|r| r.source.as_deref()),
        record
            .instrument_roles
            .as_ref()
            .and_then(|r| r.reference_meter.as_deref()),
        record.readback_source,
    );

    let src_profile = profile.resolve_profile(src_fp.as_ref(), src_drv.as_deref());
    let ref_profile = profile.resolve_profile(ref_fp.as_ref(), ref_drv.as_deref());

    let effective_src_fp = src_fp
        .as_ref()
        .or_else(|| src_profile.map(|p| &p.footprint_id));
    let effective_ref_fp = ref_fp
        .as_ref()
        .or_else(|| ref_profile.map(|p| &p.footprint_id));

    // 1. Source / DUT specification limit (ppm)
    let mut new_spec_source = Vec::new();
    if let Some(fp) = effective_src_fp {
        if let Some(ov) = profile.get_user_override(&point_id, fp) {
            record.spec_ppm = ov.value_ppm;
            outcome.source_override_preserved = true;
            outcome.updated = true;
            new_spec_source.push(format!("Source Override ({:.3} ppm)", ov.value_ppm));
        } else if let Some(sp) = src_profile {
            let drv = src_drv.as_deref().unwrap_or(sp.driver_id.as_str());
            let cal_rep = profile.cal_reports.get(&sp.footprint_id);
            if let Some((ppm, lbl)) = lookup_driver_spec_ppm(
                drv,
                &record.function,
                nominal,
                record.freq_hz,
                ctx.and_then(|c| c.source_range_si),
                sp,
                mode_flags,
                cal_rep,
            ) {
                record.spec_ppm = ppm;
                outcome.updated = true;
                new_spec_source.push(lbl);
            }
        }
    }

    // 2. Reference instrument uncertainty (ppm) + RSS extra contributors
    let mut base_ref_ppm: Option<f64> = None;
    if let Some(fp) = effective_ref_fp {
        if let Some(ov) = profile.get_user_override(&point_id, fp) {
            base_ref_ppm = Some(ov.value_ppm);
            outcome.reference_override_preserved = true;
            outcome.updated = true;
            new_spec_source.push(format!("Ref Override ({:.3} ppm)", ov.value_ppm));
        } else if let Some(rp) = ref_profile {
            let drv = ref_drv.as_deref().unwrap_or(rp.driver_id.as_str());
            let cal_rep = profile.cal_reports.get(&rp.footprint_id);
            if let Some((ppm, lbl)) = lookup_driver_spec_ppm(
                drv,
                &record.function,
                nominal,
                record.freq_hz,
                ctx.and_then(|c| c.reference_range_si),
                rp,
                mode_flags,
                cal_rep,
            ) {
                base_ref_ppm = Some(ppm);
                outcome.updated = true;
                new_spec_source.push(lbl);
            }
        }
    }

    let range_eff = ctx
        .and_then(|c| c.reference_range_si.or(c.source_range_si))
        .unwrap_or_else(|| nominal.abs());
    let extra_rss = combine_extra_rss_ppm(profile, &point_id, &record.function, nominal, range_eff);
    if let Some(base) = base_ref_ppm {
        let combined = if extra_rss > 0.0 {
            (base * base + extra_rss * extra_rss).sqrt()
        } else {
            base
        };
        record.ref_uncert_ppm = Some(combined);
    } else if extra_rss > 0.0 {
        if let Some(prev) = record.ref_uncert_ppm {
            record.ref_uncert_ppm = Some((prev * prev + extra_rss * extra_rss).sqrt());
            outcome.updated = true;
        }
    }

    // 3. Recompute burst full_meas_uncert_ppm, TUR, % of Spec, and SpecGrade
    //    (skipping grade updates on placeholder rows without measurements)
    if outcome.updated {
        if !new_spec_source.is_empty() {
            record.spec_source = new_spec_source.join(" | ");
        }
        record
            .pre_stats
            .recompute_full_meas_uncert_ppm(record.ref_uncert_ppm);
        if let Some(ref mut post) = record.post_stats {
            post.recompute_full_meas_uncert_ppm(record.ref_uncert_ppm);
        }
        record.tur = record.stage_tur(&record.pre_stats).or_else(|| {
            record
                .ref_uncert_ppm
                .and_then(|u| compute_tur(record.spec_ppm, u))
        });
        if record.skipped_reason.is_none() && record.spec_ppm > 0.0 && record.spec_ppm.is_finite() {
            let pct_pre = (record.pre_stats.mean_ppm.abs() / record.spec_ppm) * 100.0;
            record.pct_of_spec_pre = pct_pre;
            record.pre_grade = SpecGrade::from_pct_of_spec(pct_pre);
            if let Some(ref post) = record.post_stats {
                let pct_post = (post.mean_ppm.abs() / record.spec_ppm) * 100.0;
                record.pct_of_spec_post = Some(pct_post);
                record.post_grade = Some(SpecGrade::from_pct_of_spec(pct_post));
            }
        }
    }

    outcome
}

/// Recalculates a single [`AcFlatnessPointRecord`] under `profile`, respecting user overrides.
pub fn recalculate_ac_flatness_point(
    record: &mut AcFlatnessPointRecord,
    profile: &EvaluationProfile,
) -> PointRecalcOutcome {
    let mut outcome = PointRecalcOutcome::default();
    let point_id = crate::protocol::point_id_for(
        &record.function,
        &record.range_token,
        record.programmed_amplitude,
        record.programmed_freq_hz,
    );
    let default_flags = CaptureModeFlags::default();
    let ctx = record.capture_context.as_ref();
    let mode_flags = ctx.map(|c| &c.mode_flags).unwrap_or(&default_flags);

    let (src_fp, src_drv, ref_fp, ref_drv) = resolve_source_and_ref_ids(ctx, None, None, None);
    let src_profile = profile.resolve_profile(src_fp.as_ref(), src_drv.as_deref());
    let ref_profile = profile.resolve_profile(ref_fp.as_ref(), ref_drv.as_deref());

    let effective_src_fp = src_fp
        .as_ref()
        .or_else(|| src_profile.map(|p| &p.footprint_id));
    let effective_ref_fp = ref_fp
        .as_ref()
        .or_else(|| ref_profile.map(|p| &p.footprint_id));

    let mut labels = Vec::new();
    if let Some(fp) = effective_src_fp {
        if let Some(ov) = profile.get_user_override(&point_id, fp) {
            record.uut_spec_ppm = Some(ov.value_ppm);
            outcome.source_override_preserved = true;
            outcome.updated = true;
            labels.push(format!("Source Override ({:.3} ppm)", ov.value_ppm));
        } else if let Some(sp) = src_profile {
            let drv = src_drv.as_deref().unwrap_or(sp.driver_id.as_str());
            let cal_rep = profile.cal_reports.get(&sp.footprint_id);
            if let Some((ppm, lbl)) = lookup_driver_spec_ppm(
                drv,
                &record.function,
                record.programmed_amplitude,
                record.programmed_freq_hz,
                ctx.and_then(|c| c.source_range_si),
                sp,
                mode_flags,
                cal_rep,
            ) {
                record.uut_spec_ppm = Some(ppm);
                outcome.updated = true;
                labels.push(lbl);
            }
        }
    }

    let mut base_ref_ppm: Option<f64> = None;
    if let Some(fp) = effective_ref_fp {
        if let Some(ov) = profile.get_user_override(&point_id, fp) {
            base_ref_ppm = Some(ov.value_ppm);
            outcome.reference_override_preserved = true;
            outcome.updated = true;
            labels.push(format!("Ref Override ({:.3} ppm)", ov.value_ppm));
        } else if let Some(rp) = ref_profile {
            let drv = ref_drv.as_deref().unwrap_or(rp.driver_id.as_str());
            let cal_rep = profile.cal_reports.get(&rp.footprint_id);
            if let Some((ppm, lbl)) = lookup_driver_spec_ppm(
                drv,
                &record.function,
                record.programmed_amplitude,
                record.programmed_freq_hz,
                ctx.and_then(|c| c.reference_range_si),
                rp,
                mode_flags,
                cal_rep,
            ) {
                base_ref_ppm = Some(ppm);
                outcome.updated = true;
                labels.push(lbl);
            }
        }
    }

    let range_eff = ctx
        .and_then(|c| c.reference_range_si.or(c.source_range_si))
        .unwrap_or_else(|| record.programmed_amplitude.abs());
    let extra_rss = combine_extra_rss_ppm(
        profile,
        &point_id,
        &record.function,
        record.programmed_amplitude,
        range_eff,
    );
    if let Some(base) = base_ref_ppm {
        let combined = if extra_rss > 0.0 {
            (base * base + extra_rss * extra_rss).sqrt()
        } else {
            base
        };
        record.ref_uncert_ppm = Some(combined);
    }

    if outcome.updated {
        if !labels.is_empty() {
            record.spec_source = Some(labels.join(" | "));
        }
        record.tur = match (record.uut_spec_ppm, record.ref_uncert_ppm) {
            (Some(s), Some(u)) => compute_tur(s, u),
            _ => None,
        };
        if let Some(spec) = record.uut_spec_ppm.filter(|s| *s > 0.0 && s.is_finite()) {
            let pct = (record.error_ppm.abs() / spec) * 100.0;
            record.pct_of_spec = Some(pct);
            record.grade = Some(SpecGrade::from_pct_of_spec(pct));
        }
    }

    outcome
}

/// Recalculates a single [`LinearityPointRecord`] under `profile`, respecting user overrides.
pub fn recalculate_linearity_point(
    record: &mut LinearityPointRecord,
    profile: &EvaluationProfile,
) -> PointRecalcOutcome {
    let mut outcome = PointRecalcOutcome::default();
    let point_id = crate::protocol::point_id_for(
        &record.function,
        &record.range_token,
        record.nominal,
        record.freq_hz,
    );
    let default_flags = CaptureModeFlags::default();
    let ctx = record.capture_context.as_ref();
    let mode_flags = ctx.map(|c| &c.mode_flags).unwrap_or(&default_flags);

    let (src_fp, src_drv, ref_fp, ref_drv) = resolve_source_and_ref_ids(ctx, None, None, None);
    let src_profile = profile.resolve_profile(src_fp.as_ref(), src_drv.as_deref());
    let ref_profile = profile.resolve_profile(ref_fp.as_ref(), ref_drv.as_deref());

    let effective_src_fp = src_fp
        .as_ref()
        .or_else(|| src_profile.map(|p| &p.footprint_id));
    let effective_ref_fp = ref_fp
        .as_ref()
        .or_else(|| ref_profile.map(|p| &p.footprint_id));

    let mut labels = Vec::new();
    if let Some(fp) = effective_src_fp {
        if let Some(ov) = profile.get_user_override(&point_id, fp) {
            record.spec_ppm = Some(ov.value_ppm);
            outcome.source_override_preserved = true;
            outcome.updated = true;
            labels.push(format!("Source Override ({:.3} ppm)", ov.value_ppm));
        } else if let Some(sp) = src_profile {
            let drv = src_drv.as_deref().unwrap_or(sp.driver_id.as_str());
            let cal_rep = profile.cal_reports.get(&sp.footprint_id);
            if let Some((ppm, lbl)) = lookup_driver_spec_ppm(
                drv,
                &record.function,
                record.nominal,
                record.freq_hz,
                ctx.and_then(|c| c.source_range_si),
                sp,
                mode_flags,
                cal_rep,
            ) {
                record.spec_ppm = Some(ppm);
                outcome.updated = true;
                labels.push(lbl);
            }
        }
    }

    let mut base_ref_ppm: Option<f64> = None;
    if let Some(fp) = effective_ref_fp {
        if let Some(ov) = profile.get_user_override(&point_id, fp) {
            base_ref_ppm = Some(ov.value_ppm);
            outcome.reference_override_preserved = true;
            outcome.updated = true;
            labels.push(format!("Ref Override ({:.3} ppm)", ov.value_ppm));
        } else if let Some(rp) = ref_profile {
            let drv = ref_drv.as_deref().unwrap_or(rp.driver_id.as_str());
            let cal_rep = profile.cal_reports.get(&rp.footprint_id);
            if let Some((ppm, lbl)) = lookup_driver_spec_ppm(
                drv,
                &record.function,
                record.nominal,
                record.freq_hz,
                ctx.and_then(|c| c.reference_range_si),
                rp,
                mode_flags,
                cal_rep,
            ) {
                base_ref_ppm = Some(ppm);
                outcome.updated = true;
                labels.push(lbl);
            }
        }
    }

    let range_eff = ctx
        .and_then(|c| c.reference_range_si.or(c.source_range_si))
        .unwrap_or_else(|| record.nominal.abs());
    let extra_rss = combine_extra_rss_ppm(
        profile,
        &point_id,
        &record.function,
        record.nominal,
        range_eff,
    );
    if let Some(base) = base_ref_ppm {
        let combined = if extra_rss > 0.0 {
            (base * base + extra_rss * extra_rss).sqrt()
        } else {
            base
        };
        record.ref_uncert_ppm = Some(combined);
    }

    if outcome.updated {
        if !labels.is_empty() {
            record.spec_source = Some(labels.join(" | "));
        }
        record.tur = match (record.spec_ppm, record.ref_uncert_ppm) {
            (Some(s), Some(u)) => compute_tur(s, u),
            _ => None,
        };
        if let Some(spec) = record.spec_ppm.filter(|s| *s > 0.0 && s.is_finite()) {
            let pct = (record.raw_error_ppm_fs.abs() / spec) * 100.0;
            record.pct_of_spec = Some(pct);
            record.grade = Some(SpecGrade::from_pct_of_spec(pct));
        }
    }

    outcome
}

/// Global live post-capture recalculation pass across Main Verification Results,
/// DUT AC Flatness / WBV sweeps, and Linearity / INL sweeps.
pub fn recalculate_all(
    main_results: &mut [RangePointResult],
    ac_flatness: &mut [AcFlatnessPointRecord],
    linearity: &mut [LinearityPointRecord],
    profile: &EvaluationProfile,
) -> RecalculationSummary {
    let mut summary = RecalculationSummary::default();

    for r in main_results.iter_mut() {
        let out = recalculate_range_point(r, profile);
        if out.updated {
            summary.main_points_updated += 1;
        }
        summary.preserved_user_overrides += usize::from(out.source_override_preserved)
            + usize::from(out.reference_override_preserved);
    }

    for r in ac_flatness.iter_mut() {
        let out = recalculate_ac_flatness_point(r, profile);
        if out.updated {
            summary.ac_flatness_points_updated += 1;
        }
        summary.preserved_user_overrides += usize::from(out.source_override_preserved)
            + usize::from(out.reference_override_preserved);
    }

    for r in linearity.iter_mut() {
        let out = recalculate_linearity_point(r, profile);
        if out.updated {
            summary.linearity_points_updated += 1;
        }
        summary.preserved_user_overrides += usize::from(out.source_override_preserved)
            + usize::from(out.reference_override_preserved);
    }

    summary
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cal_report::{CalReportFormat, CalReportPoint, UncDistribution};
    use crate::protocol::point_id_for;
    use crate::{CalibrationPhase, SampleBurstStats};

    fn make_range_point(
        func: &str,
        range_token: &str,
        nominal: f64,
        freq_hz: f64,
        mean_ppm: f64,
        ctx: CaptureHardwareContext,
    ) -> RangePointResult {
        let reading = nominal * (1.0 + mean_ppm * 1e-6);
        let stats = SampleBurstStats::compute(nominal, vec![reading; 4]);
        RangePointResult {
            index: 0,
            completed_at: Utc::now(),
            phase: CalibrationPhase::PerformanceVerification,
            function: func.to_string(),
            range_token: range_token.to_string(),
            point_label: format!("{nominal} V"),
            nominal_setpoint: Some(nominal),
            nominal,
            unit: "V".to_string(),
            freq_hz,
            spec_ppm: 100.0,
            ref_uncert_ppm: Some(10.0),
            tur: Some(10.0),
            pre_stats: stats,
            post_stats: None,
            applied_adjustment: None,
            pre_grade: SpecGrade::Good,
            post_grade: None,
            pct_of_spec_pre: 1.0,
            pct_of_spec_post: None,
            notes: String::new(),
            spec_source: String::new(),
            skipped_reason: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            env_temp_std_c: None,
            env_rh_std_pct: None,
            env_pressure_std_hpa: None,
            env_sample_count: 0,
            env_temp_samples_c: Vec::new(),
            env_rh_samples_pct: Vec::new(),
            env_pressure_samples_hpa: Vec::new(),
            measured_freq_hz: None,
            annotation: None,
            dmm_range_label: Some("10 V".to_string()),
            run_id: Some("run-phase2".to_string()),
            attempt: Some(1),
            capture_stage: None,
            units_basis: None,
            readback_source: None,
            instrument_roles: None,
            post_run_id: None,
            post_attempt: None,
            superseded_post: Vec::new(),
            env_age_secs: None,
            point_id: point_id_for(func, range_token, nominal, freq_hz),
            readback_at: None,
            failed_attempts: Vec::new(),
            capture_context: Some(ctx),
            disciplined_audit: None,
            zero_null_offset: None,
        }
    }

    fn make_ac_flatness_point(ctx: CaptureHardwareContext) -> AcFlatnessPointRecord {
        AcFlatnessPointRecord {
            point_index: 0,
            amp_index: 0,
            freq_index: 0,
            completed_at: Utc::now(),
            function: "ACV".to_string(),
            range_token: "R10V".to_string(),
            programmed_amplitude: 10.0,
            unit: "V".to_string(),
            programmed_freq_hz: 1000.0,
            measured_freq_hz: Some(1000.0),
            measured_mean: 10.0005,
            measured_median: 10.0005,
            abs_error: 0.0005,
            error_ppm: 50.0,
            error_pct: 0.005,
            error_db: 0.00043,
            flatness_vs_ref_ppm: Some(0.0),
            stdev_ppm: 0.5,
            ref_uncert_ppm: None,
            uut_spec_ppm: None,
            pct_of_spec: None,
            tur: None,
            grade: None,
            spec_source: None,
            kept_samples: 10,
            discarded_samples: 2,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            raw_readings: vec![10.0005; 10],
            discarded_readings: Vec::new(),
            is_reference_point: true,
            annotation: None,
            capture_context: Some(ctx),
        }
    }

    fn make_linearity_point(ctx: CaptureHardwareContext) -> LinearityPointRecord {
        LinearityPointRecord {
            step_index: 0,
            sweep_order_index: 0,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "R10V".to_string(),
            pct_full_scale: 100.0,
            nominal: 10.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: 10.00004,
            measured_median: 10.00004,
            raw_error_ppm_fs: 4.0,
            inl_residual_ppm_fs: 0.2,
            stdev_ppm_fs: 0.1,
            kept_samples: 10,
            discarded_samples: 2,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            aux_readings: Vec::new(),
            raw_readings: vec![10.00004; 10],
            discarded_readings: Vec::new(),
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: Some(ctx),
        }
    }

    #[test]
    fn live_recalculate_all_propagates_per_footprint_intervals_and_preserves_overrides() {
        let fp_src = FootprintId::new("FP_CAL_4808_A").unwrap();
        let fp_ref = FootprintId::new("FP_DMM_1281_A").unwrap();
        let ctx = CaptureHardwareContext {
            source_footprint_id: Some(fp_src.clone()),
            reference_footprint_id: Some(fp_ref.clone()),
            source_driver_id: Some("datron_4808".to_string()),
            reference_driver_id: Some("datron_1281".to_string()),
            source_range_si: Some(10.0),
            source_range_token: Some("R10V".to_string()),
            reference_range_si: Some(10.0),
            reference_range_token: Some("10 V".to_string()),
            ..CaptureHardwareContext::default()
        };

        let mut main_pts = vec![
            make_range_point("DCV", "R10V", 10.0, 0.0, 3.0, ctx.clone()),
            make_range_point("DCV", "R10V", 5.0, 0.0, 2.0, ctx.clone()),
        ];
        let mut flat_pts = vec![make_ac_flatness_point(ctx.clone())];
        let mut lin_pts = vec![make_linearity_point(ctx.clone())];

        // Pass 1: 1-Year source, 1-Year reference
        let mut profile = EvaluationProfile::new("1y/1y");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src.clone(),
            "datron_4808",
            CalInterval::Year1,
        ));
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_ref.clone(),
            "datron_1281",
            CalInterval::Year1,
        ));

        // Add an explicit user override on point 1's reference footprint
        let pt1_id = main_pts[1].effective_point_id();
        profile.set_user_override(
            &pt1_id,
            &fp_ref,
            UserPointOverride::with_note(1.25, "Custom ref"),
        );

        let sum1 = recalculate_all(&mut main_pts, &mut flat_pts, &mut lin_pts, &profile);
        assert_eq!(sum1.main_points_updated, 2);
        assert_eq!(sum1.ac_flatness_points_updated, 1);
        assert_eq!(sum1.linearity_points_updated, 1);
        assert_eq!(sum1.preserved_user_overrides, 1);

        let ref_1y = main_pts[0].ref_uncert_ppm.expect("1y 1281 ref uncert");
        let src_1y = main_pts[0].spec_ppm;
        assert!((main_pts[1].ref_uncert_ppm.unwrap() - 1.25).abs() < 1e-9);
        assert!(flat_pts[0].uut_spec_ppm.unwrap() > 0.0);
        assert!(flat_pts[0].ref_uncert_ppm.unwrap() > 0.0);
        assert!(flat_pts[0].tur.is_some());
        assert!(lin_pts[0].spec_ppm.unwrap() > 0.0);
        assert!(lin_pts[0].ref_uncert_ppm.unwrap() > 0.0);
        assert!(lin_pts[0].grade.is_some());

        // Pass 2: Switch ONLY the reference DMM to 24h while keeping source at 1y
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_ref.clone(),
            "datron_1281",
            CalInterval::Hours24,
        ));
        let sum2 = recalculate_all(&mut main_pts, &mut flat_pts, &mut lin_pts, &profile);
        assert_eq!(sum2.preserved_user_overrides, 1);

        let ref_24h = main_pts[0].ref_uncert_ppm.expect("24h 1281 ref uncert");
        assert!(
            ref_24h < ref_1y,
            "24h Datron 1281 uncertainty ({ref_24h}) must be tighter than 1y ({ref_1y})"
        );
        assert!(
            (main_pts[0].spec_ppm - src_1y).abs() < 1e-9,
            "Source 4808 1y spec must remain unchanged when only reference interval changes"
        );
        // User override on point 1 reference must STILL be preserved!
        assert!((main_pts[1].ref_uncert_ppm.unwrap() - 1.25).abs() < 1e-9);
        assert!(lin_pts[0].ref_uncert_ppm.unwrap() < ref_1y);
    }

    #[test]
    fn as_calibrated_digital_cal_report_drives_live_recalculation() {
        let fp_src = FootprintId::new("FP_CAL_5720_A").unwrap();
        let fp_ref = FootprintId::new("FP_DMM_3458_A").unwrap();
        let ctx = CaptureHardwareContext {
            source_footprint_id: Some(fp_src.clone()),
            reference_footprint_id: Some(fp_ref.clone()),
            source_driver_id: Some("fluke_5720a".to_string()),
            reference_driver_id: Some("hp_3458a".to_string()),
            source_range_si: Some(10.0),
            reference_range_si: Some(10.0),
            ..CaptureHardwareContext::default()
        };

        let mut pt = make_range_point("DCV", "R10V", 10.0, 0.0, 1.5, ctx);
        let report = DigitalCalReport {
            cert_id: "CERT-2026-0099".to_string(),
            footprint_id: Some(fp_ref.as_str().to_string()),
            issuer: "Standards Lab".to_string(),
            cal_date: "2026-12-01".to_string(),
            due_date: Some("2027-12-01".to_string()),
            pdf_path: None,
            pdf_sha256: None,
            ambient_temp_c: Some(23.0),
            ambient_temp_tol_c: Some(0.5),
            ambient_rh_pct: Some(45.0),
            ambient_rh_tol_pct: Some(5.0),
            source_format: CalReportFormat::NativeJson,
            points: vec![CalReportPoint {
                function: MeasureFunction::Dcv,
                range_label: Some("10 V".to_string()),
                nominal_si: 10.0,
                freq_hz: 0.0,
                measured_si: 10.000002,
                expanded_unc_si: 0.000008, // 0.8 ppm at 10 V
                coverage_factor_k: 2.0,
                coverage_prob: 0.9545,
                distribution: UncDistribution::Normal,
                dof: None,
                reference_id: Some("FP_732B_01".to_string()),
            }],
        };

        let mut profile = EvaluationProfile::new("Cert Eval");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src.clone(),
            "fluke_5720a",
            CalInterval::Days90,
        ));
        profile.set_footprint_profile(FootprintSpecProfile::as_calibrated(
            fp_ref.clone(),
            "hp_3458a",
        ));
        profile.attach_cal_report(fp_ref, report);

        let out = recalculate_range_point(&mut pt, &profile);
        assert!(out.updated);
        assert!((pt.ref_uncert_ppm.unwrap() - 0.8).abs() < 1e-6);
        assert!(pt.spec_source.contains("CERT-2026-0099"));
        let expected_tur = pt.spec_ppm / 0.8;
        assert!((pt.tur.unwrap() - expected_tur).abs() < 1e-6);
        assert!(pt.tur.unwrap() > 3.0);
    }

    #[test]
    fn legacy_record_without_capture_context_recalculates_from_roles_and_rss_contributors() {
        let mut pt = make_range_point(
            "DCI",
            "R100MA",
            0.1,
            0.0,
            5.0,
            CaptureHardwareContext::default(),
        );
        pt.capture_context = None;
        pt.instrument_roles = Some(crate::protocol::InstrumentRoles {
            source: Some("Fluke 5720A".to_string()),
            reference_meter: Some("HP 3458A".to_string()),
            ac_transfer_standard: None,
            environment_sensor: None,
        });
        pt.readback_source = Some(ReadbackSource::Hp3458A);

        let fp_src = FootprintId::new("FP_5720A_LEGACY").unwrap();
        let fp_ref = FootprintId::new("FP_3458A_LEGACY").unwrap();
        let mut profile = EvaluationProfile::new("Legacy + Shunt");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src,
            "fluke_5720a",
            CalInterval::Year1,
        ));
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_ref,
            "hp_3458a",
            CalInterval::Year1,
        ));
        profile.shunt_uncert_ppm = Some(10.0);

        let out = recalculate_range_point(&mut pt, &profile);
        assert!(out.updated);
        let ref_with_shunt = pt.ref_uncert_ppm.expect("3458A + shunt");

        profile.shunt_uncert_ppm = None;
        recalculate_range_point(&mut pt, &profile);
        let ref_no_shunt = pt.ref_uncert_ppm.expect("3458A alone");
        let expected_rss = (ref_no_shunt * ref_no_shunt + 100.0).sqrt();
        assert!((ref_with_shunt - expected_rss).abs() < 1e-6);
    }

    #[test]
    fn fluke_5450a_live_spec_recalculates_across_24h_90d_1y_and_recovers_from_custom() {
        let fp_src = FootprintId::new("FP_CAL_5450A_A").unwrap();
        let fp_ref = FootprintId::new("FP_DMM_3458_A").unwrap();
        let ctx = CaptureHardwareContext {
            source_footprint_id: Some(fp_src.clone()),
            reference_footprint_id: Some(fp_ref.clone()),
            source_driver_id: Some("fluke_5450a".to_string()),
            reference_driver_id: Some("hp_3458a".to_string()),
            source_range_si: Some(100.0),
            reference_range_si: Some(100.0),
            ..CaptureHardwareContext::default()
        };
        let mut pt_4w = make_range_point("OHM", "100OHM", 100.0, 0.0, 2.0, ctx.clone());
        let mut pt_2w = make_range_point("OHM2W", "100OHM", 100.0, 0.0, 2.0, ctx);

        let mut profile = EvaluationProfile::new("5450A Live Eval");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_ref.clone(),
            "hp_3458a",
            CalInterval::Year1,
        ));

        // 24h -> 90d -> 1y must produce strictly increasing OEM specs
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src.clone(),
            "fluke_5450a",
            CalInterval::Hours24,
        ));
        assert!(recalculate_range_point(&mut pt_4w, &profile).updated);
        let spec_24h = pt_4w.spec_ppm;
        assert!(recalculate_range_point(&mut pt_2w, &profile).updated);
        assert!(
            pt_2w.spec_ppm > spec_24h,
            "2W spec at 100 Ω ({}) must exceed 4W spec ({spec_24h})",
            pt_2w.spec_ppm
        );

        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src.clone(),
            "fluke_5450a",
            CalInterval::Days90,
        ));
        assert!(recalculate_range_point(&mut pt_4w, &profile).updated);
        let spec_90d = pt_4w.spec_ppm;

        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src.clone(),
            "fluke_5450a",
            CalInterval::Year1,
        ));
        assert!(recalculate_range_point(&mut pt_4w, &profile).updated);
        let spec_1y = pt_4w.spec_ppm;

        assert!(
            spec_24h < spec_90d && spec_90d < spec_1y,
            "5450A 100 Ω specs must satisfy 24h ({spec_24h}) < 90d ({spec_90d}) < 1y ({spec_1y})"
        );

        // Switching to CustomFixedPpm and back to PublishedInterval(Year1) must recover exact 1y spec
        let mut custom =
            FootprintSpecProfile::published(fp_src.clone(), "fluke_5450a", CalInterval::Year1);
        custom.selection = FootprintSpecSelection::CustomFixedPpm(50.0);
        profile.set_footprint_profile(custom);
        assert!(recalculate_range_point(&mut pt_4w, &profile).updated);
        assert!((pt_4w.spec_ppm - 50.0).abs() < 1e-9);

        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src,
            "fluke_5450a",
            CalInterval::Year1,
        ));
        assert!(recalculate_range_point(&mut pt_4w, &profile).updated);
        assert!(
            (pt_4w.spec_ppm - spec_1y).abs() < 1e-9,
            "Switching back from CustomFixedPpm to 1y must restore OEM 1y spec ({spec_1y}), got {}",
            pt_4w.spec_ppm
        );
    }

    #[test]
    fn every_registered_ial_calibrator_and_dmm_resolves_in_live_eval() {
        use pandora_instruments::ial::{
            DriverFunction, DriverRegistry, InstrumentDriver, InstrumentFamily,
        };
        let reg = DriverRegistry::with_builtin_drivers();
        let flags = CaptureModeFlags::default();

        for drv in reg.all() {
            let meta = drv.metadata();
            if !matches!(
                meta.family,
                InstrumentFamily::Calibrator
                    | InstrumentFamily::Multimeter
                    | InstrumentFamily::Voltmeter
            ) {
                continue;
            }
            if meta.spec_intervals.is_empty()
                || meta
                    .supported_functions
                    .contains(&DriverFunction::Temperature)
            {
                continue;
            }
            let fp = FootprintId::new("FP_TEST_AUTO").unwrap();
            let profile = FootprintSpecProfile::published(fp, &meta.driver_id, CalInterval::Year1);

            let (func, nom, freq, rng) = if meta.driver_id.contains("5790") {
                ("ACV", 10.0, 1000.0, None)
            } else if meta.supported_functions.contains(&DriverFunction::DcVolts) {
                ("DCV", 10.0, 0.0, None)
            } else if meta.supported_functions.contains(&DriverFunction::AcVolts) {
                ("ACV", 10.0, 1000.0, None)
            } else if meta
                .supported_functions
                .contains(&DriverFunction::Resistance4W)
            {
                ("OHM", 100.0, 0.0, None)
            } else {
                continue;
            };

            let res = lookup_driver_spec_ppm(
                &meta.driver_id,
                func,
                nom,
                freq,
                rng,
                &profile,
                &flags,
                None,
            );
            assert!(
                res.is_some(),
                "IAL driver `{}` ({} {}) failed to resolve in lookup_driver_spec_ppm for {} @ {}",
                meta.driver_id,
                meta.manufacturer,
                meta.model,
                func,
                nom
            );
        }
    }

    #[test]
    fn fluke_5450a_short_zero_point_hp3458a_ref_uncertainty_is_50uohm_not_inflated() {
        let fp_src = FootprintId::new("FP_5450A").unwrap();
        let fp_ref = FootprintId::new("FP_3458A").unwrap();
        let ctx = CaptureHardwareContext {
            source_footprint_id: Some(fp_src.clone()),
            source_driver_id: Some("fluke_5450a".to_string()),
            source_range_si: Some(10.0),
            reference_footprint_id: Some(fp_ref.clone()),
            reference_driver_id: Some("hp_3458a".to_string()),
            reference_range_si: Some(10.0),
            ..CaptureHardwareContext::default()
        };
        let mut rec = make_range_point("OHM", "SHORT", 0.0, 0.0, 0.0, ctx);
        rec.nominal_setpoint = Some(0.0);
        rec.nominal = 0.000035; // 35 uOhm characterized 5450A SHORT residual
        rec.unit = "OHM".to_string();
        rec.spec_ppm = 10.0; // 100 uOhm / 10 Ohm = 10 ppm FS
        rec.pre_stats = crate::SampleBurstStats::compute_zero_point_with_discard(
            0.000035,
            10.0,
            vec![0.000034, 0.000035, 0.000036, 0.000035],
            0,
            Some(5.0),
        );

        let mut profile = EvaluationProfile::new("5450A SHORT Zero");
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_src,
            "fluke_5450a",
            CalInterval::Year1,
        ));
        profile.set_footprint_profile(FootprintSpecProfile::published(
            fp_ref,
            "hp_3458a",
            CalInterval::Year1,
        ));

        let out = recalculate_range_point(&mut rec, &profile);
        assert!(out.updated);
        // 3458A 10 Ohm 4W 1y range floor = 5.0 ppm of 10 Ohm = 50 uOhm
        assert!((rec.ref_uncert_ppm.unwrap() - 5.0).abs() < 1e-9);
        let dmm_unc_txt = rec.format_dmm_unc_with_unit(&rec.pre_stats, false);
        assert!(
            dmm_unc_txt.contains("50.") && dmm_unc_txt.contains("µΩ"),
            "expected ~±50 µΩ, got {dmm_unc_txt}"
        );
    }
}
