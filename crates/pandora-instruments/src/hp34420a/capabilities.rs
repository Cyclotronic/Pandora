//! HP / Agilent / Keysight 34420A measurement functions, channel routing,
//! range tables, input protection ceilings, and BIPM/GUM adjustment step catalog.

use super::Hp34420aError;
use serde::{Deserialize, Serialize};

/// Channel 1 DC Voltage ranges in Volts (`1 mV` .. `100 V`).
pub const HP34420A_CH1_DCV_RANGES_V: [f64; 6] = [1e-3, 10e-3, 100e-3, 1.0, 10.0, 100.0];

/// Channel 2 DC Voltage ranges in Volts (`10 mV` .. `10 V`).
/// Channel 2 does NOT support `1 mV` or `100 V`.
pub const HP34420A_CH2_DCV_RANGES_V: [f64; 4] = [10e-3, 100e-3, 1.0, 10.0];

/// 2-Wire and 4-Wire Resistance ranges in Ohms (`1 Ω` .. `1 MΩ`).
pub const HP34420A_OHM_RANGES: [f64; 7] = [1.0, 10.0, 100.0, 1e3, 10e3, 100e3, 1e6];

/// Low-Power 4-Wire Resistance ranges in Ohms (`1 Ω` .. `100 kΩ`).
pub const HP34420A_LOW_POWER_OHM_RANGES: [f64; 6] = [1.0, 10.0, 100.0, 1e3, 10e3, 100e3];

/// Voltage-Limited (Dry-Circuit) 4-Wire Resistance ranges in Ohms (`1 Ω` .. `1 kΩ`).
pub const HP34420A_DRY_CIRCUIT_OHM_RANGES: [f64; 4] = [1.0, 10.0, 100.0, 1e3];

/// Documented discrete NPLC settings supported by the HP/Agilent 34420A.
pub const HP34420A_VALID_NPLC: [f64; 8] = [0.02, 0.2, 1.0, 2.0, 10.0, 20.0, 100.0, 200.0];

/// Maximum peak input voltage ceiling on Channel 1 (`±150 V` peak).
pub const HP34420A_CH1_MAX_INPUT_V: f64 = 150.0;

/// Maximum peak input voltage ceiling on Channel 2 (`±12 V` peak).
pub const HP34420A_CH2_MAX_INPUT_V: f64 = 12.0;

/// SCPI overload sentinel threshold (`±9.9E37`).
pub const HP34420A_OVERLOAD_THRESHOLD: f64 = 9.0e37;

/// Maximum front-panel VFD text length (`DISP:TEXT`, 12 characters).
pub const HP34420A_MAX_DISPLAY_CHARS: usize = 12;

/// Default factory security code for `CAL:SEC:STAT OFF,<code>`.
pub const HP34420A_DEFAULT_SECURITY_CODE: &str = "HP034420";

/// Active front-panel LEMO input channel on the HP/Agilent 34420A.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aChannel {
    /// Channel 1 (`FRON1`): `1 mV` .. `100 V` DCV, plus all Resistance modes.
    #[default]
    Ch1,
    /// Channel 2 (`FRON2`): `10 mV` .. `10 V` DCV only (max `±12 V` peak).
    Ch2,
}

impl Hp34420aChannel {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Ch1 => "FRON1",
            Self::Ch2 => "FRON2",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Ch1 => "CH1 (FRON1)",
            Self::Ch2 => "CH2 (FRON2)",
        }
    }

    pub const fn max_input_v(self) -> f64 {
        match self {
            Self::Ch1 => HP34420A_CH1_MAX_INPUT_V,
            Self::Ch2 => HP34420A_CH2_MAX_INPUT_V,
        }
    }
}

/// Supported measurement functions on the HP/Agilent 34420A.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aFunction {
    #[default]
    DcVoltsCh1,
    DcVoltsCh2,
    DcVoltsRatio,
    DcVoltsDiff,
    Ohms2W,
    Ohms4W,
    LowPowerOhms4W,
    DryCircuitOhms4W,
}

impl Hp34420aFunction {
    pub const ALL: [Self; 8] = [
        Self::DcVoltsCh1,
        Self::DcVoltsCh2,
        Self::DcVoltsRatio,
        Self::DcVoltsDiff,
        Self::Ohms2W,
        Self::Ohms4W,
        Self::LowPowerOhms4W,
        Self::DryCircuitOhms4W,
    ];

