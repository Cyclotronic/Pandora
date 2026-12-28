//! Fluke 8508A specifications, 2-series range tables, option decoders,
//! front/rear/ratio input routing, and parameter limits.

use super::Fluke8508aError;
use crate::CalFunction;
use serde::{Deserialize, Serialize};

/// Factory default IEEE-488 GPIB primary address for Fluke 8508A.
pub const FLUKE8508A_DEFAULT_GPIB_PAD: u8 = 22;

/// Maximum rated DC voltage input HI to LO (`±1050 V` DC).
pub const FLUKE8508A_MAX_DCV_VOLTS: f64 = 1050.0;

/// Maximum rated AC RMS voltage input HI to LO (`1050 V rms`, `1500 V peak`, `2×10^7 V·Hz`).
pub const FLUKE8508A_MAX_ACV_RMS_V: f64 = 1050.0;

/// Maximum rated AC voltage × frequency product (`2 × 10^7 V·Hz`).
pub const FLUKE8508A_MAX_ACV_VOLT_HZ: f64 = 2.0e7;

/// Maximum rated direct / AC current input (`20 A` dedicated high-current terminal).
pub const FLUKE8508A_MAX_CURRENT_A: f64 = 20.0;

/// Maximum resistance range supporting True-Ohms (switched current-reversal thermal EMF compensation).
pub const FLUKE8508A_MAX_TRUE_OHMS: f64 = 20e3;

/// Threshold above which an ASCII reading is treated as an instrument overload
/// (Fluke 8508A / Datron returns `±199.999999E+33` / `±2e35`, SCPI `+9.9E37`, or `OVLD`).
pub const FLUKE8508A_OVERLOAD_THRESHOLD: f64 = 1.0e34;

/// Fluke 8508A DC voltage ranges (`200 mV` through `1000 V`, up to `1050 V` on `1000 V` range).
pub const FLUKE8508A_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.2, "200 mV"),
    (2.0, "2 V"),
    (20.0, "20 V"),
    (200.0, "200 V"),
    (1000.0, "1000 V"),
];

/// Fluke 8508A AC voltage ranges (`200 mV` through `1000 V`, up to `1050 V` rms on `1000 V` range).
pub const FLUKE8508A_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.2, "200 mV"),
    (2.0, "2 V"),
    (20.0, "20 V"),
    (200.0, "200 V"),
    (1000.0, "1000 V"),
];

/// Fluke 8508A standard / 4-wire resistance ranges (`2 Ω` through `20 GΩ`).
pub const FLUKE8508A_OHM_RANGES: &[(f64, &str)] = &[
    (2.0, "2 Ω"),
    (20.0, "20 Ω"),
    (200.0, "200 Ω"),
    (2e3, "2 kΩ"),
    (20e3, "20 kΩ"),
    (200e3, "200 kΩ"),
    (2e6, "2 MΩ"),
    (20e6, "20 MΩ"),
    (200e6, "200 MΩ"),
    (2e9, "2 GΩ"),
    (20e9, "20 GΩ"),
];

/// Fluke 8508A True-Ohms (current-reversal offset-compensated) ranges (`2 Ω` through `20 kΩ`).
pub const FLUKE8508A_TRUE_OHM_RANGES: &[(f64, &str)] = &[
    (2.0, "2 Ω"),
    (20.0, "20 Ω"),
    (200.0, "200 Ω"),
    (2e3, "2 kΩ"),
    (20e3, "20 kΩ"),
];

/// Fluke 8508A DC current ranges (`200 µA` through `20 A`).
pub const FLUKE8508A_DCI_RANGES_A: &[(f64, &str)] = &[
    (2e-4, "200 µA"),
    (2e-3, "2 mA"),
    (2e-2, "20 mA"),
    (2e-1, "200 mA"),
    (2.0, "2 A"),
    (20.0, "20 A"),
];

/// Fluke 8508A AC current ranges (`200 µA` through `20 A`).
pub const FLUKE8508A_ACI_RANGES_A: &[(f64, &str)] = &[
    (2e-4, "200 µA"),
    (2e-3, "2 mA"),
    (2e-2, "20 mA"),
    (2e-1, "200 mA"),
    (2.0, "2 A"),
    (20.0, "20 A"),
];

