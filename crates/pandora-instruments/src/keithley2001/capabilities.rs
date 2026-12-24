//! Keithley Model 2001 specifications, range tables, option decoders, Keithley 1801
//! Nanovolt Preamp capability definitions, and parameter limits verified against
//! `SPEC-2001`, Operator's Manual `2001-900-00`, and Model 1801 Instruction Manual.

use super::Keithley2001Error;
use crate::CalFunction;
use serde::{Deserialize, Serialize};

/// Factory default IEEE-488 GPIB primary address for Keithley Model 2001 (`2001-900-00`).
pub const KEITHLEY2001_DEFAULT_GPIB_PAD: u8 = 16;

/// Maximum rated peak DC voltage HI to LO (`SPEC-2001`: `±1100 V` peak).
pub const KEITHLEY2001_MAX_DCV_PEAK_V: f64 = 1100.0;

/// Maximum rated AC RMS voltage HI to LO (`SPEC-2001`: `750 V rms`, `1100 V peak`, `2×10^7 V·Hz`).
pub const KEITHLEY2001_MAX_ACV_RMS_V: f64 = 750.0;

/// Maximum rated direct/alternating current input (`SPEC-2001`: `2 A, ±250 V` fused).
pub const KEITHLEY2001_MAX_CURRENT_A: f64 = 2.0;

/// Maximum rated DC voltage when the Keithley 1801 Nanovolt Preamp is active (`2 mV` range, `±2.1 mV` FS).
pub const KEITHLEY1801_MAX_DCV_V: f64 = 2.1e-3;

/// Maximum rated AC RMS voltage when the Keithley 1801 Nanovolt Preamp is active (`500 µV` RMS).
pub const KEITHLEY1801_MAX_ACV_RMS_V: f64 = 500e-6;

/// Valid integration period bounds in Power Line Cycles (`2001-900-00`: `0.01` to `10.0`).
pub const KEITHLEY2001_MIN_NPLC: f64 = 0.01;
pub const KEITHLEY2001_MAX_NPLC: f64 = 10.0;

/// Valid display resolution digits (`4` = 3½ digits through `8` = 7½ digits).
pub const KEITHLEY2001_MIN_DIGITS: u8 = 4;
pub const KEITHLEY2001_MAX_DIGITS: u8 = 8;

/// Digital filter reading count bounds (`1` to `100`).
pub const KEITHLEY2001_MIN_FILTER_COUNT: u16 = 1;
pub const KEITHLEY2001_MAX_FILTER_COUNT: u16 = 100;

/// Threshold above which an ASCII reading (`+9.9E37`) is treated as an instrument overflow.
pub const KEITHLEY2001_OVERLOAD_THRESHOLD: f64 = 9.89e37;

/// Maximum resistance range supporting offset-compensated ohms (`OCOMpensated ON`) on Model 2001.
pub const KEITHLEY2001_MAX_OCOMP_OHMS: f64 = 20e3;

/// Recommended Keithley 1801 Nanovolt Preamp thermal warmup period before adjustment (15 minutes).
pub const KEITHLEY1801_WARMUP_SECS: u64 = 900;

/// Typical AC self-adjustment timeout (`:CAL:UNPR:ACC`).
pub const KEITHLEY2001_CAL_AC_SELF_TIMEOUT_SECS: u64 = 600;

/// Base Keithley 2001 DC voltage (`VOLT:DC`) ranges (`200 mV` through `1000 V`, `SPEC-2001`).
pub const KEITHLEY2001_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.2, "200 mV"),
    (2.0, "2 V"),
    (20.0, "20 V"),
    (200.0, "200 V"),
    (1000.0, "1000 V"),
];

/// Extended Keithley 1801 Nanovolt Preamp DC voltage ranges (`20 µV` through `2 mV`, B-firmware only).
pub const KEITHLEY1801_DCV_RANGES_V: &[(f64, &str)] = &[
    (20e-6, "20 µV (1801)"),
    (200e-6, "200 µV (1801)"),
    (2e-3, "2 mV (1801)"),
];

/// Base Keithley 2001 AC voltage (`VOLT:AC`) ranges (`200 mV` through `750 V`, `SPEC-2001`).
pub const KEITHLEY2001_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.2, "200 mV"),
    (2.0, "2 V"),
    (20.0, "20 V"),
    (200.0, "200 V"),
    (750.0, "750 V"),
];

