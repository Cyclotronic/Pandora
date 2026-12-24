//! External Precision Low-Voltage Divider abstraction (Keithley Model 262 & Custom/DIY)
//! for Extended Calibration Mode below `100 mV`, including thermal EMF polarity reversal,
//! zero-point nulling accounting, RSS uncertainty propagation, and built-in bench
//! characterization helpers.
//!
//! Public technical reference: https://xdevs.com/fix/kei262/

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

/// Threshold below which Extended Calibration Mode recommends an external precision divider (`100 mV`).
pub const EXTENDED_DIVIDER_THRESHOLD_V: f64 = 0.100;

#[derive(Debug, Error)]
pub enum DividerError {
    #[error("Divider ratio must be >= 1.0 and finite (got {0})")]
    InvalidRatio(f64),
    #[error("Divider tap index {index} out of bounds (available taps: {available})")]
    InvalidTapIndex { index: usize, available: usize },
    #[error(
        "Required calibrator voltage {required_v:.6} V exceeds divider tap `{tap_label}` ceiling (±{max_v:.3} V)"
    )]
    ExceedsDividerCeiling {
        required_v: f64,
        max_v: f64,
        tap_label: String,
    },
    #[error(
        "Required calibrator voltage {required_v:.6} V exceeds calibrator maximum output (±{calibrator_max_v:.3} V)"
    )]
    ExceedsCalibratorCeiling {
        required_v: f64,
        calibrator_max_v: f64,
    },
    #[error("Invalid characterization measurement: {0}")]
    InvalidCharacterization(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("Serialization error: {0}")]
    Serde(#[from] serde_json::Error),
}

/// Asset identification, environmental conditions, and operator notes for an external precision divider.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DividerMetadata {
    pub make: String,
    pub model: String,
    pub serial_number: String,
    /// Ambient temperature in °C recorded during characterization or measurement.
    pub ambient_temp_c: Option<f64>,
    /// Ambient relative humidity in %RH.
    pub ambient_rh_pct: Option<f64>,
    /// Ambient barometric pressure in hPa.
    pub ambient_pressure_hpa: Option<f64>,
    pub last_characterized_utc: Option<DateTime<Utc>>,
    pub notes: String,
}

impl Default for DividerMetadata {
    fn default() -> Self {
        Self {
            make: "Keithley".to_string(),
            model: "262".to_string(),
            serial_number: String::new(),
            ambient_temp_c: Some(23.0),
            ambient_rh_pct: Some(45.0),
            ambient_pressure_hpa: Some(1013.25),
            last_characterized_utc: None,
            notes: "Reference: https://xdevs.com/fix/kei262/".to_string(),
        }
    }
}

/// One selectable attenuation tap on a precision low-voltage divider (e.g., `÷10`, `÷100`, `÷1000`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DividerTap {
    pub label: String,
    /// Nominal division ratio `K_nom = V_in / V_out` (e.g. `10.0`, `100.0`, `1000.0`).
    pub nominal_ratio: f64,
    /// Characterized actual division ratio `K_actual = V_in / V_out` used for `V_true = V_cal / K_actual`.
    pub actual_ratio: f64,
    /// Expanded (`k = 2`) ratio uncertainty in ppm.
    pub ratio_uncertainty_ppm: f64,
    /// Maximum safe input voltage applied to the divider input terminals (`V` peak/DC).
    pub max_input_v: f64,
    /// Nominal output impedance in Ohms (for loading error awareness).
    pub output_impedance_ohms: f64,
}

impl DividerTap {
    /// Relative deviation of `actual_ratio` from `nominal_ratio` in ppm.
    pub fn ratio_error_ppm(&self) -> f64 {
        if self.nominal_ratio.abs() > 0.0 {
            ((self.actual_ratio - self.nominal_ratio) / self.nominal_ratio) * 1e6
        } else {
            0.0
        }
    }
}

