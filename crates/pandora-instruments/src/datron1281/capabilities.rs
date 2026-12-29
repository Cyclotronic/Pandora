//! Datron / Wavetek Model 1281 specifications, range tables, option decoders,
//! input terminal / ratio routing, and parameter limits.

use super::Datron1281Error;
use crate::CalFunction;
use serde::{Deserialize, Serialize};

/// Factory default IEEE-488 GPIB primary address for Datron / Wavetek 1281.
pub const DATRON1281_DEFAULT_GPIB_PAD: u8 = 16;

/// Maximum rated DC voltage input HI to LO (`±1000 V` DC).
pub const DATRON1281_MAX_DCV_VOLTS: f64 = 1000.0;

/// Maximum rated AC RMS voltage input HI to LO (`1000 V rms`, `1414 V peak`, `3×10^7 V·Hz`).
pub const DATRON1281_MAX_ACV_RMS_V: f64 = 1000.0;

/// Maximum rated AC voltage × frequency product (`3 × 10^7 V·Hz`).
pub const DATRON1281_MAX_ACV_VOLT_HZ: f64 = 3.0e7;

/// Maximum rated direct current input (`1 A` nominal range with 199% over-range = `1.99 A`, 2 A fused).
pub const DATRON1281_MAX_CURRENT_A: f64 = 1.99;

/// Maximum resistance range supporting True-Ohms (thermal EMF offset compensation).
pub const DATRON1281_MAX_TRUE_OHMS: f64 = 100e3;

/// Threshold above which an ASCII reading is treated as an instrument overload
/// (Datron 1281 returns `±199.999999E+33` / `±2e35`, SCPI `+9.9E37`, or `OVLD`).
pub const DATRON1281_OVERLOAD_THRESHOLD: f64 = 1.0e34;

/// Datron 1281 DC voltage ranges (`100 mV` through `1000 V`; 100% over-range except `1000 V`).
pub const DATRON1281_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Datron 1281 AC voltage ranges (`100 mV` through `1000 V`, Option 10).
pub const DATRON1281_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.1, "100 mV"),
    (1.0, "1 V"),
    (10.0, "10 V"),
    (100.0, "100 V"),
    (1000.0, "1000 V"),
];

/// Datron 1281 standard / 4-wire resistance ranges (`10 Ω` through `1 GΩ`, Option 20).
pub const DATRON1281_OHM_RANGES: &[(f64, &str)] = &[
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (10e3, "10 kΩ"),
    (100e3, "100 kΩ"),
    (1e6, "1 MΩ"),
    (10e6, "10 MΩ"),
    (100e6, "100 MΩ"),
    (1e9, "1 GΩ"),
];

/// Datron 1281 True-Ohms (offset-compensated) ranges (`10 Ω` through `100 kΩ`, Option 20).
pub const DATRON1281_TRUE_OHM_RANGES: &[(f64, &str)] = &[
    (10.0, "10 Ω"),
    (100.0, "100 Ω"),
    (1e3, "1 kΩ"),
    (10e3, "10 kΩ"),
    (100e3, "100 kΩ"),
];

/// Datron 1281 DC current ranges (`100 µA` through `1 A`, Options 20 & 30).
pub const DATRON1281_DCI_RANGES_A: &[(f64, &str)] = &[
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
];

/// Datron 1281 AC current ranges (`100 µA` through `1 A`, Options 10, 20 & 30).
pub const DATRON1281_ACI_RANGES_A: &[(f64, &str)] = &[
    (1e-4, "100 µA"),
    (1e-3, "1 mA"),
    (1e-2, "10 mA"),
    (1e-1, "100 mA"),
    (1.0, "1 A"),
];

/// Measurement functions supported by the Datron / Wavetek Model 1281.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281Function {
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