/// Measurement functions supported by the Fluke 8508A Reference Multimeter.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aFunction {
    #[default]
    DcVolts,
    AcVolts,
    Resistance2W,
    Resistance4W,
    TrueOhms,
    LowCurrentOhms,
    HighVoltageOhms,
    DcCurrent,
    AcCurrent,
    PrtTemperature,
}

impl Fluke8508aFunction {
    pub const fn command_root(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::Resistance2W
            | Self::Resistance4W
            | Self::TrueOhms
            | Self::LowCurrentOhms
            | Self::HighVoltageOhms => "OHMS",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
            Self::PrtTemperature => "PRT",
        }
    }

    pub const fn ohms_mode_modifier(self) -> Option<&'static str> {
        match self {
            Self::TrueOhms => Some("TRUE_OHMS"),
            Self::LowCurrentOhms => Some("LOI_ON"),
            Self::HighVoltageOhms => Some("HIV_ON"),
            _ => None,
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::Resistance2W => "2W Ω",
            Self::Resistance4W => "4W Ω",
            Self::TrueOhms => "True-Ω",
            Self::LowCurrentOhms => "LoI-Ω",
            Self::HighVoltageOhms => "HV-Ω",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
            Self::PrtTemperature => "PRT",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Resistance2W
            | Self::Resistance4W
            | Self::TrueOhms
            | Self::LowCurrentOhms
            | Self::HighVoltageOhms => "Ω",
            Self::PrtTemperature => "°C",
        }
    }

    pub const fn is_resistance(self) -> bool {
        matches!(
            self,
            Self::Resistance2W
                | Self::Resistance4W
                | Self::TrueOhms
                | Self::LowCurrentOhms
                | Self::HighVoltageOhms
        )
    }

    pub const fn is_ac(self) -> bool {
        matches!(self, Self::AcVolts | Self::AcCurrent)
    }

    pub fn from_cal_function(func: CalFunction, true_ohms: bool) -> Self {
        match func {
            CalFunction::DcVolts => Self::DcVolts,
            CalFunction::AcVolts | CalFunction::WidebandAc => Self::AcVolts,
            CalFunction::DcCurrent => Self::DcCurrent,
            CalFunction::AcCurrent => Self::AcCurrent,
            CalFunction::Resistance2W => Self::Resistance2W,
            CalFunction::Resistance4W => {
                if true_ohms {
                    Self::TrueOhms
                } else {
                    Self::Resistance4W
                }
            }
        }
    }

    /// Maximum supported display resolution for this function.
    /// DCV and Ohms reach 8½ digits (`RESL8`); High-Res ACV reaches 6½ digits (`RESL6`).
    pub const fn max_resolution(self) -> Fluke8508aResolution {
        match self {
            Self::AcVolts | Self::AcCurrent => Fluke8508aResolution::Res6_5,
            Self::DcCurrent => Fluke8508aResolution::Res7_5,
            _ => Fluke8508aResolution::Res8_5,
        }
    }
}

/// Fluke 8508A measurement resolution (`RESL5` = 5½ digits through `RESL8` = 8½ digits).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aResolution {
    Res5_5,
    Res6_5,
    Res7_5,
    #[default]
    Res8_5,
}

impl Fluke8508aResolution {
    pub const ALL: [Self; 4] = [Self::Res5_5, Self::Res6_5, Self::Res7_5, Self::Res8_5];