    pub const fn scpi_func(self) -> &'static str {
        match self {
            Self::DcVoltsCh1 | Self::DcVoltsCh2 => "VOLT:DC",
            Self::DcVoltsRatio => "VOLT:DC:RAT",
            Self::DcVoltsDiff => "VOLT:DC:DIFF",
            Self::Ohms2W => "RES",
            Self::Ohms4W | Self::LowPowerOhms4W | Self::DryCircuitOhms4W => "FRES",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::DcVoltsCh1 => "DCV CH1 (1 mV..100 V)",
            Self::DcVoltsCh2 => "DCV CH2 (10 mV..10 V)",
            Self::DcVoltsRatio => "DCV Ratio (CH1 / CH2)",
            Self::DcVoltsDiff => "DCV Diff (CH1 - CH2)",
            Self::Ohms2W => "2-Wire Ohms (1 Ω..1 MΩ)",
            Self::Ohms4W => "4-Wire Ohms (1 Ω..1 MΩ)",
            Self::LowPowerOhms4W => "Low-Power 4W Ohms (1 Ω..100 kΩ)",
            Self::DryCircuitOhms4W => "Dry-Circuit 4W Ohms (1 Ω..1 kΩ)",
        }
    }

    pub const fn channel(self) -> Hp34420aChannel {
        match self {
            Self::DcVoltsCh2 => Hp34420aChannel::Ch2,
            _ => Hp34420aChannel::Ch1,
        }
    }

    pub const fn is_voltage(self) -> bool {
        matches!(
            self,
            Self::DcVoltsCh1 | Self::DcVoltsCh2 | Self::DcVoltsRatio | Self::DcVoltsDiff
        )
    }

    pub const fn is_resistance(self) -> bool {
        matches!(
            self,
            Self::Ohms2W | Self::Ohms4W | Self::LowPowerOhms4W | Self::DryCircuitOhms4W
        )
    }

    pub const fn ranges(self) -> &'static [f64] {
        match self {
            Self::DcVoltsCh1 | Self::DcVoltsRatio | Self::DcVoltsDiff => &HP34420A_CH1_DCV_RANGES_V,
            Self::DcVoltsCh2 => &HP34420A_CH2_DCV_RANGES_V,
            Self::Ohms2W | Self::Ohms4W => &HP34420A_OHM_RANGES,
            Self::LowPowerOhms4W => &HP34420A_LOW_POWER_OHM_RANGES,
            Self::DryCircuitOhms4W => &HP34420A_DRY_CIRCUIT_OHM_RANGES,
        }
    }
}

/// Input filter mode (`INP:FILT:TYPE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aFilterType {
    Analog,
    Digital,
    #[default]
    Both,
}

impl Hp34420aFilterType {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Analog => "ANAL",
            Self::Digital => "DIG",
            Self::Both => "BOTH",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Analog => "Analog",
            Self::Digital => "Digital",
            Self::Both => "Analog + Digital",
        }
    }
}

/// Digital filter response speed (`INP:FILT:DIG:RESP`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aDigitalFilterResponse {
    Fast,
    #[default]
    Medium,
    Slow,
}

impl Hp34420aDigitalFilterResponse {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Fast => "FAST",
            Self::Medium => "MED",
            Self::Slow => "SLOW",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Medium => "Medium",
            Self::Slow => "Slow",
        }
    }
}

/// Voltage-limit clamp for Dry-Circuit 4-Wire Ohms (`SENS:FRES:VLIM:VAL`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aVoltageLimit {
    #[default]
    Mv20,
    Mv100,
    Mv500,
}

impl Hp34420aVoltageLimit {
    pub const fn volts(self) -> f64 {
        match self {
            Self::Mv20 => 0.02,
            Self::Mv100 => 0.1,
            Self::Mv500 => 0.5,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Mv20 => "20 mV",
            Self::Mv100 => "100 mV",
            Self::Mv500 => "500 mV",
        }
    }
}

/// Full measurement configuration for the HP/Agilent 34420A.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hp34420aMeasureConfig {
    pub function: Hp34420aFunction,
    /// Fixed range in base SI units (`V` or `Ω`); ignored when `autorange == true`.
    pub range: f64,
    pub autorange: bool,
    /// Integration time in PLC (snapped to the nearest valid 34420A NPLC setting).
    pub nplc: f64,
    pub autozero: bool,
    pub filter_enabled: bool,
    pub filter_type: Hp34420aFilterType,
    pub digital_filter_response: Hp34420aDigitalFilterResponse,
    /// Offset-compensated 4-wire ohms (`SENS:FRES:OCOMP`).
    pub ocomp: bool,
    /// Dry-circuit open-circuit voltage clamp (used when `function == DryCircuitOhms4W`).
    pub voltage_limit: Hp34420aVoltageLimit,
    /// Whether zero-point nulling (`CALC:FUNC NULL; CALC:STAT ON`) is requested.
    pub null_enabled: bool,
    /// Optional explicit null offset in SI units (`None` uses the acquired zero-short reading).
    pub null_offset_si: Option<f64>,
}