impl Datron1281Function {
    pub const fn command_root(self) -> &'static str {
        match self {
            Self::DcVolts => "DCV",
            Self::AcVolts => "ACV",
            Self::TrueOhms => "TRUE_OHMS",
            Self::HighVoltageOhms => "HI_OHMS",
            Self::Resistance2W | Self::Resistance4W | Self::LowCurrentOhms => "OHMS",
            Self::DcCurrent => "DCI",
            Self::AcCurrent => "ACI",
        }
    }

    pub const fn ohms_mode_modifier(self) -> Option<&'static str> {
        match self {
            Self::LowCurrentOhms => Some("LOI_ON"),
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
    /// DCV and standard/True Ohms reach 8½ digits (`RESL8`); High-Res ACV, DCI, and `HI_OHMS`
    /// reach 6½ digits (`RESL6`); ACI reaches 5½ digits (`RESL5`).
    pub const fn max_resolution(self) -> Datron1281Resolution {
        match self {
            Self::AcCurrent => Datron1281Resolution::Res5_5,
            Self::AcVolts | Self::DcCurrent | Self::HighVoltageOhms => Datron1281Resolution::Res6_5,
            _ => Datron1281Resolution::Res8_5,
        }
    }
}

/// Datron 1281 measurement resolution (`RESL4` = 4½ digits through `RESL8` = 8½ digits).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281Resolution {
    Res4_5,
    Res5_5,
    Res6_5,
    Res7_5,
    #[default]
    Res8_5,
}

impl Datron1281Resolution {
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

/// Datron 1281 front / rear input terminal & dual-channel ratio selection (`INPUT ...`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281InputTerminal {
    /// Front binding posts (`INPUT FRONT`).
    #[default]
    Front,
    /// Rear Input Channel A (`INPUT CH_A`).
    RearChA,
    /// Rear Input Channel B (`INPUT CH_B`).
    RearChB,
    /// Rear dual-channel ratio `A / B` (`INPUT DIV_B`).
    RatioADivB,
    /// Rear dual-channel difference `A - B` (`INPUT SUB_B`).
    DiffASubB,
    /// Rear dual-channel normalized deviation `(A - B) / B` (`INPUT DEVTN`).
    DeviationABDivB,
    /// All input relays isolated (`INPUT OFF`).
    Off,
}

impl Datron1281InputTerminal {
    pub const ALL: [Self; 7] = [
        Self::Front,
        Self::RearChA,
        Self::RearChB,
        Self::RatioADivB,
        Self::DiffASubB,
        Self::DeviationABDivB,
        Self::Off,
    ];

    pub const fn command_arg(self) -> &'static str {
        match self {
            Self::Front => "FRONT",
            Self::RearChA => "CH_A",
            Self::RearChB => "CH_B",
            Self::RatioADivB => "DIV_B",
            Self::DiffASubB => "SUB_B",
            Self::DeviationABDivB => "DEVTN",
            Self::Off => "OFF",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Front => "Front Terminals",
            Self::RearChA => "Rear Ch A",
            Self::RearChB => "Rear Ch B",
            Self::RatioADivB => "Ratio A/B (Rear)",
            Self::DiffASubB => "Diff A-B (Rear)",
            Self::DeviationABDivB => "Dev (A-B)/B (Rear)",
            Self::Off => "Isolated (OFF)",
        }
    }

    pub const fn uses_rear_inputs(self) -> bool {
        matches!(
            self,
            Self::RearChA
                | Self::RearChB
                | Self::RatioADivB
                | Self::DiffASubB
                | Self::DeviationABDivB
        )
    }

    pub const fn is_ratio_mode(self) -> bool {
        matches!(
            self,
            Self::RatioADivB | Self::DiffASubB | Self::DeviationABDivB
        )
    }

    pub fn from_reply(reply: &str) -> Option<Self> {
        let up = reply.trim().to_ascii_uppercase();
        if up.contains("DIV_B") || up.contains("A/B") || up.contains("RATIO") {
            Some(Self::RatioADivB)
        } else if up.contains("SUB_B") || up.contains("A-B") {
            Some(Self::DiffASubB)
        } else if up.contains("DEVTN") || up.contains("AB/B") {
            Some(Self::DeviationABDivB)
        } else if up.contains("CH_A") || up == "REAR_A" || up == "A" {
            Some(Self::RearChA)
        } else if up.contains("CH_B") || up == "REAR_B" || up == "B" {
            Some(Self::RearChB)
        } else if up.contains("OFF") || up.contains("ISOL") {
            Some(Self::Off)
        } else if up.contains("FRONT") || up.contains("FRNT") {
            Some(Self::Front)
        } else {
            None
        }
    }
}

