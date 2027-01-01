//! Keithley Model 182 / 182-M range tables, DDC configuration enums,
//! input protection ceilings, and BIPM/GUM adjustment step catalogs.

use super::Keithley182Error;
use serde::{Deserialize, Serialize};

/// DC Voltage ranges in Volts (`3 mV`, `30 mV`, `300 mV`, `3 V`, `30 V`).
pub const KEITHLEY182_DCV_RANGES_V: [f64; 5] = [3e-3, 30e-3, 300e-3, 3.0, 30.0];

/// Maximum continuous HI-LO input voltage ceiling on all ranges (`±40 V` peak).
pub const KEITHLEY182_MAX_INPUT_V: f64 = 40.0;

/// Numeric overload sentinel threshold (`±9.9E37`).
pub const KEITHLEY182_OVERLOAD_THRESHOLD: f64 = 9.0e37;

/// Maximum front-panel VFD text length (`A1,'<msg>'X`, 16 characters).
pub const KEITHLEY182_MAX_DISPLAY_CHARS: usize = 16;

/// Display/ADC resolution mode (`B0` = 5½ digits, `B1` = 6½ digits).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley182Resolution {
    Digits5_5,
    #[default]
    Digits6_5,
}

impl Keithley182Resolution {
    pub const ALL: [Self; 2] = [Self::Digits5_5, Self::Digits6_5];

    pub const fn ddc_token(self) -> &'static str {
        match self {
            Self::Digits5_5 => "B0",
            Self::Digits6_5 => "B1",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Digits5_5 => "5½ Digits (B0)",
            Self::Digits6_5 => "6½ Digits (B1)",
        }
    }
}

/// ADC integration rate (`S0` = 3 ms, `S1` = 1 PLC, `S2` = 100 ms).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley182IntegrationRate {
    Fast3ms,
    OnePlc,
    #[default]
    Slow100ms,
}

impl Keithley182IntegrationRate {
    pub const ALL: [Self; 3] = [Self::Fast3ms, Self::OnePlc, Self::Slow100ms];

    pub const fn ddc_token(self) -> &'static str {
        match self {
            Self::Fast3ms => "S0",
            Self::OnePlc => "S1",
            Self::Slow100ms => "S2",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fast3ms => "3 ms Fast (S0)",
            Self::OnePlc => "1 PLC (S1)",
            Self::Slow100ms => "100 ms Low-Noise (S2)",
        }
    }
}

/// Digital filter response (`P0` = Off, `P1` = Fast, `P2` = Medium, `P3` = Slow).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley182DigitalFilter {
    Off,
    Fast,
    #[default]
    Medium,
    Slow,
}

impl Keithley182DigitalFilter {
    pub const ALL: [Self; 4] = [Self::Off, Self::Fast, Self::Medium, Self::Slow];

    pub const fn ddc_token(self) -> &'static str {
        match self {
            Self::Off => "P0",
            Self::Fast => "P1",
            Self::Medium => "P2",
            Self::Slow => "P3",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Off (P0)",
            Self::Fast => "Fast (P1)",
            Self::Medium => "Medium (P2)",
            Self::Slow => "Slow (P3)",
        }
    }
}

/// IEEE-488.1 trigger mode (`T0` = Continuous on Talk, `T1` = One-shot on Talk, `T4` = One-shot on X).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley182TriggerMode {
    ContinuousOnTalk,
    OneShotOnTalk,
    #[default]
    OneShotOnX,
}

impl Keithley182TriggerMode {
    pub const fn ddc_token(self) -> &'static str {
        match self {
            Self::ContinuousOnTalk => "T0",
            Self::OneShotOnTalk => "T1",
            Self::OneShotOnX => "T4",
        }
    }
}