impl Default for Hp34420aMeasureConfig {
    fn default() -> Self {
        Self {
            function: Hp34420aFunction::DcVoltsCh1,
            range: 100e-3,
            autorange: false,
            nplc: 10.0,
            autozero: true,
            filter_enabled: true,
            filter_type: Hp34420aFilterType::Both,
            digital_filter_response: Hp34420aDigitalFilterResponse::Medium,
            ocomp: false,
            voltage_limit: Hp34420aVoltageLimit::Mv20,
            null_enabled: false,
            null_offset_si: None,
        }
    }
}

/// Snaps an arbitrary NPLC request to the nearest supported HP 34420A NPLC step.
pub fn snap_34420a_nplc(nplc: f64) -> f64 {
    if !nplc.is_finite() || nplc <= 0.0 {
        return 10.0;
    }
    let mut best = HP34420A_VALID_NPLC[0];
    let mut best_err = (nplc - best).abs();
    for &cand in &HP34420A_VALID_NPLC[1..] {
        let err = (nplc - cand).abs();
        if err < best_err {
            best = cand;
            best_err = err;
        }
    }
    best
}

/// Returns the smallest HP 34420A range covering `magnitude` (with 120% nominal full-scale
/// margin for standard ranges, except top ranges which are strictly bounded by the input ceiling).
pub fn covering_34420a_range(func: Hp34420aFunction, magnitude: f64) -> Option<f64> {
    let mag = magnitude.abs();
    if !mag.is_finite() {
        return None;
    }
    let ranges = func.ranges();
    let max_range = *ranges.last()?;
    if func == Hp34420aFunction::DcVoltsCh2 && mag > HP34420A_CH2_MAX_INPUT_V {
        return None;
    }
    if func.is_voltage() && mag > HP34420A_CH1_MAX_INPUT_V {
        return None;
    }
    if mag > max_range * 1.2 {
        return None;
    }
    for &r in ranges {
        if mag <= r * 1.2 {
            return Some(r);
        }
    }
    Some(max_range)
}

/// Validates a requested `(function, range)` against HP 34420A channel & input ceilings.
pub fn validate_34420a_range(func: Hp34420aFunction, range: f64) -> Result<f64, Hp34420aError> {
    if !range.is_finite() || range <= 0.0 {
        return Err(Hp34420aError::InvalidParameter(format!(
            "Non-positive or non-finite range {range}"
        )));
    }
    if func == Hp34420aFunction::DcVoltsCh2 {
        if range < 10e-3 - 1e-9 {
            return Err(Hp34420aError::InvalidParameter(
                "Channel 2 does not support the 1 mV range (minimum CH2 range is 10 mV)".into(),
            ));
        }
        if range > HP34420A_CH2_MAX_INPUT_V {
            return Err(Hp34420aError::InputLimitExceeded(format!(
                "Requested CH2 range {range} V exceeds ±{} V peak CH2 ceiling",
                HP34420A_CH2_MAX_INPUT_V
            )));
        }
    } else if func.is_voltage() && range > HP34420A_CH1_MAX_INPUT_V {
        return Err(Hp34420aError::InputLimitExceeded(format!(
            "Requested CH1 range {range} V exceeds ±{} V peak CH1 ceiling",
            HP34420A_CH1_MAX_INPUT_V
        )));
    }
    covering_34420a_range(func, range).ok_or_else(|| {
        Hp34420aError::InputLimitExceeded(format!(
            "Requested range {range} exceeds supported {:?} ranges",
            func
        ))
    })
}

/// Human-readable range label (e.g., `"1 mV"`, `"100 mV"`, `"10 V"`, `"10 kΩ"`).
pub fn format_34420a_range_label(func: Hp34420aFunction, range: f64) -> String {
    if func.is_resistance() {
        if range >= 1e6 {
            format!("{:.0} MΩ", range / 1e6)
        } else if range >= 1e3 {
            format!("{:.0} kΩ", range / 1e3)
        } else {
            format!("{:.0} Ω", range)
        }
    } else if range < 1.0 {
        format!("{:.0} mV", range * 1e3)
    } else {
        format!("{:.0} V", range)
    }
}

