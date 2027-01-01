//! Datron / Wavetek Model 4950 Multifunction Transfer Standard specifications,
//! range tables, option decoders, Model 4953 10 A shunt gating, and parameter limits.

use super::Datron4950Error;
use crate::CalFunction;
use serde::{Deserialize, Serialize};

/// Factory default IEEE-488 GPIB primary address for Datron / Wavetek 4950.
pub const DATRON4950_DEFAULT_GPIB_PAD: u8 = 16;

/// Maximum rated DC voltage input HI to LO (`±1000 V` DC).
pub const DATRON4950_MAX_DCV_VOLTS: f64 = 1000.0;

/// Maximum rated AC RMS voltage input HI to LO (`1000 V rms`, `1414 V peak`, `2×10^7 V·Hz`).
pub const DATRON4950_MAX_ACV_RMS_V: f64 = 1000.0;

/// Maximum rated AC voltage × frequency product (`2 × 10^7 V·Hz`).
pub const DATRON4950_MAX_ACV_VOLT_HZ: f64 = 2.0e7;

/// Maximum rated internal direct / AC current input (`1 A` without Model 4953 external shunt).
pub const DATRON4950_MAX_INTERNAL_CURRENT_A: f64 = 1.0;

/// Maximum rated direct / AC current input with companion Model 4953 external 10 A current shunt.
pub const DATRON4950_MAX_CURRENT_WITH_4953_A: f64 = 10.0;

/// Maximum resistance range supporting True-Ohms (thermal EMF offset compensation).
pub const DATRON4950_MAX_TRUE_OHMS: f64 = 10e3;

/// Threshold above which an ASCII reading is treated as an instrument overload
/// (Datron 4950 returns `±199.999999E+33` / `±2e35`, SCPI `+9.9E37`, or `OVLD`).
pub const DATRON4950_OVERLOAD_THRESHOLD: f64 = 1.0e34;

/// Datron 4950 DC voltage ranges (`100 mV` through `1000 V`).
pub const DATRON4950_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Datron 4950 AC voltage ranges (`1 mV` through `1000 V`, `10 Hz`–`1 MHz`).
pub const DATRON4950_ACV_RANGES_V: &[(f64, &str)] = &[
    (1e-3, "1 mV"),
    (1e-2, "10 mV"),
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Datron 4950 standard / 4-wire resistance ranges (`1 Ω` through `100 MΩ`).
pub const DATRON4950_OHM_RANGES: &[(f64, &str)] = &[
    (1.0, "1 Ω"),
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (10e3, "10 kΩ"),
    (100e3, "100 kΩ"),
    (1e6, "1 MΩ"),
    (10e6, "10 MΩ"),
    (100e6, "100 MΩ"),
];

/// Datron 4950 True-Ohms (offset-compensated) ranges (`1 Ω` through `10 kΩ`).
pub const DATRON4950_TRUE_OHM_RANGES: &[(f64, &str)] = &[
    (1.0, "1 Ω"),
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (10e3, "10 kΩ"),
];

/// Datron 4950 DC current ranges (`100 µA` through `1 A` internal, `10 A` with Model 4953 shunt).
pub const DATRON4950_DCI_RANGES_A: &[(f64, &str)] = &[
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
    (10.0, "10 A (4953)"),
];

/// Datron 4950 AC current ranges (`100 µA` through `1 A` internal, `10 A` with Model 4953 shunt).
pub const DATRON4950_ACI_RANGES_A: &[(f64, &str)] = &[
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
    (10.0, "10 A (4953)"),
];

/// Measurement functions supported by the Datron / Wavetek Model 4950.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron4950Function {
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
}

impl Datron4950Function {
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
    pub const fn max_resolution(self) -> Datron4950Resolution {
        match self {
            Self::AcVolts | Self::AcCurrent => Datron4950Resolution::Res6_5,
            Self::DcCurrent => Datron4950Resolution::Res7_5,
            _ => Datron4950Resolution::Res8_5,
        }
    }
}

/// Datron 4950 measurement resolution (`RESL4` = 4½ digits through `RESL8` = 8½ digits).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Datron4950Resolution {
    Res4_5,
    Res5_5,
    Res6_5,
    Res7_5,
    #[default]
    Res8_5,
}

impl Datron4950Resolution {
    pub const ALL: [Self; 5] = [
        Self::Res4_5,
        Self::Res5_5,
        Self::Res6_5,
        Self::Res7_5,
        Self::Res8_5,
    ];