    pub const fn command_token(self) -> &'static str {
        match self {
            Self::Res5_5 => "RESL5",
            Self::Res6_5 => "RESL6",
            Self::Res7_5 => "RESL7",
            Self::Res8_5 => "RESL8",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Res5_5 => "5½ digits (RESL5)",
            Self::Res6_5 => "6½ digits (RESL6)",
            Self::Res7_5 => "7½ digits (RESL7)",
            Self::Res8_5 => "8½ digits (RESL8)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Res5_5 => "5.5d",
            Self::Res6_5 => "6.5d",
            Self::Res7_5 => "7.5d",
            Self::Res8_5 => "8.5d",
        }
    }

    /// Clamps `self` so it never exceeds `max` (e.g., `RESL6` on High-Res ACV).
    pub const fn clamp_max(self, max: Self) -> Self {
        match (self, max) {
            (Self::Res8_5, Self::Res7_5) => Self::Res7_5,
            (Self::Res8_5 | Self::Res7_5, Self::Res6_5) => Self::Res6_5,
            (Self::Res8_5 | Self::Res7_5 | Self::Res6_5, Self::Res5_5) => Self::Res5_5,
            _ => self,
        }
    }
}

/// Fluke 8508A front / rear / ratio input terminal routing (Option 01 enables Rear & Ratio).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aInputTerminal {
    /// Front binding posts (`INPUT FRONT`).
    #[default]
    Front,
    /// Rear input terminals (`INPUT REAR`, Option 01).
    Rear,
    /// Front-to-Rear ratiometric measurement (`INPUT RATIO`, Option 01).
    Ratio,
    /// All input relays isolated (`INPUT OFF`).
    Off,
}

impl Fluke8508aInputTerminal {
    pub const ALL: [Self; 4] = [Self::Front, Self::Rear, Self::Ratio, Self::Off];

    pub const fn command_arg(self) -> &'static str {
        match self {
            Self::Front => "FRONT",
            Self::Rear => "REAR",
            Self::Ratio => "F_R",
            Self::Off => "OFF",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "Front Terminals",
            Self::Rear => "Rear Terminals (Opt 01)",
            Self::Ratio => "Front/Rear Ratio (Opt 01)",
            Self::Off => "Isolated (OFF)",
        }
    }

    pub const fn requires_opt01(self) -> bool {
        matches!(self, Self::Rear | Self::Ratio)
    }

    pub fn from_reply(reply: &str) -> Option<Self> {
        let up = reply.trim().to_ascii_uppercase();
        if up.contains("RATIO") || up.contains("F_R") {
            Some(Self::Ratio)
        } else if up.contains("REAR") {
            Some(Self::Rear)
        } else if up.contains("OFF") || up.contains("ISOL") {
            Some(Self::Off)
        } else if up.contains("FRONT") || up.contains("FRNT") {
            Some(Self::Front)
        } else {
            None
        }
    }
}

/// AC signal coupling mode on Fluke 8508A (`ACCP` = AC-coupled, `DCCP` = DC-coupled RMS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aCoupling {
    #[default]
    AcCoupled,
    DcCoupled,
}

impl Fluke8508aCoupling {
    pub const ALL: [Self; 2] = [Self::AcCoupled, Self::DcCoupled];

    pub const fn command_token(self) -> &'static str {
        match self {
            Self::AcCoupled => "ACCP",
            Self::DcCoupled => "DCCP",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::AcCoupled => "AC Coupled (ACCP)",
            Self::DcCoupled => "DC Coupled (DCCP)",
        }
    }
}

/// AC analog bandwidth / low-frequency filter selection (`FILT100`, `FILT40`, `FILT10`, `FILT1`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aAcFilterBand {
    /// Auto-select filter band from the expected signal frequency.
    #[default]
    Auto,
    /// `100 Hz` high-pass filter (`FILT100`) — fastest settling for >= 100 Hz.
    Band100Hz,
    /// `40 Hz` filter (`FILT40`) — general metrology band (40 Hz – 1 MHz).
    Band40Hz,
    /// `10 Hz` filter (`FILT10`) — low-frequency AC (10 Hz – 40 Hz).
    Band10Hz,
    /// `1 Hz` filter (`FILT1`) — sub-10 Hz AC down to 1 Hz (longest settling).
    Band1Hz,
}