/// Complete reusable profile for a Keithley Model 262 or Custom / DIY precision voltage divider.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PrecisionDividerProfile {
    pub enabled: bool,
    pub is_custom_diy: bool,
    pub metadata: DividerMetadata,
    pub taps: Vec<DividerTap>,
    pub selected_tap_index: usize,
    /// When `true`, extended-mode calibration acquires both `+V` and `-V` polarities to cancel thermal EMF.
    pub polarity_reversal_enabled: bool,
    /// When `true`, prompts/executes zero-point nulling on the nanovoltmeter before sub-100 mV measurements.
    pub zero_nulling_enabled: bool,
}

impl Default for PrecisionDividerProfile {
    fn default() -> Self {
        Self::keithley_262_preset()
    }
}

impl PrecisionDividerProfile {
    /// Built-in **Keithley Model 262** precision decade divider preset (`÷10` through `÷100000`).
    ///
    /// Reference: https://xdevs.com/fix/kei262/
    pub fn keithley_262_preset() -> Self {
        Self {
            enabled: false,
            is_custom_diy: false,
            metadata: DividerMetadata::default(),
            taps: vec![
                DividerTap {
                    label: "÷10 (0.1 V/V)".to_string(),
                    nominal_ratio: 10.0,
                    actual_ratio: 10.0,
                    ratio_uncertainty_ppm: 10.0,
                    max_input_v: 10.0,
                    output_impedance_ohms: 10.0,
                },
                DividerTap {
                    label: "÷100 (0.01 V/V)".to_string(),
                    nominal_ratio: 100.0,
                    actual_ratio: 100.0,
                    ratio_uncertainty_ppm: 15.0,
                    max_input_v: 10.0,
                    output_impedance_ohms: 10.0,
                },
                DividerTap {
                    label: "÷1000 (1 mV/V)".to_string(),
                    nominal_ratio: 1000.0,
                    actual_ratio: 1000.0,
                    ratio_uncertainty_ppm: 25.0,
                    max_input_v: 10.0,
                    output_impedance_ohms: 10.0,
                },
                DividerTap {
                    label: "÷10000 (100 µV/V)".to_string(),
                    nominal_ratio: 10_000.0,
                    actual_ratio: 10_000.0,
                    ratio_uncertainty_ppm: 50.0,
                    max_input_v: 10.0,
                    output_impedance_ohms: 10.0,
                },
                DividerTap {
                    label: "÷100000 (10 µV/V)".to_string(),
                    nominal_ratio: 100_000.0,
                    actual_ratio: 100_000.0,
                    ratio_uncertainty_ppm: 100.0,
                    max_input_v: 10.0,
                    output_impedance_ohms: 10.0,
                },
            ],
            selected_tap_index: 1, // ÷100 default (10 V -> 100 mV, 1 V -> 10 mV)
            polarity_reversal_enabled: true,
            zero_nulling_enabled: true,
        }
    }

    /// Creates a **Custom / DIY Precision Divider** profile with a single configurable tap.
    pub fn custom_diy_preset(
        make: impl Into<String>,
        model: impl Into<String>,
        nominal_ratio: f64,
        actual_ratio: f64,
        ratio_uncertainty_ppm: f64,
        max_input_v: f64,
    ) -> Self {
        let nom = nominal_ratio.max(1.0);
        let act = if actual_ratio.is_finite() && actual_ratio >= 1.0 {
            actual_ratio
        } else {
            nom
        };
        Self {
            enabled: false,
            is_custom_diy: true,
            metadata: DividerMetadata {
                make: make.into(),
                model: model.into(),
                serial_number: String::new(),
                ambient_temp_c: Some(23.0),
                ambient_rh_pct: Some(45.0),
                ambient_pressure_hpa: Some(1013.25),
                last_characterized_utc: None,
                notes: "Custom / DIY low-thermal precision divider".to_string(),
            },
            taps: vec![DividerTap {
                label: format!("÷{nom:.0} (DIY)"),
                nominal_ratio: nom,
                actual_ratio: act,
                ratio_uncertainty_ppm: ratio_uncertainty_ppm.max(0.0),
                max_input_v: max_input_v.max(1.0),
                output_impedance_ohms: 10.0,
            }],
            selected_tap_index: 0,
            polarity_reversal_enabled: true,
            zero_nulling_enabled: true,
        }
    }