/// Complete measurement configuration for a Keithley Model 182 / 182-M.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley182MeasureConfig {
    /// Manual DCV range in Volts (`3e-3`, `30e-3`, `300e-3`, `3.0`, or `30.0`).
    pub range_v: f64,
    /// When `true`, sends `R0` (autorange) instead of fixed `R1`..`R5`.
    pub autorange: bool,
    pub resolution: Keithley182Resolution,
    pub integration_rate: Keithley182IntegrationRate,
    /// Analog low-pass input filter (`O0` = Off, `O1` = On).
    pub analog_filter: bool,
    pub digital_filter: Keithley182DigitalFilter,
    /// Relative / Zero-point null (`Z0` = Off, `Z1` = On).
    pub rel_enabled: bool,
    pub trigger_mode: Keithley182TriggerMode,
}

impl Default for Keithley182MeasureConfig {
    fn default() -> Self {
        Self {
            range_v: 30.0,
            autorange: false,
            resolution: Keithley182Resolution::Digits6_5,
            integration_rate: Keithley182IntegrationRate::Slow100ms,
            analog_filter: false,
            digital_filter: Keithley182DigitalFilter::Medium,
            rel_enabled: false,
            trigger_mode: Keithley182TriggerMode::OneShotOnX,
        }
    }
}

/// BIPM / GUM-compliant adjustment tier for the Keithley Model 182 / 182-M.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley182AdjustmentTier {
    /// Standard front-panel / IEEE-488 digital adjustment (Zero short + 300 mV, 3 V, 30 V gain + NVRAM store).
    #[default]
    StandardAdjustment,
    /// Low-level comprehensive adjustment including all 5 zero points, ratiometric / divider-assisted
    /// 3 mV & 30 mV verification with thermal EMF polarity reversal, direct gain points, and NVRAM commit.
    LowLevelPcalAdjustment,
}

impl Keithley182AdjustmentTier {
    pub const fn label(self) -> &'static str {
        match self {
            Self::StandardAdjustment => "Standard Digital Adjustment",
            Self::LowLevelPcalAdjustment => "Low-Level Comprehensive Adjustment (PCAL)",
        }
    }
}

/// Single deterministic step in a Keithley 182 adjustment sequence.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley182AdjustmentStep {
    pub step_index: usize,
    pub tier: Keithley182AdjustmentTier,
    pub title: String,
    pub range_v: f64,
    pub nominal_input_v: f64,
    pub requires_short: bool,
    pub uses_external_divider: bool,
    pub supports_polarity_reversal: bool,
    pub ddc_command: String,
    pub operator_prompt: String,
}

/// Returns the smallest Keithley 182 DCV range covering `value_v.abs()`, or `None` if above `30 V`.
pub fn covering_182_range(value_v: f64) -> Option<f64> {
    let mag = value_v.abs();
    if !mag.is_finite() {
        return None;
    }
    // Keithley 182 has ~3% overrange (e.g. 3.099999 mV on 3 mV range), cap strictly at 30 V nominal
    // and enforce 40 V peak protection separately.
    KEITHLEY182_DCV_RANGES_V
        .iter()
        .find(|&&r| mag <= r * 1.03)
        .copied()
}

/// Validates and snaps `requested_v` to a legal Keithley 182 DCV range, enforcing the `±40 V` ceiling.
pub fn validate_182_range(requested_v: f64) -> Result<f64, Keithley182Error> {
    if !requested_v.is_finite() || requested_v <= 0.0 {
        return Err(Keithley182Error::InvalidParameter(format!(
            "Invalid Keithley 182 range {requested_v} V"
        )));
    }
    if requested_v > KEITHLEY182_MAX_INPUT_V {
        return Err(Keithley182Error::InputLimitExceeded(format!(
            "Requested {requested_v:.3} V exceeds Keithley 182 ±{KEITHLEY182_MAX_INPUT_V:.0} V HI-LO peak ceiling"
        )));
    }
    covering_182_range(requested_v).ok_or_else(|| {
        Keithley182Error::InputLimitExceeded(format!(
            "Requested {requested_v:.3} V exceeds Keithley 182 30 V maximum range"
        ))
    })
}