impl Fluke8508aAcFilterBand {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Band100Hz,
        Self::Band40Hz,
        Self::Band10Hz,
        Self::Band1Hz,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (By Freq)",
            Self::Band100Hz => "100 Hz (FILT100HZ)",
            Self::Band40Hz => "40 Hz (FILT40HZ)",
            Self::Band10Hz => "10 Hz (FILT10HZ)",
            Self::Band1Hz => "1 Hz (FILT1HZ)",
        }
    }

    /// Resolves `Auto` to a concrete Fluke 8508A filter token based on signal frequency.
    pub fn resolve_token(self, freq_hz: Option<f64>) -> &'static str {
        match self {
            Self::Band100Hz => "FILT100HZ",
            Self::Band40Hz => "FILT40HZ",
            Self::Band10Hz => "FILT10HZ",
            Self::Band1Hz => "FILT1HZ",
            Self::Auto => match freq_hz {
                Some(f) if f < 10.0 => "FILT1HZ",
                Some(f) if f < 40.0 => "FILT10HZ",
                Some(f) if f < 100.0 => "FILT40HZ",
                _ => "FILT100HZ",
            },
        }
    }
}

/// Guard connection mode (`INT_GRD` = Internal Guard, `EXT_GRD` = External Guard).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fluke8508aGuardMode {
    #[default]
    Internal,
    External,
}

impl Fluke8508aGuardMode {
    pub const fn command_token(self) -> &'static str {
        match self {
            Self::Internal => "INT_GRD",
            Self::External => "EXT_GRD",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Internal => "Internal Guard (INT_GRD)",
            Self::External => "External Guard (EXT_GRD)",
        }
    }
}

/// Parsed `*IDN?` identity for a Fluke 8508A Reference Multimeter.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fluke8508aIdentity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub raw: String,
}

/// Installed hardware options decoded from `*OPT?`.
/// Standard Fluke 8508A ships with DCV, ACV, Ohms, DCI, ACI, and PRT built in;
/// Option 01 (`8508A-01`) adds Rear Input Terminals and Front/Rear Ratio capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fluke8508aOptions {
    /// Option 01: Rear Input Terminals & Front/Rear Ratio (`INPUT REAR`, `INPUT RATIO`).
    pub opt01_rear_inputs_ratio: bool,
}

impl Default for Fluke8508aOptions {
    fn default() -> Self {
        Self {
            opt01_rear_inputs_ratio: true,
        }
    }
}

impl Fluke8508aOptions {
    /// Parses a Fluke 8508A `*OPT?` reply (e.g., `"01"`, `"OPT01"`, `"REAR"`, or `"0"`).
    pub fn parse(reply: &str) -> Self {
        let up = reply.trim().to_ascii_uppercase();
        if up.is_empty() {
            return Self::default();
        }
        let tokens: Vec<&str> = up
            .split(|c: char| c == ',' || c.is_ascii_whitespace() || c == ';')
            .filter(|s| !s.is_empty())
            .collect();
        if tokens.iter().all(|t| *t == "0" || *t == "NONE") {
            return Self {
                opt01_rear_inputs_ratio: false,
            };
        }
        let has_opt01 = tokens.iter().any(|tok| {
            matches!(*tok, "01" | "1" | "OPT01" | "OPT1" | "REAR" | "RATIO")
                || tok.ends_with("01")
                || tok.contains("REAR")
        });
        Self {
            opt01_rear_inputs_ratio: has_opt01,
        }
    }
}

/// Returns the 2-series range table for `func`.
pub fn ranges_for_function(func: Fluke8508aFunction) -> &'static [(f64, &'static str)] {
    match func {
        Fluke8508aFunction::DcVolts => FLUKE8508A_DCV_RANGES_V,
        Fluke8508aFunction::AcVolts => FLUKE8508A_ACV_RANGES_V,
        Fluke8508aFunction::TrueOhms => FLUKE8508A_TRUE_OHM_RANGES,
        Fluke8508aFunction::Resistance2W
        | Fluke8508aFunction::Resistance4W
        | Fluke8508aFunction::LowCurrentOhms
        | Fluke8508aFunction::HighVoltageOhms
        | Fluke8508aFunction::PrtTemperature => FLUKE8508A_OHM_RANGES,
        Fluke8508aFunction::DcCurrent => FLUKE8508A_DCI_RANGES_A,
        Fluke8508aFunction::AcCurrent => FLUKE8508A_ACI_RANGES_A,
    }
}