/// AC signal coupling mode on Datron 1281 (`ACCP` = AC-coupled, `DCCP` = DC-coupled RMS).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281Coupling {
    #[default]
    AcCoupled,
    DcCoupled,
}

impl Datron1281Coupling {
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
pub enum Datron1281AcFilterBand {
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

impl Datron1281AcFilterBand {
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

    /// Resolves `Auto` to a concrete Datron 1281 filter token based on signal frequency.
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

/// Guard connection mode (`GUARD LCL` = Internal/Local Guard, `GUARD REM` = External/Remote Guard).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Datron1281GuardMode {
    #[default]
    Internal,
    External,
}

impl Datron1281GuardMode {
    pub const fn command_token(self) -> &'static str {
        match self {
            Self::Internal => "GUARD LCL",
            Self::External => "GUARD REM",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Internal => "Internal Guard (GUARD LCL)",
            Self::External => "External Guard (GUARD REM)",
        }
    }
}

/// Parsed `*IDN?` identity for a Datron / Wavetek 1281.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Datron1281Identity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware: String,
    pub raw: String,
}

/// Installed hardware options decoded from `*OPT?`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Datron1281Options {
    /// Option 10: True-RMS AC Voltage (`ACV`) converter.
    pub opt10_acv: bool,
    /// Option 20: Resistance (`OHMS`, `TRUE_OHMS`, `LOI_OHMS`, `HV_OHMS`).
    pub opt20_ohms: bool,
    /// Option 30: DC & AC Current (`DCI`, `ACI`).
    pub opt30_current: bool,
    /// Option 40 / Rear-Input Hardware: Dual rear channels (`CH_A`, `CH_B`, `DIV_B` ratio).
    pub rear_inputs_ratio: bool,
}

impl Default for Datron1281Options {
    fn default() -> Self {
        Self {
            opt10_acv: true,
            opt20_ohms: true,
            opt30_current: true,
            rear_inputs_ratio: true,
        }
    }
}

impl Datron1281Options {
    /// Parses a Datron 1281 `*OPT?` reply.
    ///
    /// Supports both the standard IEEE-488.2 7-flag positional format
    /// (`x1,x2,x3,x4,x5,x6,x7` where `x1`=AC Opt 10, `x2`=Current Opt 30,
    /// `x3`=Ohms Opt 20, `x4`=Rear/Ratio, e.g. `"1,1,1,1,0,0,0"`) and
    /// fallback named/numbered option tokens (`"10,20,30,40"`, `"OPT10,..."`, or `"0"`).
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
                rear_inputs_ratio: false,
            };
        }
        // Standard Datron 1281 *OPT? returns 7 positional 0/1 flags:
        // x1=AC (Opt 10), x2=Current (Opt 30), x3=Ohms (Opt 20), x4=Rear/Ratio.
        if tokens.len() >= 4 && tokens.iter().all(|t| *t == "0" || *t == "1") {
            return Self {
                opt10_acv: tokens[0] == "1",
                opt30_current: tokens[1] == "1",
                opt20_ohms: tokens[2] == "1",
                rear_inputs_ratio: tokens[3] == "1",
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
            rear_inputs_ratio: has(&["40", "OPT40", "01", "OPT01", "REAR", "RATIO"]),
        }
    }
}

/// Returns the range table for `func`.
pub fn ranges_for_function(func: Datron1281Function) -> &'static [(f64, &'static str)] {
    match func {
        Datron1281Function::DcVolts => DATRON1281_DCV_RANGES_V,
        Datron1281Function::AcVolts => DATRON1281_ACV_RANGES_V,
        Datron1281Function::TrueOhms => DATRON1281_TRUE_OHM_RANGES,
        Datron1281Function::Resistance2W
        | Datron1281Function::Resistance4W
        | Datron1281Function::LowCurrentOhms
        | Datron1281Function::HighVoltageOhms => DATRON1281_OHM_RANGES,
        Datron1281Function::DcCurrent => DATRON1281_DCI_RANGES_A,
        Datron1281Function::AcCurrent => DATRON1281_ACI_RANGES_A,
    }
}