    /// Returns the currently selected tap, if valid.
    pub fn active_tap(&self) -> Result<&DividerTap, DividerError> {
        self.taps
            .get(self.selected_tap_index)
            .ok_or(DividerError::InvalidTapIndex {
                index: self.selected_tap_index,
                available: self.taps.len(),
            })
    }

    /// Persists the divider profile (including metadata and characterized tap ratios) to JSON.
    pub fn save_to_file(&self, path: &Path) -> Result<(), DividerError> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }

    /// Loads a saved divider profile from JSON.
    pub fn load_from_file(path: &Path) -> Result<Self, DividerError> {
        let raw = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&raw)?)
    }
}

/// Safe calibrator programming plan for a divided low-voltage test point.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct DividerSourcePlan {
    /// Target voltage at the divider output / DUT input (`V`).
    pub target_output_v: f64,
    /// Calibrator output voltage to program (`V_cal = V_target * K_actual`).
    pub calibrator_output_v: f64,
    /// Characterized divider ratio applied (`K_actual`).
    pub actual_ratio: f64,
    /// Always `true` — calibrator MUST be placed in `STBY` before changing manual divider taps.
    pub requires_standby_before_tap_change: bool,
}

/// Computes the required calibrator voltage `V_cal = V_target * K_actual` for a divided
/// low-voltage test point, strictly enforcing both the divider tap's `max_input_v` ceiling
/// and the calibrator's maximum output voltage.
pub fn compute_calibrator_source_voltage(
    target_output_v: f64,
    tap: &DividerTap,
    calibrator_max_v: f64,
) -> Result<DividerSourcePlan, DividerError> {
    if !tap.actual_ratio.is_finite() || tap.actual_ratio < 1.0 {
        return Err(DividerError::InvalidRatio(tap.actual_ratio));
    }
    let required_v = target_output_v * tap.actual_ratio;
    if required_v.abs() > tap.max_input_v + 1e-12 {
        return Err(DividerError::ExceedsDividerCeiling {
            required_v,
            max_v: tap.max_input_v,
            tap_label: tap.label.clone(),
        });
    }
    if required_v.abs() > calibrator_max_v + 1e-12 {
        return Err(DividerError::ExceedsCalibratorCeiling {
            required_v,
            calibrator_max_v,
        });
    }
    Ok(DividerSourcePlan {
        target_output_v,
        calibrator_output_v: required_v,
        actual_ratio: tap.actual_ratio,
        requires_standby_before_tap_change: true,
    })
}

/// Computes the true voltage delivered at the divider output (`V_true = V_cal / K_actual`).
pub fn compute_true_divided_voltage(
    calibrator_output_v: f64,
    tap: &DividerTap,
) -> Result<f64, DividerError> {
    if !tap.actual_ratio.is_finite() || tap.actual_ratio < 1.0 {
        return Err(DividerError::InvalidRatio(tap.actual_ratio));
    }
    Ok(calibrator_output_v / tap.actual_ratio)
}

/// Result of polarity-reversed (`+V` and `-V`) thermal EMF cancellation.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ThermalReversalResult {
    /// `(+V - (-V)) / 2` — true signal with constant thermal EMF cancelled.
    pub corrected_v: f64,
    /// `(+V + (-V)) / 2` — estimated constant thermal EMF offset in the measurement loop.
    pub thermal_emf_offset_v: f64,
    /// `|+V| - |-V|` — raw polarity asymmetry diagnostic.
    pub polarity_asymmetry_v: f64,
}

