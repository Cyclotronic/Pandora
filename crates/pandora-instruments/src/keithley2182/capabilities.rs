//! Hardware capabilities, channel/range tables, input protection ceilings, and
//! BIPM/GUM-compliant adjustment step catalogs for the Keithley Model 2182 and Model 2182A
//! 7½-Digit Dual-Channel Nanovoltmeters.

use super::Keithley2182Error;
use serde::{Deserialize, Serialize};

/// Channel 1 DC voltage ranges in volts (`10 mV` .. `100 V`).
pub const KEITHLEY2182_CH1_DCV_RANGES_V: &[f64] = &[10e-3, 100e-3, 1.0, 10.0, 100.0];

/// Channel 2 DC voltage ranges in volts (`100 mV` .. `10 V`; `10 mV` and `100 V` unsupported).
pub const KEITHLEY2182_CH2_DCV_RANGES_V: &[f64] = &[100e-3, 1.0, 10.0];

/// Maximum continuous peak HI-LO input voltage on Channel 1 (`±120 V`).
pub const KEITHLEY2182_CH1_MAX_INPUT_V: f64 = 120.0;

/// Maximum continuous peak HI-LO input voltage on Channel 2 (`±12 V`).
pub const KEITHLEY2182_CH2_MAX_INPUT_V: f64 = 12.0;

/// Overload sentinel threshold (`±9.9E37`).
pub const KEITHLEY2182_OVERLOAD_THRESHOLD: f64 = 9.0e37;

/// Maximum front-panel VFD user text length on Keithley 2182/2182A (`WIND1`: 12 chars).
pub const KEITHLEY2182_MAX_DISPLAY_CHARS: usize = 12;

/// Published factory-default protected adjustment code from the Keithley 2182/2182A
/// Calibration Manual (operators should pass their configured code explicitly).
pub const KEITHLEY2182_DEFAULT_SECURITY_CODE: &str = "KI002182";

/// Hardware model variant detected from `*IDN?`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2182Variant {
    /// Original Keithley Model 2182 Dual-Channel Nanovoltmeter.
    Model2182,
    /// Enhanced Keithley Model 2182A Dual-Channel Nanovoltmeter (lower noise + Delta mode).
    #[default]
    Model2182A,
}

impl Keithley2182Variant {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Model2182 => "Keithley 2182",
            Self::Model2182A => "Keithley 2182A",
        }
    }

    pub const fn supports_delta_mode(self) -> bool {
        matches!(self, Self::Model2182A)
    }
}

/// Active input channel on the Keithley 2182 / 2182A front panel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2182Channel {
    #[default]
    Ch1,
    Ch2,
}

impl Keithley2182Channel {
    pub const fn index(self) -> u8 {
        match self {
            Self::Ch1 => 1,
            Self::Ch2 => 2,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ch1 => "CH1 (10 mV–100 V)",
            Self::Ch2 => "CH2 (100 mV–10 V)",
        }
    }

    pub const fn max_input_v(self) -> f64 {
        match self {
            Self::Ch1 => KEITHLEY2182_CH1_MAX_INPUT_V,
            Self::Ch2 => KEITHLEY2182_CH2_MAX_INPUT_V,
        }
    }
}

/// Supported measurement functions on the Keithley 2182 / 2182A.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2182Function {
    /// Channel 1 DC Volts (`10 mV` .. `100 V`).
    #[default]
    DcVoltsCh1,
    /// Channel 2 DC Volts (`100 mV` .. `10 V`).
    DcVoltsCh2,
    /// Channel 1 / Channel 2 Ratio (`CH1/CH2`).
    DcVoltsRatio,
    /// Model 2182A Delta Mode (`:SENS:VOLT:CHAN1:MEAS:DELT`, 2182A only).
    DcVoltsDelta,
}