/// Selects the lowest Datron 1281 nominal range that covers `value.abs()`.
/// Datron 1281 has 199% nominal over-range on all ranges including the `1 A` current range
/// (up to `1.99 A`), except `1000 V` DCV/ACV and `1 GΩ` top ranges (`<= range`).
pub fn covering_1281_range(func: Datron1281Function, value: f64) -> Option<f64> {
    if !value.is_finite() {
        return None;
    }
    let abs_v = value.abs();
    let table = ranges_for_function(func);
    let last_idx = table.len().saturating_sub(1);
    let top_has_overrange = matches!(
        func,
        Datron1281Function::DcCurrent | Datron1281Function::AcCurrent
    );
    for (idx, &(rng, _)) in table.iter().enumerate() {
        let ceiling = if idx == last_idx && !top_has_overrange {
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

/// Human-readable range label for a Datron 1281 range value.
pub fn format_1281_range_label(func: Datron1281Function, range: f64) -> String {
    for &(r, lbl) in ranges_for_function(func) {
        if (r - range).abs() <= r * 1e-6 {
            return lbl.to_string();
        }
    }
    format!("{range}")
}

/// Validates input protection limits for `func`, `magnitude`, and optional AC `freq_hz`.
pub fn validate_input_limits(
    func: Datron1281Function,
    magnitude: f64,
    freq_hz: Option<f64>,
) -> Result<(), Datron1281Error> {
    if !magnitude.is_finite() {
        return Err(Datron1281Error::InvalidParameter(
            "non-finite measurement magnitude".into(),
        ));
    }
    let mag = magnitude.abs();
    match func {
        Datron1281Function::DcVolts => {
            if mag > DATRON1281_MAX_DCV_VOLTS * 1.0001 {
                return Err(Datron1281Error::InputLimitExceeded(format!(
                    "{mag} V exceeds Datron 1281 ±{DATRON1281_MAX_DCV_VOLTS:.0} V DC input limit"
                )));
            }
        }
        Datron1281Function::AcVolts => {
            if mag > DATRON1281_MAX_ACV_RMS_V * 1.0001 {
                return Err(Datron1281Error::InputLimitExceeded(format!(
                    "{mag} V rms exceeds Datron 1281 {DATRON1281_MAX_ACV_RMS_V:.0} V rms ACV limit"
                )));
            }
            if let Some(f) = freq_hz {
                if !f.is_finite() || f <= 0.0 {
                    return Err(Datron1281Error::InvalidParameter(format!(
                        "invalid AC frequency {f}"
                    )));
                }
                if mag * f > DATRON1281_MAX_ACV_VOLT_HZ * 1.0001 {
                    return Err(Datron1281Error::InputLimitExceeded(format!(
                        "{mag} V × {f} Hz = {:.2e} V·Hz exceeds Datron 1281 {:.1e} V·Hz ceiling",
                        mag * f,
                        DATRON1281_MAX_ACV_VOLT_HZ
                    )));
                }
            }
        }
        Datron1281Function::DcCurrent | Datron1281Function::AcCurrent => {
            if mag > DATRON1281_MAX_CURRENT_A * 1.0001 {
                return Err(Datron1281Error::InputLimitExceeded(format!(
                    "{mag} A exceeds Datron 1281 {DATRON1281_MAX_CURRENT_A:.2} A direct current limit (1 A range, 199% over-range)"
                )));
            }
        }
        Datron1281Function::TrueOhms if mag > DATRON1281_MAX_TRUE_OHMS * 2.0 => {
            return Err(Datron1281Error::InvalidParameter(format!(
                "{mag} Ω exceeds Datron 1281 True-Ohms range ceiling (100 kΩ range)"
            )));
        }
        _ => {}
    }
    Ok(())
}