/// Cancels constant thermal EMF from a positive-polarity (`v_pos`) and negative-polarity (`v_neg`)
/// reading pair: `V_corr = (v_pos - v_neg) / 2`, `V_emf = (v_pos + v_neg) / 2`.
pub fn compute_thermal_emf_reversed(v_pos: f64, v_neg: f64) -> ThermalReversalResult {
    ThermalReversalResult {
        corrected_v: (v_pos - v_neg) * 0.5,
        thermal_emf_offset_v: (v_pos + v_neg) * 0.5,
        polarity_asymmetry_v: v_pos.abs() - v_neg.abs(),
    }
}

/// RSS-combines calibrator/source uncertainty, divider tap ratio uncertainty, and reference
/// meter uncertainty (all in ppm, same coverage factor `k=2`).
pub fn propagate_divider_uncertainty_ppm(
    source_unc_ppm: f64,
    tap: &DividerTap,
    meter_unc_ppm: f64,
) -> f64 {
    let s = source_unc_ppm.max(0.0);
    let d = tap.ratio_uncertainty_ppm.max(0.0);
    let m = meter_unc_ppm.max(0.0);
    (s * s + d * d + m * m).sqrt()
}

/// Input measurements for characterizing a precision divider tap on the bench
/// (supports both polarity reversal and zero-point nulling).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct DividerCharacterizationInput {
    /// Reference input voltage measured at `+V` polarity (`V`).
    pub v_in_pos: f64,
    /// Reference input voltage measured at `-V` polarity (`V`).
    pub v_in_neg: f64,
    /// Divided output voltage measured at `+V` polarity (`V`).
    pub v_out_pos: f64,
    /// Divided output voltage measured at `-V` polarity (`V`).
    pub v_out_neg: f64,
    /// Expanded (`k=2`) uncertainty of the input voltage measurement in ppm.
    pub v_in_unc_ppm: f64,
    /// Expanded (`k=2`) uncertainty of the divided output voltage measurement in ppm.
    pub v_out_unc_ppm: f64,
}

/// Computed characterization outcome for a single divider tap.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct DividerCharacterizationResult {
    pub v_in_corrected_v: f64,
    pub v_out_corrected_v: f64,
    pub input_thermal_emf_v: f64,
    pub output_thermal_emf_v: f64,
    pub characterized_ratio: f64,
    pub ratio_error_vs_nominal_ppm: f64,
    pub combined_ratio_uncertainty_ppm: f64,
}