/// Extended Keithley 1801 Nanovolt Preamp low-frequency AC voltage range (`500 µV`, 1–100 Hz).
pub const KEITHLEY1801_ACV_RANGES_V: &[(f64, &str)] = &[(500e-6, "500 µV (1801)")];

/// Base Keithley 2001 DC current (`CURR:DC`) ranges (`200 µA` through `2 A`, `SPEC-2001`).
pub const KEITHLEY2001_DCI_RANGES_A: &[(f64, &str)] = &[
    (2e-4, "200 µA"),
    (2e-3, "2 mA"),
    (2e-2, "20 mA"),
    (2e-1, "200 mA"),
    (2.0, "2 A"),
];

/// Base Keithley 2001 AC current (`CURR:AC`) ranges (`200 µA` through `2 A`, `SPEC-2001`).
pub const KEITHLEY2001_ACI_RANGES_A: &[(f64, &str)] = &[
    (2e-4, "200 µA"),
    (2e-3, "2 mA"),
    (2e-2, "20 mA"),
    (2e-1, "200 mA"),
    (2.0, "2 A"),
];

/// Base Keithley 2001 2-wire resistance (`RES`) ranges (`20 Ω` through `1 GΩ`, `SPEC-2001`).
pub const KEITHLEY2001_OHM2W_RANGES: &[(f64, &str)] = &[
    (20.0, "20 Ω"),
    (200.0, "200 Ω"),
    (2e3, "2 kΩ"),
    (20e3, "20 kΩ"),
    (200e3, "200 kΩ"),
    (2e6, "2 MΩ"),
    (20e6, "20 MΩ"),
    (200e6, "200 MΩ"),
    (1e9, "1 GΩ"),
];

/// Base Keithley 2001 4-wire resistance (`FRES`) ranges (`20 Ω` through `2 MΩ`, `SPEC-2001`).
pub const KEITHLEY2001_OHM4W_RANGES: &[(f64, &str)] = &[
    (20.0, "20 Ω"),
    (200.0, "200 Ω"),
    (2e3, "2 kΩ"),
    (20e3, "20 kΩ"),
    (200e3, "200 kΩ"),
    (2e6, "2 MΩ"),
];

/// Extended Keithley 1801 Nanovolt Preamp 4-wire resistance ranges (`2 mΩ` through `200 Ω`).
pub const KEITHLEY1801_OHM4W_RANGES: &[(f64, &str)] = &[
    (2e-3, "2 mΩ (1801)"),
    (20e-3, "20 mΩ (1801)"),
    (200e-3, "200 mΩ (1801)"),
    (2.0, "2 Ω (1801)"),
    (20.0, "20 Ω (1801)"),
    (200.0, "200 Ω (1801)"),
];

/// Installed memory option reported in field 1 of `*OPT?`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001MemoryOption {
    /// Standard 8 kB volatile buffer, 1 non-volatile setup (`*SAV 0`).
    #[default]
    Standard8k,
    /// `2001/MEM1`: 32 kB non-volatile buffer, 5 non-volatile setups (`*SAV 0..4`).
    Mem1_32k,
    /// `2001/MEM2`: 128 kB non-volatile buffer, 10 non-volatile setups (`*SAV 0..9`).
    Mem2_128k,
}

impl Keithley2001MemoryOption {
    pub fn from_opt_field(field: &str) -> Self {
        match field.trim().to_ascii_uppercase().as_str() {
            "MEM1" => Self::Mem1_32k,
            "MEM2" => Self::Mem2_128k,
            _ => Self::Standard8k,
        }
    }

    pub const fn max_setup_slots(self) -> u8 {
        match self {
            Self::Standard8k => 1,
            Self::Mem1_32k => 5,
            Self::Mem2_128k => 10,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard8k => "STD (8 kB volatile, 1 setup)",
            Self::Mem1_32k => "MEM1 (32 kB NV, 5 setups)",
            Self::Mem2_128k => "MEM2 (128 kB NV, 10 setups)",
        }
    }
}