impl Keithley2182Function {
    pub const ALL: [Self; 4] = [
        Self::DcVoltsCh1,
        Self::DcVoltsCh2,
        Self::DcVoltsRatio,
        Self::DcVoltsDelta,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DcVoltsCh1 => "DCV CH1",
            Self::DcVoltsCh2 => "DCV CH2",
            Self::DcVoltsRatio => "CH1/CH2 Ratio",
            Self::DcVoltsDelta => "Delta Mode (2182A)",
        }
    }

    pub const fn channel(self) -> Keithley2182Channel {
        match self {
            Self::DcVoltsCh2 => Keithley2182Channel::Ch2,
            Self::DcVoltsCh1 | Self::DcVoltsRatio | Self::DcVoltsDelta => Keithley2182Channel::Ch1,
        }
    }

    pub const fn ranges(self) -> &'static [f64] {
        match self {
            Self::DcVoltsCh2 => KEITHLEY2182_CH2_DCV_RANGES_V,
            Self::DcVoltsCh1 | Self::DcVoltsRatio | Self::DcVoltsDelta => {
                KEITHLEY2182_CH1_DCV_RANGES_V
            }
        }
    }
}

/// Digital averaging filter type (`:SENS:VOLT:CHAN<n>:DFIL:TCON`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2182FilterMode {
    #[default]
    Moving,
    Repeating,
}

impl Keithley2182FilterMode {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Moving => "MOV",
            Self::Repeating => "REP",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Moving => "Moving",
            Self::Repeating => "Repeating",
        }
    }
}

/// Full measurement configuration for a Keithley 2182 / 2182A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2182MeasureConfig {
    pub function: Keithley2182Function,
    pub range: f64,
    pub autorange: bool,
    pub nplc: f64,
    /// Display/data resolution digits (`4..=8`; `8` = 7½ digits).
    pub resolution_digits: u8,
    pub autozero: bool,
    pub front_autozero: bool,
    pub line_sync: bool,
    pub analog_filter: bool,
    pub digital_filter: bool,
    pub digital_filter_count: u8,
    pub digital_filter_mode: Keithley2182FilterMode,
    pub rel_enabled: bool,
    pub rel_offset_si: Option<f64>,
}

impl Default for Keithley2182MeasureConfig {
    fn default() -> Self {
        Self {
            function: Keithley2182Function::DcVoltsCh1,
            range: 10.0,
            autorange: false,
            nplc: 5.0,
            resolution_digits: 8,
            autozero: true,
            front_autozero: true,
            line_sync: true,
            analog_filter: false,
            digital_filter: true,
            digital_filter_count: 10,
            digital_filter_mode: Keithley2182FilterMode::Moving,
            rel_enabled: false,
            rel_offset_si: None,
        }
    }
}

/// Clamps NPLC to the Keithley 2182/2182A valid range (`0.01 ..= 50.0` PLC).
pub fn clamp_2182_nplc(nplc: f64) -> f64 {
    if !nplc.is_finite() {
        return 5.0;
    }
    nplc.clamp(0.01, 50.0)
}

/// Returns the smallest Keithley 2182/2182A fixed range covering `abs_val` (120% overrange),
/// or `None` if `abs_val` exceeds the channel/function maximum.
pub fn covering_2182_range(func: Keithley2182Function, abs_val: f64) -> Option<f64> {
    if !abs_val.is_finite() || abs_val < 0.0 {
        return None;
    }
    let max_in = func.channel().max_input_v();
    if abs_val > max_in {
        return None;
    }
    func.ranges()
        .iter()
        .find(|&&r| abs_val <= r * 1.200001)
        .copied()
}