/// Maps a validated Keithley 182 range to its DDC range code (`R1`..`R5`).
pub fn range_to_ddc_code(range_v: f64) -> Result<&'static str, Keithley182Error> {
    let snapped = validate_182_range(range_v)?;
    if (snapped - 3e-3).abs() < 1e-9 {
        Ok("R1")
    } else if (snapped - 30e-3).abs() < 1e-9 {
        Ok("R2")
    } else if (snapped - 300e-3).abs() < 1e-9 {
        Ok("R3")
    } else if (snapped - 3.0).abs() < 1e-9 {
        Ok("R4")
    } else if (snapped - 30.0).abs() < 1e-9 {
        Ok("R5")
    } else {
        Err(Keithley182Error::InvalidParameter(format!(
            "Unsupported Keithley 182 range {range_v} V"
        )))
    }
}

/// Formats a Keithley 182 DCV range as a human-readable label.
pub fn format_182_range_label(range_v: f64) -> String {
    if range_v < 1.0 {
        format!("{:.0} mV", range_v * 1e3)
    } else {
        format!("{range_v:.0} V")
    }
}

/// Returns the BIPM/GUM-compliant Standard Digital Adjustment step catalog for the Keithley 182.
pub fn standard_182_adjustment_steps() -> Vec<Keithley182AdjustmentStep> {
    vec![
        Keithley182AdjustmentStep {
            step_index: 1,
            tier: Keithley182AdjustmentTier::StandardAdjustment,
            title: "Zero Short (3 mV..30 V)".into(),
            range_v: 3e-3,
            nominal_input_v: 0.0,
            requires_short: true,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "R1V0.000000X".into(),
            operator_prompt: "Connect low-thermal copper short across HI-LO input, allow 2 min thermal settle, then execute zero adjustment.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 2,
            tier: Keithley182AdjustmentTier::StandardAdjustment,
            title: "300 mV Full-Scale Gain".into(),
            range_v: 300e-3,
            nominal_input_v: 0.300,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: true,
            ddc_command: "R3V+3.000000E-01X".into(),
            operator_prompt: "Apply +300.0000 mV DC standard (observe ±40 V HI-LO limit) and commit gain adjustment.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 3,
            tier: Keithley182AdjustmentTier::StandardAdjustment,
            title: "3 V Full-Scale Gain".into(),
            range_v: 3.0,
            nominal_input_v: 3.0,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: true,
            ddc_command: "R4V+3.000000E+00X".into(),
            operator_prompt: "Apply +3.000000 V DC standard and commit gain adjustment.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 4,
            tier: Keithley182AdjustmentTier::StandardAdjustment,
            title: "30 V Full-Scale Gain".into(),
            range_v: 30.0,
            nominal_input_v: 30.0,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: true,
            ddc_command: "R5V+3.000000E+01X".into(),
            operator_prompt: "Apply +30.00000 V DC standard (strictly <= 40 V peak) and commit gain adjustment.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 5,
            tier: Keithley182AdjustmentTier::StandardAdjustment,
            title: "Store Adjustment Constants to NVRAM".into(),
            range_v: 30.0,
            nominal_input_v: 0.0,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "L1X".into(),
            operator_prompt: "Place calibrator in STBY and commit new adjustment constants to Keithley 182 NVRAM (L1X).".into(),
        },
    ]
}