/// Installed rear-slot option reported in field 2 of `*OPT?`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001SlotOption {
    #[default]
    None,
    /// Keithley Model 1801 Nanovolt Preamp Option (requires Model 2001 B-series firmware).
    Model1801Preamp,
    /// Any other installed rear-slot card reported by `*OPT?`.
    Other(String),
}

impl Keithley2001SlotOption {
    pub fn from_opt_field(field: &str) -> Self {
        let trimmed = field.trim();
        let up = trimmed.to_ascii_uppercase();
        if up.is_empty() || up == "0" || up == "NONE" {
            Self::None
        } else if up.contains("1801") || up.contains("PREAMP") {
            Self::Model1801Preamp
        } else {
            Self::Other(trimmed.to_string())
        }
    }

    pub fn is_1801_preamp(&self) -> bool {
        matches!(self, Self::Model1801Preamp)
    }

    pub fn label(&self) -> String {
        match self {
            Self::None => "None".to_string(),
            Self::Model1801Preamp => "Model 1801 Nanovolt Preamp".to_string(),
            Self::Other(s) => s.clone(),
        }
    }
}

/// Decoded hardware options returned by `*OPT?` (`<memory>,<slot_option>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2001Options {
    pub memory: Keithley2001MemoryOption,
    pub slot_option: Keithley2001SlotOption,
    pub raw_opt: String,
}

impl Keithley2001Options {
    /// Parses a Keithley 2001 `*OPT?` reply such as `"0, 0"`, `"MEM1, 1801"`, or `"MEM2, 0"`.
    pub fn parse_opt_reply(raw: &str) -> Self {
        let trimmed = raw.trim();
        let mut parts = trimmed.split(',');
        let mem_field = parts.next().unwrap_or("0");
        let slot_field = parts.next().unwrap_or("0");
        Self {
            memory: Keithley2001MemoryOption::from_opt_field(mem_field),
            slot_option: Keithley2001SlotOption::from_opt_field(slot_field),
            raw_opt: trimmed.to_string(),
        }
    }

    pub fn has_1801_preamp(&self) -> bool {
        self.slot_option.is_1801_preamp()
    }
}

/// Primary measurement functions supported by the Keithley 2001 `:SENSe:FUNCtion` subsystem.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001Function {
    #[default]
    DcVolts,
    AcVolts,
    DcCurrent,
    AcCurrent,
    Resistance2W,
    Resistance4W,
    Frequency,
    Temperature,
}

impl Keithley2001Function {
    pub const fn scpi_func_name(self) -> &'static str {
        match self {
            Self::DcVolts => "VOLT:DC",
            Self::AcVolts => "VOLT:AC",
            Self::DcCurrent => "CURR:DC",
            Self::AcCurrent => "CURR:AC",
            Self::Resistance2W => "RES",
            Self::Resistance4W => "FRES",
            Self::Frequency => "FREQ",
            Self::Temperature => "TEMP",
        }
    }

    pub const fn scpi_sense_prefix(self) -> &'static str {
        match self {
            Self::DcVolts => "VOLT:DC",
            Self::AcVolts => "VOLT:AC",
            Self::DcCurrent => "CURR:DC",
            Self::AcCurrent => "CURR:AC",
            Self::Resistance2W => "RES",
            Self::Resistance4W => "FRES",
            Self::Frequency => "FREQ",
            Self::Temperature => "TEMP",
        }
    }

    pub const fn unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Resistance2W | Self::Resistance4W => "Ω",
            Self::Frequency => "Hz",
            Self::Temperature => "°C",
        }
    }

    pub const fn supports_nplc_and_filter(self) -> bool {
        !matches!(self, Self::Frequency)
    }

    pub const fn supports_manual_range(self) -> bool {
        !matches!(self, Self::Frequency | Self::Temperature)
    }

    pub const fn supports_ocomp(self) -> bool {
        matches!(self, Self::Resistance2W | Self::Resistance4W)
    }

    pub const fn supports_1801_preamp(self) -> bool {
        matches!(
            self,
            Self::DcVolts | Self::AcVolts | Self::Resistance4W | Self::Temperature
        )
    }

    pub fn from_scpi_reply(raw: &str) -> Option<Self> {
        let cleaned = raw
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .to_ascii_uppercase();
        match cleaned.as_str() {
            "VOLT:DC" | "VOLTAGE:DC" | "VOLT" | "VOLTAGE" => Some(Self::DcVolts),
            "VOLT:AC" | "VOLTAGE:AC" => Some(Self::AcVolts),
            "CURR:DC" | "CURRENT:DC" | "CURR" | "CURRENT" => Some(Self::DcCurrent),
            "CURR:AC" | "CURRENT:AC" => Some(Self::AcCurrent),
            "RES" | "RESISTANCE" => Some(Self::Resistance2W),
            "FRES" | "FRESISTANCE" => Some(Self::Resistance4W),
            "FREQ" | "FREQUENCY" => Some(Self::Frequency),
            "TEMP" | "TEMPERATURE" => Some(Self::Temperature),
            _ => None,
        }
    }

    pub const fn from_cal_function(func: CalFunction) -> Self {
        match func {
            CalFunction::DcVolts => Self::DcVolts,
            CalFunction::AcVolts | CalFunction::WidebandAc => Self::AcVolts,
            CalFunction::DcCurrent => Self::DcCurrent,
            CalFunction::AcCurrent => Self::AcCurrent,
            CalFunction::Resistance2W => Self::Resistance2W,
            CalFunction::Resistance4W => Self::Resistance4W,
        }
    }
}