/// Validates and resolves a requested fixed range on `func`, enforcing CH1 `±120 V` and
/// CH2 `±12 V` ceilings as well as rejecting `10 mV` / `100 V` on CH2.
pub fn validate_2182_range(
    func: Keithley2182Function,
    requested_v: f64,
) -> Result<f64, Keithley2182Error> {
    if !requested_v.is_finite() || requested_v <= 0.0 {
        return Err(Keithley2182Error::InvalidParameter(format!(
            "Range must be positive and finite (got {requested_v})"
        )));
    }
    let max_v = func.channel().max_input_v();
    if requested_v > max_v {
        return Err(Keithley2182Error::InputLimitExceeded(format!(
            "{} input limit is ±{max_v} V (requested {requested_v} V)",
            func.channel().label()
        )));
    }
    if func == Keithley2182Function::DcVoltsCh2 && requested_v < 0.05 {
        return Err(Keithley2182Error::InvalidParameter(
            "Channel 2 does not support the 10 mV range (minimum CH2 range is 100 mV)".into(),
        ));
    }
    for &r in func.ranges() {
        if (requested_v - r).abs() <= r * 0.200001 || requested_v <= r {
            return Ok(r);
        }
    }
    Err(Keithley2182Error::InputLimitExceeded(format!(
        "Requested range {requested_v} V exceeds {} maximum range",
        func.label()
    )))
}

/// Formats a Keithley 2182/2182A range value in human-readable units (`10 mV`, `100 mV`, `1 V`, etc.).
pub fn format_2182_range_label(range_v: f64) -> String {
    let a = range_v.abs();
    if a < 1.0 {
        format!("{:.0} mV", a * 1e3)
    } else {
        format!("{:.0} V", a)
    }
}

/// BIPM / GUM adjustment tier for the Keithley 2182 / 2182A.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2182AdjustmentTier {
    /// Standard 4-step comprehensive DC adjustment (`STEP1`..`STEP4`, `DATE`, `NDUE`, `SAVE`, `LOCK`).
    #[default]
    StandardAdjustment,
    /// Low-level factory/pre-calibration PCAL (`PCAL:STEP0`..`STEP2`) followed by full DC adjustment.
    LowLevelPcalAdjustment,
}

impl Keithley2182AdjustmentTier {
    pub const fn label(self) -> &'static str {
        match self {
            Self::StandardAdjustment => "Standard DC Adjustment (STEP1–STEP4)",
            Self::LowLevelPcalAdjustment => "Low-Level PCAL + Full DC Adjustment",
        }
    }
}

/// Single step in a Keithley 2182 / 2182A BIPM/GUM Adjustment procedure.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2182AdjustmentStep {
    pub step_index: usize,
    pub tier: Keithley2182AdjustmentTier,
    pub title: String,
    pub scpi_command: String,
    pub reference_value_si: Option<f64>,
    pub recommended_soak_secs: u64,
    pub operator_prompt: String,
    pub requires_divider: bool,
}

/// Returns the documented Keithley 2182 / 2182A Standard Comprehensive DC Adjustment steps
/// (`:CAL:PROT:DC:STEP1` through `:CAL:PROT:DC:STEP4`).
pub fn standard_2182_adjustment_steps(
    pos_10v_ref: f64,
    neg_10v_ref: f64,
) -> Vec<Keithley2182AdjustmentStep> {
    let p10 = if pos_10v_ref.is_finite() && (pos_10v_ref - 10.0).abs() < 1.0 {
        pos_10v_ref
    } else {
        10.0
    };
    let n10 = if neg_10v_ref.is_finite() && (neg_10v_ref + 10.0).abs() < 1.0 {
        neg_10v_ref
    } else {
        -10.0
    };
    vec![
        Keithley2182AdjustmentStep {
            step_index: 1,
            tier: Keithley2182AdjustmentTier::StandardAdjustment,
            title: "DC Zero Short (STEP1)".into(),
            scpi_command: ":CAL:PROT:DC:STEP1".into(),
            reference_value_si: Some(0.0),
            recommended_soak_secs: 240,
            operator_prompt: "Connect low-thermal copper short across CH1 & CH2 input connector and allow 4 min thermal soak.".into(),
            requires_divider: false,
        },
        Keithley2182AdjustmentStep {
            step_index: 2,
            tier: Keithley2182AdjustmentTier::StandardAdjustment,
            title: "Open / Capped Input (STEP2)".into(),
            scpi_command: ":CAL:PROT:DC:STEP2".into(),
            reference_value_si: None,
            recommended_soak_secs: 60,
            operator_prompt: "Disconnect short, leave input open and shielded/capped, and allow 1 min settling.".into(),
            requires_divider: false,
        },
        Keithley2182AdjustmentStep {
            step_index: 3,
            tier: Keithley2182AdjustmentTier::StandardAdjustment,
            title: "Positive 10 V Full-Scale Gain (STEP3)".into(),
            scpi_command: format!(":CAL:PROT:DC:STEP3 {p10:.9}"),
            reference_value_si: Some(p10),
            recommended_soak_secs: 60,
            operator_prompt: format!(
                "Apply precision +{p10:.6} V DC reference to CH1 HI/LO using low-thermal cable and allow settling."
            ),
            requires_divider: false,
        },
        Keithley2182AdjustmentStep {
            step_index: 4,
            tier: Keithley2182AdjustmentTier::StandardAdjustment,
            title: "Negative 10 V Full-Scale Gain (STEP4)".into(),
            scpi_command: format!(":CAL:PROT:DC:STEP4 {n10:.9}"),
            reference_value_si: Some(n10),
            recommended_soak_secs: 30,
            operator_prompt: format!(
                "Apply precision {n10:.6} V DC reference to CH1 HI/LO and allow settling before executing STEP4."
            ),
            requires_divider: false,
        },
    ]
}