/// Returns the BIPM/GUM-compliant Low-Level Comprehensive Adjustment (PCAL) step catalog for the Keithley 182,
/// including all 5 range zeros and divider-assisted `3 mV` / `30 mV` steps with polarity reversal.
pub fn low_level_pcal_182_adjustment_steps() -> Vec<Keithley182AdjustmentStep> {
    vec![
        Keithley182AdjustmentStep {
            step_index: 1,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level Zero Short (3 mV, R1)".into(),
            range_v: 3e-3,
            nominal_input_v: 0.0,
            requires_short: true,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "C1R1V0.000000X".into(),
            operator_prompt: "Connect low-thermal copper short on 3 mV range; wait for thermal equilibrium before zero capture.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 2,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level Zero Short (30 mV, R2)".into(),
            range_v: 30e-3,
            nominal_input_v: 0.0,
            requires_short: true,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "R2V0.000000X".into(),
            operator_prompt: "Maintain low-thermal short on 30 mV range and execute zero capture.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 3,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level Zero Short (300 mV, R3)".into(),
            range_v: 300e-3,
            nominal_input_v: 0.0,
            requires_short: true,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "R3V0.000000X".into(),
            operator_prompt: "Maintain low-thermal short on 300 mV range and execute zero capture.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 4,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level Zero Short (3 V, R4)".into(),
            range_v: 3.0,
            nominal_input_v: 0.0,
            requires_short: true,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "R4V0.000000X".into(),
            operator_prompt: "Maintain low-thermal short on 3 V range and execute zero capture.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 5,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level Zero Short (30 V, R5)".into(),
            range_v: 30.0,
            nominal_input_v: 0.0,
            requires_short: true,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "R5V0.000000X".into(),
            operator_prompt: "Maintain low-thermal short on 30 V range and execute zero capture.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 6,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "3 mV Divider-Assisted / Ratiometric Gain (±3 mV)".into(),
            range_v: 3e-3,
            nominal_input_v: 3e-3,
            requires_short: false,
            uses_external_divider: true,
            supports_polarity_reversal: true,
            ddc_command: "R1V+3.000000E-03X".into(),
            operator_prompt: "Use Keithley 262 / DIY precision divider (e.g. ÷1000 with ±3 V calibrator) and acquire +V/−V polarity reversal to cancel thermal EMF.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 7,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "30 mV Divider-Assisted / Ratiometric Gain (±30 mV)".into(),
            range_v: 30e-3,
            nominal_input_v: 30e-3,
            requires_short: false,
            uses_external_divider: true,
            supports_polarity_reversal: true,
            ddc_command: "R2V+3.000000E-02X".into(),
            operator_prompt: "Use Keithley 262 / DIY precision divider (e.g. ÷100 with ±3 V calibrator) and acquire +V/−V polarity reversal to cancel thermal EMF.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 8,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "300 mV Direct Gain (±300 mV)".into(),
            range_v: 300e-3,
            nominal_input_v: 300e-3,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: true,
            ddc_command: "R3V+3.000000E-01X".into(),
            operator_prompt: "Apply ±300.0000 mV direct DC standard with polarity reversal and commit gain.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 9,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "3 V Direct Gain (±3 V)".into(),
            range_v: 3.0,
            nominal_input_v: 3.0,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: true,
            ddc_command: "R4V+3.000000E+00X".into(),
            operator_prompt: "Apply ±3.000000 V direct DC standard with polarity reversal and commit gain.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 10,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "30 V Direct Gain (±30 V)".into(),
            range_v: 30.0,
            nominal_input_v: 30.0,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: true,
            ddc_command: "R5V+3.000000E+01X".into(),
            operator_prompt: "Apply ±30.00000 V direct DC standard (strictly <= 40 V peak) with polarity reversal and commit gain.".into(),
        },
        Keithley182AdjustmentStep {
            step_index: 11,
            tier: Keithley182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Store Comprehensive Constants to NVRAM".into(),
            range_v: 30.0,
            nominal_input_v: 0.0,
            requires_short: false,
            uses_external_divider: false,
            supports_polarity_reversal: false,
            ddc_command: "L1X".into(),
            operator_prompt: "Place calibrator in STBY and commit low-level adjustment constants to NVRAM (L1X).".into(),
        },
    ]
}