/// Autozero phase type (`:SYSTem:AZERo:TYPE NORMal|SYNChronous`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001AutozeroType {
    #[default]
    Normal,
    Synchronous,
}

impl Keithley2001AutozeroType {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Normal => "NORM",
            Self::Synchronous => "SYNC",
        }
    }
}

/// Digital averaging filter mode (`:SENSe:<func>:AVERage:TCONtrol MOVing|REPeat`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001FilterType {
    Moving,
    #[default]
    Repeat,
}

impl Keithley2001FilterType {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Moving => "MOV",
            Self::Repeat => "REP",
        }
    }
}

/// Keithley Model 1801 Nanovolt Preamp analog/chopper filter speed (`PREAMP CONFIG -> FILTER`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley1801FilterSpeed {
    /// Lowest noise (`~0.6 nV p-p` on `20 µV` range), slowest settling.
    #[default]
    Slow,
    /// Balanced noise and settling time.
    Medium,
    /// Fastest settling for higher-level microvolt/millivolt signals.
    Fast,
}

impl Keithley1801FilterSpeed {
    pub const ALL: [Self; 3] = [Self::Slow, Self::Medium, Self::Fast];

    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Slow => "SLOW",
            Self::Medium => "MED",
            Self::Fast => "FAST",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Slow => "Slow (0.6 nV p-p)",
            Self::Medium => "Medium",
            Self::Fast => "Fast",
        }
    }
}

/// Data elements selectable in `:FORMat:ELEMents`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2001DataElement {
    Reading,
    Units,
    ReadingNumber,
    Timestamp,
    Limits,
}

impl Keithley2001DataElement {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Reading => "READ",
            Self::Units => "UNIT",
            Self::ReadingNumber => "RNUM",
            Self::Timestamp => "TST",
            Self::Limits => "LIM",
        }
    }
}

/// Returns the base range table for a ranged Keithley 2001 function (without 1801 preamp).
pub fn ranges_for_function(func: Keithley2001Function) -> &'static [(f64, &'static str)] {
    match func {
        Keithley2001Function::DcVolts => KEITHLEY2001_DCV_RANGES_V,
        Keithley2001Function::AcVolts => KEITHLEY2001_ACV_RANGES_V,
        Keithley2001Function::DcCurrent => KEITHLEY2001_DCI_RANGES_A,
        Keithley2001Function::AcCurrent => KEITHLEY2001_ACI_RANGES_A,
        Keithley2001Function::Resistance2W => KEITHLEY2001_OHM2W_RANGES,
        Keithley2001Function::Resistance4W => KEITHLEY2001_OHM4W_RANGES,
        Keithley2001Function::Frequency | Keithley2001Function::Temperature => &[],
    }
}