/// Returns the Keithley 2182 / 2182A Low-Level PCAL + Full DC Adjustment step sequence
/// (`:CAL:PROT:PCAL:STEP0`..`STEP2` followed by `:CAL:PROT:DC:STEP1`..`STEP4`).
///
/// Requires powering on the instrument with the front-panel `STEP` key held per the
/// Keithley 2182/2182A Calibration Manual before unlocking protected adjustment.
pub fn low_level_pcal_2182_adjustment_steps(
    pos_10v_ref: f64,
    pos_1v_ref: f64,
    neg_10v_ref: f64,
) -> Vec<Keithley2182AdjustmentStep> {
    let p10 = if pos_10v_ref.is_finite() && (pos_10v_ref - 10.0).abs() < 1.0 {
        pos_10v_ref
    } else {
        10.0
    };
    let p1 = if pos_1v_ref.is_finite() && (pos_1v_ref - 1.0).abs() < 0.1 {
        pos_1v_ref
    } else {
        1.0
    };
    let mut steps = vec![
        Keithley2182AdjustmentStep {
            step_index: 1,
            tier: Keithley2182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level PCAL +10 V (PCAL:STEP0)".into(),
            scpi_command: format!(":CAL:PROT:PCAL:STEP0 {p10:.9}"),
            reference_value_si: Some(p10),
            recommended_soak_secs: 30,
            operator_prompt: format!(
                "Power on with front-panel STEP held, unlock adjustment, and apply precision +{p10:.6} V DC to CH1."
            ),
            requires_divider: false,
        },
        Keithley2182AdjustmentStep {
            step_index: 2,
            tier: Keithley2182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level PCAL 0 V (PCAL:STEP1)".into(),
            scpi_command: ":CAL:PROT:PCAL:STEP1 0".into(),
            reference_value_si: Some(0.0),
            recommended_soak_secs: 30,
            operator_prompt: "Apply 0.000000 V (low-thermal short) to CH1 input and allow settling.".into(),
            requires_divider: false,
        },
        Keithley2182AdjustmentStep {
            step_index: 3,
            tier: Keithley2182AdjustmentTier::LowLevelPcalAdjustment,
            title: "Low-Level PCAL +1 V (PCAL:STEP2)".into(),
            scpi_command: format!(":CAL:PROT:PCAL:STEP2 {p1:.9}"),
            reference_value_si: Some(p1),
            recommended_soak_secs: 30,
            operator_prompt: format!(
                "Apply precision +{p1:.6} V DC reference to CH1 using low-thermal cable and allow settling."
            ),
            requires_divider: false,
        },
    ];
    for mut s in standard_2182_adjustment_steps(p10, neg_10v_ref) {
        s.step_index += 3;
        s.tier = Keithley2182AdjustmentTier::LowLevelPcalAdjustment;
        steps.push(s);
    }
    steps
}