/// Characterizes a divider tap using polarity-reversed input & output measurements,
/// updates the tap's `actual_ratio` and `ratio_uncertainty_ppm` on `profile`, and records
/// the characterization UTC timestamp.
pub fn characterize_divider_tap(
    profile: &mut PrecisionDividerProfile,
    tap_index: usize,
    input: &DividerCharacterizationInput,
) -> Result<DividerCharacterizationResult, DividerError> {
    let available = profile.taps.len();
    let tap = profile
        .taps
        .get_mut(tap_index)
        .ok_or(DividerError::InvalidTapIndex {
            index: tap_index,
            available,
        })?;

    let in_rev = compute_thermal_emf_reversed(input.v_in_pos, input.v_in_neg);
    let out_rev = compute_thermal_emf_reversed(input.v_out_pos, input.v_out_neg);

    if !in_rev.corrected_v.is_finite()
        || !out_rev.corrected_v.is_finite()
        || out_rev.corrected_v.abs() < 1e-12
    {
        return Err(DividerError::InvalidCharacterization(
            "Divided output voltage magnitude is zero or non-finite".into(),
        ));
    }

    let ratio = (in_rev.corrected_v / out_rev.corrected_v).abs();
    if !ratio.is_finite() || ratio < 1.0 {
        return Err(DividerError::InvalidRatio(ratio));
    }

    let combined_unc_ppm =
        (input.v_in_unc_ppm.max(0.0).powi(2) + input.v_out_unc_ppm.max(0.0).powi(2)).sqrt();

    tap.actual_ratio = ratio;
    tap.ratio_uncertainty_ppm = combined_unc_ppm;
    let err_ppm = tap.ratio_error_ppm();
    profile.metadata.last_characterized_utc = Some(Utc::now());

    Ok(DividerCharacterizationResult {
        v_in_corrected_v: in_rev.corrected_v,
        v_out_corrected_v: out_rev.corrected_v,
        input_thermal_emf_v: in_rev.thermal_emf_offset_v,
        output_thermal_emf_v: out_rev.thermal_emf_offset_v,
        characterized_ratio: ratio,
        ratio_error_vs_nominal_ppm: err_ppm,
        combined_ratio_uncertainty_ppm: combined_unc_ppm,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keithley_262_preset_enforces_voltage_ceilings_and_computes_true_voltage() {
        let profile = PrecisionDividerProfile::keithley_262_preset();
        let tap_100 = &profile.taps[1]; // ÷100, max 10 V
        assert_eq!(tap_100.nominal_ratio, 100.0);

        // Target 50 mV through ÷100 requires 5.0 V from calibrator (within 10 V ceiling)
        let plan = compute_calibrator_source_voltage(0.050, tap_100, 1000.0).unwrap();
        assert!((plan.calibrator_output_v - 5.0).abs() < 1e-12);
        assert!(plan.requires_standby_before_tap_change);

        let v_true = compute_true_divided_voltage(plan.calibrator_output_v, tap_100).unwrap();
        assert!((v_true - 0.050).abs() < 1e-12);

        // Target 200 mV through ÷100 would require 20 V -> exceeds 10 V Keithley 262 ceiling!
        assert!(matches!(
            compute_calibrator_source_voltage(0.200, tap_100, 1000.0),
            Err(DividerError::ExceedsDividerCeiling { .. })
        ));
    }

    #[test]
    fn thermal_emf_reversal_cancels_offset_and_characterizes_divider_tap() {
        let mut profile = PrecisionDividerProfile::keithley_262_preset();
        // True ratio = 100.0012 (+12 ppm), with +0.8 uV thermal EMF on output
        let v_in_true = 10.0;
        let v_out_true = v_in_true / 100.0012;
        let emf_out = 0.8e-6;
        let res = characterize_divider_tap(
            &mut profile,
            1,
            &DividerCharacterizationInput {
                v_in_pos: v_in_true + 2e-6,
                v_in_neg: -v_in_true + 2e-6,
                v_out_pos: v_out_true + emf_out,
                v_out_neg: -v_out_true + emf_out,
                v_in_unc_ppm: 1.5,
                v_out_unc_ppm: 4.0,
            },
        )
        .unwrap();

        assert!((res.characterized_ratio - 100.0012).abs() < 1e-9);
        assert!((res.ratio_error_vs_nominal_ppm - 12.0).abs() < 1e-3);
        assert!((res.output_thermal_emf_v - emf_out).abs() < 1e-12);
        assert!((res.combined_ratio_uncertainty_ppm - (1.5_f64.hypot(4.0))).abs() < 1e-9);
        assert!(profile.metadata.last_characterized_utc.is_some());

        // RSS propagation into extended mode uncertainty
        let rss = propagate_divider_uncertainty_ppm(5.0, &profile.taps[1], 10.0);
        let expected =
            (5.0_f64.powi(2) + res.combined_ratio_uncertainty_ppm.powi(2) + 10.0_f64.powi(2))
                .sqrt();
        assert!((rss - expected).abs() < 1e-9);
    }

    #[test]
    fn divider_profile_json_roundtrip() {
        let mut p = PrecisionDividerProfile::custom_diy_preset(
            "CycloLab", "DIY-100X", 100.0, 100.0005, 8.5, 20.0,
        );
        p.metadata.serial_number = "DIV-001".to_string();
        let dir = std::env::temp_dir();
        let path = dir.join("pandora_test_divider_profile.json");
        p.save_to_file(&path).unwrap();
        let loaded = PrecisionDividerProfile::load_from_file(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(p, loaded);
    }
}