/// Returns the Keithley 1801 preamp range table for `func` (empty if 1801 does not extend `func`).
pub fn preamp_1801_ranges_for_function(
    func: Keithley2001Function,
) -> &'static [(f64, &'static str)] {
    match func {
        Keithley2001Function::DcVolts => KEITHLEY1801_DCV_RANGES_V,
        Keithley2001Function::AcVolts => KEITHLEY1801_ACV_RANGES_V,
        Keithley2001Function::Resistance4W => KEITHLEY1801_OHM4W_RANGES,
        _ => &[],
    }
}

/// Snaps a nominal or target magnitude to the covering canonical Keithley 2001 range.
///
/// When `preamp_1801` is `true`, selects from the Model 1801 preamp range table for supported
/// low-level DCV (`20 µV..2 mV`), ACV (`500 µV`), and 4W Ohms (`2 mΩ..200 Ω`) ranges.
pub fn covering_2001_range(func: Keithley2001Function, val: f64, preamp_1801: bool) -> f64 {
    let abs_v = val.abs();
    let table = if preamp_1801 && !preamp_1801_ranges_for_function(func).is_empty() {
        preamp_1801_ranges_for_function(func)
    } else {
        ranges_for_function(func)
    };
    for &(fs, _) in table {
        if abs_v <= fs * 1.05 {
            return fs;
        }
    }
    table.last().map(|(fs, _)| *fs).unwrap_or(20.0)
}

/// Formats a Keithley 2001 (or 1801 preamp) range value into canonical metrology notation.
pub fn format_2001_range_label(func: Keithley2001Function, range_val: f64) -> String {
    let abs_r = range_val.abs();
    for &(fs, lbl) in ranges_for_function(func) {
        if (abs_r - fs).abs() <= fs * 0.05 {
            return lbl.to_string();
        }
    }
    for &(fs, lbl) in preamp_1801_ranges_for_function(func) {
        if (abs_r - fs).abs() <= fs * 0.05 {
            return lbl.to_string();
        }
    }
    format!("{abs_r:E}")
}

/// Validates that a target measurement magnitude does not exceed Keithley 2001 (or 1801 preamp)
/// hardware input limits.
pub fn validate_input_limits(
    func: Keithley2001Function,
    magnitude: f64,
    preamp_1801: bool,
) -> Result<(), Keithley2001Error> {
    if !magnitude.is_finite() {
        return Err(Keithley2001Error::InvalidParameter(
            "Measurement magnitude/range must be finite".to_string(),
        ));
    }
    let abs_v = magnitude.abs();
    if preamp_1801 {
        match func {
            Keithley2001Function::DcVolts if abs_v > KEITHLEY1801_MAX_DCV_V * 1.001 => {
                return Err(Keithley2001Error::InputLimitExceeded(format!(
                    "{abs_v:.6} V exceeds Keithley 1801 Nanovolt Preamp ±2.1 mV full-scale DCV limit"
                )));
            }
            Keithley2001Function::AcVolts if abs_v > KEITHLEY1801_MAX_ACV_RMS_V * 1.05 => {
                return Err(Keithley2001Error::InputLimitExceeded(format!(
                    "{abs_v:.6} V rms exceeds Keithley 1801 Nanovolt Preamp 500 µV ACV limit"
                )));
            }
            _ => {}
        }
    }
    match func {
        Keithley2001Function::DcVolts if abs_v > KEITHLEY2001_MAX_DCV_PEAK_V => {
            Err(Keithley2001Error::InputLimitExceeded(format!(
                "{abs_v:.3} V exceeds Keithley 2001 ±{KEITHLEY2001_MAX_DCV_PEAK_V:.0} V peak DCV limit"
            )))
        }
        Keithley2001Function::AcVolts if abs_v > KEITHLEY2001_MAX_ACV_RMS_V => {
            Err(Keithley2001Error::InputLimitExceeded(format!(
                "{abs_v:.3} V rms exceeds Keithley 2001 {KEITHLEY2001_MAX_ACV_RMS_V:.0} V rms ACV limit"
            )))
        }
        Keithley2001Function::DcCurrent | Keithley2001Function::AcCurrent
            if abs_v > KEITHLEY2001_MAX_CURRENT_A =>
        {
            Err(Keithley2001Error::InputLimitExceeded(format!(
                "{abs_v:.3} A exceeds Keithley 2001 {KEITHLEY2001_MAX_CURRENT_A:.1} A fused current input limit"
            )))
        }
        _ => Ok(()),
    }
}