/// BIPM/GUM Adjustment procedure classification for the HP/Agilent 34420A.
///
/// Strictly uses "Adjustment" (never "Calibration") when internal constants are modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Hp34420aAdjustmentTier {
    /// Standard user-level zero & gain adjustment (`CAL:VAL` + `CAL?`).
    StandardAdjustment,
    /// Low-level pre-adjustment / front-end zero & gain adjustment (`CAL:OUTP ZERO|GAIN` + `CAL:VAL` + `CAL?`).
    LowLevelPcalAdjustment,
}

/// Typed BIPM/GUM adjustment step for the HP/Agilent 34420A.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Hp34420aAdjustmentStep {
    pub tier: Hp34420aAdjustmentTier,
    pub function: Hp34420aFunction,
    pub range: f64,
    /// Whether this step adjusts zero (`true` -> `CAL:OUTP ZERO`, `CAL:VAL 0`) or gain (`false` -> `CAL:OUTP GAIN`, `CAL:VAL <val>`).
    pub is_zero_step: bool,
    /// Exact traceable reference value applied to the meter input (in `V` or `Ω`; `0.0` for zero steps).
    pub reference_value_si: f64,
    pub operator_prompt: String,
}

/// Canonical ordered BIPM/GUM adjustment steps for standard DCV + 4W Ohms adjustment.
pub fn standard_34420a_adjustment_steps() -> Vec<Hp34420aAdjustmentStep> {
    vec![
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 1e-3,
            is_zero_step: true,
            reference_value_si: 0.0,
            operator_prompt: "Connect low-thermal copper short to CH1 (FRON1) for Zero Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 100e-3,
            is_zero_step: false,
            reference_value_si: 0.1,
            operator_prompt:
                "Apply traceable +100 mV DC reference to CH1 for 100 mV Gain Adjustment.".into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 1.0,
            is_zero_step: false,
            reference_value_si: 1.0,
            operator_prompt: "Apply traceable +1 V DC reference to CH1 for 1 V Gain Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 10.0,
            is_zero_step: false,
            reference_value_si: 10.0,
            operator_prompt: "Apply traceable +10 V DC reference to CH1 for 10 V Gain Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 100.0,
            is_zero_step: false,
            reference_value_si: 100.0,
            operator_prompt:
                "Apply traceable +100 V DC reference to CH1 for 100 V Gain Adjustment.".into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::Ohms4W,
            range: 1.0,
            is_zero_step: true,
            reference_value_si: 0.0,
            operator_prompt: "Connect 4-wire low-thermal short to CH1 for 4W Ohms Zero Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::StandardAdjustment,
            function: Hp34420aFunction::Ohms4W,
            range: 10e3,
            is_zero_step: false,
            reference_value_si: 10e3,
            operator_prompt:
                "Connect traceable 10 kΩ 4-wire standard resistor for 4W Ohms Gain Adjustment."
                    .into(),
        },
    ]
}

/// Canonical ordered low-level PCAL / front-end adjustment steps (WriteGate-protected).
pub fn low_level_pcal_34420a_adjustment_steps() -> Vec<Hp34420aAdjustmentStep> {
    vec![
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::LowLevelPcalAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 1e-3,
            is_zero_step: true,
            reference_value_si: 0.0,
            operator_prompt: "PCAL Step 0: Connect low-thermal copper short to CH1 (FRON1), allow 5 min thermal soak, then execute Front-End Zero Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::LowLevelPcalAdjustment,
            function: Hp34420aFunction::DcVoltsCh1,
            range: 100e-3,
            is_zero_step: false,
            reference_value_si: 0.1,
            operator_prompt: "PCAL Step 1: Apply traceable +100 mV DC reference to CH1 for Front-End 100 mV Gain Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::LowLevelPcalAdjustment,
            function: Hp34420aFunction::DcVoltsCh2,
            range: 10e-3,
            is_zero_step: true,
            reference_value_si: 0.0,
            operator_prompt: "PCAL Step 2: Connect low-thermal copper short to CH2 (FRON2) for CH2 Zero Adjustment."
                .into(),
        },
        Hp34420aAdjustmentStep {
            tier: Hp34420aAdjustmentTier::LowLevelPcalAdjustment,
            function: Hp34420aFunction::DcVoltsCh2,
            range: 10.0,
            is_zero_step: false,
            reference_value_si: 10.0,
            operator_prompt: "PCAL Step 3: Apply traceable +10 V DC reference to CH2 (FRON2) for CH2 Gain Adjustment."
                .into(),
        },
    ]
}