/// Selects the lowest Fluke 8508A nominal 2-series range that covers `value.abs()`.
/// The `1000 V` DCV/ACV range covers up to `1050 V`; all other ranges cover up to their
/// nominal full-scale value (`200 mV`, `2 V`, `20 V`, `200 V`, `2 Ω`..`20 GΩ`, `200 µA`..`20 A`).
pub fn covering_8508a_range(func: Fluke8508aFunction, value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    let table = ranges_for_function(func);
    for &(rng, _) in table {
        let ceiling = match func {
            Fluke8508aFunction::DcVolts if (rng - 1000.0).abs() < 1e-6 => {
                FLUKE8508A_MAX_DCV_VOLTS * 1.0001
            }
            Fluke8508aFunction::AcVolts if (rng - 1000.0).abs() < 1e-6 => {
                FLUKE8508A_MAX_ACV_RMS_V * 1.0001
            }
            _ => rng * 1.0001,
        };
        if abs_v <= ceiling {
            return Some(rng);
        }
    }
    None
}

/// Human-readable range label for a Fluke 8508A range value.
pub fn format_8508a_range_label(func: Fluke8508aFunction, range: f64) -> String {
    for &(r, lbl) in ranges_for_function(func) {
        if (r - range).abs() <= r * 1e-6 {
            return lbl.to_string();
        }
    }
    format!("{range}")
}

/// Validates input protection limits for `func`, `magnitude`, and optional AC `freq_hz`.
pub fn validate_input_limits(
    func: Fluke8508aFunction,
    magnitude: f64,
    freq_hz: Option<f64>,
) -> Result<(), Fluke8508aError> {
    if !magnitude.is_finite() {
        return Err(Fluke8508aError::InvalidParameter(
            "non-finite measurement magnitude".into(),
        ));
    }
    let mag = magnitude.abs();
    match func {
        Fluke8508aFunction::DcVolts => {
            if mag > FLUKE8508A_MAX_DCV_VOLTS * 1.0001 {
                return Err(Fluke8508aError::InputLimitExceeded(format!(
                    "{mag} V exceeds Fluke 8508A ±{FLUKE8508A_MAX_DCV_VOLTS:.0} V DC input limit"
                )));
            }
        }
        Fluke8508aFunction::AcVolts => {
            if mag > FLUKE8508A_MAX_ACV_RMS_V * 1.0001 {
                return Err(Fluke8508aError::InputLimitExceeded(format!(
                    "{mag} V rms exceeds Fluke 8508A {FLUKE8508A_MAX_ACV_RMS_V:.0} V rms ACV limit"
                )));
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 {
                    return Err(Fluke8508aError::InvalidParameter(format!(
                        "invalid AC frequency {f}"
                    )));
                }
                if mag * f > FLUKE8508A_MAX_ACV_VOLT_HZ * 1.0001 {
                    return Err(Fluke8508aError::InputLimitExceeded(format!(
                        "{mag} V × {f} Hz = {:.2e} V·Hz exceeds Fluke 8508A {:.1e} V·Hz ceiling",
                        mag * f,
                        FLUKE8508A_MAX_ACV_VOLT_HZ
                    )));
                }
            }
        }
        Fluke8508aFunction::DcCurrent | Fluke8508aFunction::AcCurrent => {
            if mag > FLUKE8508A_MAX_CURRENT_A * 1.0001 {
                return Err(Fluke8508aError::InputLimitExceeded(format!(
                    "{mag} A exceeds Fluke 8508A {FLUKE8508A_MAX_CURRENT_A:.0} A current limit"
                )));
            }
        }
        Fluke8508aFunction::TrueOhms if mag > FLUKE8508A_MAX_TRUE_OHMS * 1.0001 => {
            return Err(Fluke8508aError::InvalidParameter(format!(
                "{mag} Ω exceeds Fluke 8508A True-Ohms range ceiling (20 kΩ range)"
            )));
        }
        _ => {}
    }
    Ok(())
}