    pub const fn command_token(self) -> &'static str {
        match self {
            Self::Res4_5 => "RESL4",
            Self::Res5_5 => "RESL5",
            Self::Res6_5 => "RESL6",
            Self::Res7_5 => "RESL7",
            Self::Res8_5 => "RESL8",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Res4_5 => "4½ digits (RESL4)",
            Self::Res5_5 => "5½ digits (RESL5)",
            Self::Res6_5 => "6½ digits (RESL6)",
            Self::Res7_5 => "7½ digits (RESL7)",
            Self::Res8_5 => "8½ digits (RESL8)",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Res4_5 => "4.5d",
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
            (Self::Res8_5 | Self::Res7_5 | Self::Res6_5 | Self::Res5_5, Self::Res4_5) => {
                Self::Res4_5
            }
            _ => self,
        }
    }
}

/// Datron 4950 front / rear input terminal selection (`INPUT FRONT`, `INPUT REAR`, `INPUT OFF`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron4950InputTerminal {
    /// Front binding posts (`INPUT FRONT`).
    #[default]
    Front,
    /// Rear input terminals (`INPUT REAR`).
    Rear,
    /// All input relays isolated (`INPUT OFF`).
    Off,
}

impl Datron4950InputTerminal {
    pub const ALL: [Self; 3] = [Self::Front, Self::Rear, Self::Off];

    pub const fn command_arg(self) -> &'static str {
        match self {
            Self::Front => "FRONT",
            Self::Rear => "REAR",
            Self::Off => "OFF",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "Front Terminals",
            Self::Rear => "Rear Terminals",
            Self::Off => "Isolated (OFF)",
        }
    }

    pub const fn uses_rear_inputs(self) -> bool {
        matches!(self, Self::Rear)
    }

    pub fn from_reply(reply: &str) -> Option<Self> {
        let up = reply.trim().to_ascii_uppercase();
        if up.contains("REAR") {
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

/// AC signal coupling mode on Datron 4950 (`ACCP` = AC-coupled, `DCCP` = DC-coupled RMS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron4950Coupling {
    #[default]
    AcCoupled,
    DcCoupled,
}

impl Datron4950Coupling {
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
pub enum Datron4950AcFilterBand {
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

impl Datron4950AcFilterBand {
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

    /// Resolves `Auto` to a concrete Datron 4950 filter token based on signal frequency.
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
pub enum Datron4950GuardMode {
    #[default]
    Internal,
    External,
}

impl Datron4950GuardMode {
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

/// Parsed `*IDN?` identity for a Datron / Wavetek 4950.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Datron4950Identity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub raw: String,
}

/// Installed hardware options decoded from `*OPT?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Datron4950Options {
    /// Option 10: True-RMS AC Voltage (`ACV`) transfer converter.
    pub opt10_acv: bool,
    /// Option 20: Resistance (`OHMS`, `TRUE_OHMS`, `LOI_OHMS`, `HV_OHMS`) transfer converter.
    pub opt20_ohms: bool,
    /// Option 30: DC & AC Current (`DCI`, `ACI`) transfer converter.
    pub opt30_current: bool,
    /// Option 40: Rear Input Terminals (`INPUT REAR`).
    pub opt40_rear_inputs: bool,
}

impl Default for Datron4950Options {
    fn default() -> Self {
        Self {
            opt10_acv: true,
            opt20_ohms: true,
            opt30_current: true,
            opt40_rear_inputs: true,
        }
    }
}

impl Datron4950Options {
    /// Parses a Datron / Wavetek 4950 `*OPT?` reply (e.g., `"10,20,30,40"`, `"OPT10,OPT20,OPT30"`, or `"0"`).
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
                opt10_acv: false,
                opt20_ohms: false,
                opt30_current: false,
                opt40_rear_inputs: false,
            };
        }
        let has = |keys: &[&str]| {
            tokens
                .iter()
                .any(|tok| keys.iter().any(|k| tok == k || tok.ends_with(k)))
        };
        Self {
            opt10_acv: has(&["10", "OPT10", "ACV", "AC"]),
            opt20_ohms: has(&["20", "OPT20", "OHMS", "RES"]),
            opt30_current: has(&["30", "OPT30", "CURR", "DCI", "ACI"]),
            opt40_rear_inputs: has(&["40", "OPT40", "01", "OPT01", "REAR"]),
        }
    }
}

/// Returns the range table for `func`.
pub fn ranges_for_function(func: Datron4950Function) -> &'static [(f64, &'static str)] {
    match func {
        Datron4950Function::DcVolts => DATRON4950_DCV_RANGES_V,
        Datron4950Function::AcVolts => DATRON4950_ACV_RANGES_V,
        Datron4950Function::TrueOhms => DATRON4950_TRUE_OHM_RANGES,
        Datron4950Function::Resistance2W
        | Datron4950Function::Resistance4W
        | Datron4950Function::LowCurrentOhms
        | Datron4950Function::HighVoltageOhms => DATRON4950_OHM_RANGES,
        Datron4950Function::DcCurrent => DATRON4950_DCI_RANGES_A,
        Datron4950Function::AcCurrent => DATRON4950_ACI_RANGES_A,
    }
}

/// Selects the lowest Datron 4950 nominal range that covers `value.abs()`.
/// Uses 100% over-range on intermediate ranges and nominal ceiling on the top range.
pub fn covering_4950_range(func: Datron4950Function, value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    let table = ranges_for_function(func);
    let last_idx = table.len().saturating_sub(1);
    for (idx, &(rng, _)) in table.iter().enumerate() {
        let ceiling = if idx == last_idx {
            rng * 1.0001
        } else {
            rng * 1.999
        };
        if abs_v <= ceiling {
            return Some(rng);
        }
    }
    None
}

/// Human-readable range label for a Datron 4950 range value.
pub fn format_4950_range_label(func: Datron4950Function, range: f64) -> String {
    for &(r, lbl) in ranges_for_function(func) {
        if (r - range).abs() <= r * 1e-6 {
            return lbl.to_string();
        }
    }
    format!("{range}")
}

/// Validates input protection limits for `func`, `magnitude`, optional AC `freq_hz`,
/// and whether the companion Model 4953 external 10 A current shunt is enabled.
pub fn validate_input_limits(
    func: Datron4950Function,
    magnitude: f64,
    freq_hz: Option<f64>,
    shunt_4953_enabled: bool,
) -> Result<(), Datron4950Error> {
    if !magnitude.is_finite() {
        return Err(Datron4950Error::InvalidParameter(
            "non-finite measurement magnitude".into(),
        ));
    }
    let mag = magnitude.abs();
    match func {
        Datron4950Function::DcVolts => {
            if mag > DATRON4950_MAX_DCV_VOLTS * 1.0001 {
                return Err(Datron4950Error::InputLimitExceeded(format!(
                    "{mag} V exceeds Datron 4950 ±{DATRON4950_MAX_DCV_VOLTS:.0} V DC input limit"
                )));
            }
        }
        Datron4950Function::AcVolts => {
            if mag > DATRON4950_MAX_ACV_RMS_V * 1.0001 {
                return Err(Datron4950Error::InputLimitExceeded(format!(
                    "{mag} V rms exceeds Datron 4950 {DATRON4950_MAX_ACV_RMS_V:.0} V rms ACV limit"
                )));
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 {
                    return Err(Datron4950Error::InvalidParameter(format!(
                        "invalid AC frequency {f}"
                    )));
                }
                if mag * f > DATRON4950_MAX_ACV_VOLT_HZ * 1.0001 {
                    return Err(Datron4950Error::InputLimitExceeded(format!(
                        "{mag} V × {f} Hz = {:.2e} V·Hz exceeds Datron 4950 {:.1e} V·Hz ceiling",
                        mag * f,
                        DATRON4950_MAX_ACV_VOLT_HZ
                    )));
                }
            }
        }
        Datron4950Function::DcCurrent | Datron4950Function::AcCurrent => {
            let max_i = if shunt_4953_enabled {
                DATRON4950_MAX_CURRENT_WITH_4953_A
            } else {
                DATRON4950_MAX_INTERNAL_CURRENT_A
            };
            if mag > max_i * 1.0001 {
                let hint = if shunt_4953_enabled {
                    format!("{DATRON4950_MAX_CURRENT_WITH_4953_A:.0} A Model 4953 shunt ceiling")
                } else {
                    format!(
                        "{DATRON4950_MAX_INTERNAL_CURRENT_A:.0} A internal shunt limit (enable Model 4953 shunt for up to 10 A)"
                    )
                };
                return Err(Datron4950Error::InputLimitExceeded(format!(
                    "{mag} A exceeds Datron 4950 {hint}"
                )));
            }
        }
        Datron4950Function::TrueOhms if mag > DATRON4950_MAX_TRUE_OHMS * 2.0 => {
            return Err(Datron4950Error::InvalidParameter(format!(
                "{mag} Ω exceeds Datron 4950 True-Ohms range ceiling (10 kΩ range)"
            )));
        }
        _ => {}
    }
    Ok(())
}
