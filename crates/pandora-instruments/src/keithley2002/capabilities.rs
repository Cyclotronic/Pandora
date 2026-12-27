//! Keithley Model 2002 specifications, range tables, option decoders, and parameter limits
//! verified against `SPEC-2002` Rev. I and User's Manual `2002-900-01`.

use super::Keithley2002Error;
use crate::CalFunction;
use serde::{Deserialize, Serialize};

/// Factory default IEEE-488 GPIB primary address for Keithley Model 2002 (`2002-900-01` §3.3).
pub const KEITHLEY2002_DEFAULT_GPIB_PAD: u8 = 16;

/// Maximum rated peak DC voltage HI to LO (`SPEC-2002` p. 14: `±1100 V`).
pub const KEITHLEY2002_MAX_DCV_PEAK_V: f64 = 1100.0;

/// Maximum rated AC RMS voltage HI to LO (`SPEC-2002`: `750 V rms`, `1100 V peak`, `2×10^7 V·Hz`).
pub const KEITHLEY2002_MAX_ACV_RMS_V: f64 = 750.0;

/// Maximum rated direct current input (`SPEC-2002` p. 14: `2 A, ±250 V` fused).
pub const KEITHLEY2002_MAX_CURRENT_A: f64 = 2.0;

/// Valid integration period bounds in Power Line Cycles (`2002-900-01` §3.18.6: `0.01` to `50`).
pub const KEITHLEY2002_MIN_NPLC: f64 = 0.01;
pub const KEITHLEY2002_MAX_NPLC: f64 = 50.0;

/// Valid display resolution digits (`2002-900-01` §3.18.10: `4` = 3½ digits through `9` = 8½ digits).
pub const KEITHLEY2002_MIN_DIGITS: u8 = 4;
pub const KEITHLEY2002_MAX_DIGITS: u8 = 9;

/// Digital filter reading count bounds (`2002-900-01` §3.18.11: `1` to `100`).
pub const KEITHLEY2002_MIN_FILTER_COUNT: u16 = 1;
pub const KEITHLEY2002_MAX_FILTER_COUNT: u16 = 100;

/// Threshold above which an ASCII reading (`+9.9E37`) is treated as an instrument overflow.
pub const KEITHLEY2002_OVERLOAD_THRESHOLD: f64 = 9.89e37;

/// Maximum resistance range supporting offset-compensated ohms (`OCOMpensated ON`) on Model 2002
/// (`SPEC-2002` / `2002-900-01`: 20 Ω through 20 kΩ ranges only).
pub const KEITHLEY2002_MAX_OCOMP_OHMS: f64 = 20e3;

/// Typical calibration timeouts (`SPEC-2002` p. 14: ~40 min comprehensive, ~6 min AC-only).
pub const KEITHLEY2002_CAL_COMPREHENSIVE_TIMEOUT_SECS: u64 = 2400;
pub const KEITHLEY2002_CAL_AC_SELF_TIMEOUT_SECS: u64 = 600;

/// Full Keithley 2002 DC voltage (`VOLT:DC`) ranges (`200 mV` through `1000 V`, `SPEC-2002` p. 2).
pub const KEITHLEY2002_DCV_RANGES_V: &[(f64, &str)] = &[
    (0.2, "200 mV"),
    (2.0, "2 V"),
    (20.0, "20 V"),
    (200.0, "200 V"),
    (1000.0, "1000 V"),
];

/// Full Keithley 2002 AC voltage (`VOLT:AC`) ranges (`200 mV` through `750 V`, `SPEC-2002` p. 4-5).
pub const KEITHLEY2002_ACV_RANGES_V: &[(f64, &str)] = &[
    (0.2, "200 mV"),
    (2.0, "2 V"),
    (20.0, "20 V"),
    (200.0, "200 V"),
    (750.0, "750 V"),
];

/// Full Keithley 2002 DC current (`CURR:DC`) ranges (`200 µA` through `2 A`, `SPEC-2002` p. 8-9).
pub const KEITHLEY2002_DCI_RANGES_A: &[(f64, &str)] = &[
    (2e-4, "200 µA"),
    (2e-3, "2 mA"),
    (2e-2, "20 mA"),
    (2e-1, "200 mA"),
    (2.0, "2 A"),
];

/// Full Keithley 2002 AC current (`CURR:AC`) ranges (`200 µA` through `2 A`, `SPEC-2002` p. 10).
pub const KEITHLEY2002_ACI_RANGES_A: &[(f64, &str)] = &[
    (2e-4, "200 µA"),
    (2e-3, "2 mA"),
    (2e-2, "20 mA"),
    (2e-1, "200 mA"),
    (2.0, "2 A"),
];

/// Full Keithley 2002 2-wire resistance (`RES`) ranges (`20 Ω` through `1 GΩ`, `SPEC-2002` p. 7).
pub const KEITHLEY2002_OHM2W_RANGES: &[(f64, &str)] = &[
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

/// Full Keithley 2002 4-wire resistance (`FRES`) ranges (`20 Ω` through `2 MΩ`, `SPEC-2002` p. 7).
pub const KEITHLEY2002_OHM4W_RANGES: &[(f64, &str)] = &[
    (20.0, "20 Ω"),
    (200.0, "200 Ω"),
    (2e3, "2 kΩ"),
    (20e3, "20 kΩ"),
    (200e3, "200 kΩ"),
    (2e6, "2 MΩ"),
];

/// Installed memory option reported in field 1 of `*OPT?` (`2002-900-01` §3.10, `SPEC-2002` p. 15).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002MemoryOption {
    /// Standard 8 kB volatile buffer, 1 non-volatile setup (`*SAV 0`).
    #[default]
    Standard8k,
    /// `2002/MEM1`: 32 kB non-volatile buffer, 5 non-volatile setups (`*SAV 0..4`).
    Mem1_32k,
    /// `2002/MEM2`: 128 kB non-volatile buffer, 10 non-volatile setups (`*SAV 0..9`).
    Mem2_128k,
}

impl Keithley2002MemoryOption {
    pub fn from_opt_field(field: &str) -> Self {
        match field.trim().to_ascii_uppercase().as_str() {
            "MEM1" => Self::Mem1_32k,
            "MEM2" => Self::Mem2_128k,
            _ => Self::Standard8k,
        }
    }

    /// Number of non-volatile `*SAV` / `*RCL` setup slots supported (`0..max_setup_slots()`).
    pub const fn max_setup_slots(self) -> u8 {
        match self {
            Self::Standard8k => 1,
            Self::Mem1_32k => 5,
            Self::Mem2_128k => 10,
        }
    }

    /// Approximate trace buffer capacity in bytes (`SPEC-2002` p. 15).
    pub const fn buffer_bytes(self) -> usize {
        match self {
            Self::Standard8k => 8 * 1024,
            Self::Mem1_32k => 32 * 1024,
            Self::Mem2_128k => 128 * 1024,
        }
    }

    /// Maximum number of readings configurable via `:TRACe:POINts` (`2002-900-01` p. 3-148:
    /// 2..=404 standard 8 kB, 2..=1381 MEM1 32 kB, 2..=5980 MEM2 128 kB).
    pub const fn max_trace_points(self) -> usize {
        match self {
            Self::Standard8k => 404,
            Self::Mem1_32k => 1381,
            Self::Mem2_128k => 5980,
        }
    }

    /// Whether the reading buffer is battery-backed non-volatile RAM.
    pub const fn is_nonvolatile(self) -> bool {
        !matches!(self, Self::Standard8k)
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Standard8k => "STD (8 kB volatile, 1 setup)",
            Self::Mem1_32k => "MEM1 (32 kB NV, 5 setups)",
            Self::Mem2_128k => "MEM2 (128 kB NV, 10 setups)",
        }
    }
}

/// Installed internal scanner card option reported in field 2 of `*OPT?`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002ScannerOption {
    #[default]
    None,
    /// Model 2001-SCAN: 10-channel general-purpose multiplexer (two 2-pole or ten 2-pole channels).
    Model2001Scan,
    /// Model 2001-TCSCAN: 9-channel thermocouple scanner with cold-junction reference.
    Model2001TcScan,
    /// Any other installed option-slot card string reported by `*OPT?`.
    Other(String),
}

impl Keithley2002ScannerOption {
    pub fn from_opt_field(field: &str) -> Self {
        let trimmed = field.trim();
        let up = trimmed.to_ascii_uppercase();
        if up.is_empty() || up == "0" || up == "NONE" {
            Self::None
        } else if up == "2001-SCAN" {
            Self::Model2001Scan
        } else if up == "2001-TCSCAN" {
            Self::Model2001TcScan
        } else {
            Self::Other(trimmed.to_string())
        }
    }

    pub fn channel_count(&self) -> u8 {
        match self {
            Self::None => 0,
            Self::Model2001Scan => 10,
            Self::Model2001TcScan => 9,
            Self::Other(_) => 10,
        }
    }

    pub fn is_installed(&self) -> bool {
        !matches!(self, Self::None)
    }
}

/// Decoded hardware options returned by `*OPT?` (`<memory>,<scanner>`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2002Options {
    pub memory: Keithley2002MemoryOption,
    pub scanner: Keithley2002ScannerOption,
    pub raw_opt: String,
}

impl Keithley2002Options {
    /// Parses a Keithley 2002 `*OPT?` reply such as `"0, 0"`, `"MEM1, 0"`, or `"MEM2, 2001-SCAN"`.
    pub fn parse_opt_reply(raw: &str) -> Self {
        let trimmed = raw.trim();
        let mut parts = trimmed.split(',');
        let mem_field = parts.next().unwrap_or("0");
        let scan_field = parts.next().unwrap_or("0");
        Self {
            memory: Keithley2002MemoryOption::from_opt_field(mem_field),
            scanner: Keithley2002ScannerOption::from_opt_field(scan_field),
            raw_opt: trimmed.to_string(),
        }
    }

    pub fn supports_save_slot(&self, slot: u8) -> bool {
        slot < self.memory.max_setup_slots()
    }

    pub fn has_scanner(&self) -> bool {
        self.scanner.is_installed()
    }
}

/// Primary measurement functions supported by the Keithley 2002 `:SENSe:FUNCtion` subsystem.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002Function {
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

impl Keithley2002Function {
    /// Canonical SCPI quoted function token for `:SENSe:FUNCtion '<name>'`.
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

    /// Canonical `:SENSe:<prefix>` subsystem path used for range, NPLC, digits, and filter commands.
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

    /// Primary SI unit label for display and metadata.
    pub const fn unit(self) -> &'static str {
        match self {
            Self::DcVolts | Self::AcVolts => "V",
            Self::DcCurrent | Self::AcCurrent => "A",
            Self::Resistance2W | Self::Resistance4W => "Ω",
            Self::Frequency => "Hz",
            Self::Temperature => "°C",
        }
    }

    /// Whether this function supports `:NPLCycles` and `:AVERage` commands.
    pub const fn supports_nplc_and_filter(self) -> bool {
        !matches!(self, Self::Frequency)
    }

    /// Whether this function supports manual `:RANGe` selection.
    pub const fn supports_manual_range(self) -> bool {
        !matches!(self, Self::Frequency | Self::Temperature)
    }

    /// Whether this function supports offset-compensated ohms (`:OCOMpensated`).
    pub const fn supports_ocomp(self) -> bool {
        matches!(self, Self::Resistance2W | Self::Resistance4W)
    }

    /// Parses a `:SENSe:FUNCtion?` reply (stripping quotes and accepting short or long SCPI forms).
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

    /// Maps a Pandora `CalFunction` onto the corresponding Keithley 2002 measurement function.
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
pub enum Keithley2002AutozeroType {
    #[default]
    Normal,
    Synchronous,
}

impl Keithley2002AutozeroType {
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
pub enum Keithley2002FilterType {
    Moving,
    #[default]
    Repeat,
}

impl Keithley2002FilterType {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Moving => "MOV",
            Self::Repeat => "REP",
        }
    }
}

/// Buffer/bus acquisition mode (`:SYSTem:AMEThod NORMal|BURSt|ASTReam|SSTReam`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002AcquisitionMethod {
    #[default]
    Normal,
    Burst,
    AsciiStream,
    SingleIntStream,
}

impl Keithley2002AcquisitionMethod {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Normal => "NORM",
            Self::Burst => "BURS",
            Self::AsciiStream => "ASTR",
            Self::SingleIntStream => "SSTR",
        }
    }
}

/// Trigger layer control source (`:TRIGger:SOURce`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002TriggerSource {
    #[default]
    Immediate,
    External,
    Timer,
    Manual,
    Bus,
    Tlink,
}

impl Keithley2002TriggerSource {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Immediate => "IMM",
            Self::External => "EXT",
            Self::Timer => "TIM",
            Self::Manual => "MAN",
            Self::Bus => "BUS",
            Self::Tlink => "TLIN",
        }
    }
}

/// AC voltage/current detector mode (`:SENSe:VOLT:AC:DETector:FUNCtion`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002AcDetector {
    #[default]
    Rms,
    Average,
    Peak,
    Lfrms,
}

impl Keithley2002AcDetector {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Rms => "RMS",
            Self::Average => "AVER",
            Self::Peak => "PEAK",
            Self::Lfrms => "LFRMS",
        }
    }

    /// Returns `true` when this detector keyword is documented for `func` (`2002-900-01` §3.18.8).
    /// `:SENS:VOLT:AC:DET:FUNC` accepts `RMS`, `AVER`, `PEAK`, and `LFRMS`, whereas
    /// `:SENS:CURR:AC:DET:FUNC` accepts only `RMS` and `AVER`.
    pub const fn is_valid_for_function(self, func: Keithley2002Function) -> bool {
        match func {
            Keithley2002Function::AcVolts => true,
            Keithley2002Function::AcCurrent => matches!(self, Self::Rms | Self::Average),
            _ => false,
        }
    }
}

/// RTD sensor type (`:SENSe:TEMPerature:RTD:TYPE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002RtdType {
    #[default]
    Pt100,
    D100,
    F100,
    Pt3916,
    Sprtd,
    User,
}

impl Keithley2002RtdType {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Pt100 => "PT100",
            Self::D100 => "D100",
            Self::F100 => "F100",
            Self::Pt3916 => "PT3916",
            Self::Sprtd => "SPRTD",
            Self::User => "USER",
        }
    }
}

/// Thermocouple type (`:SENSe:TEMPerature:TCouple:TYPE` / `DTCouple:TYPE`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002ThermocoupleType {
    J,
    #[default]
    K,
    T,
    E,
    R,
    S,
    B,
    N,
}

impl Keithley2002ThermocoupleType {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::J => "J",
            Self::K => "K",
            Self::T => "T",
            Self::E => "E",
            Self::R => "R",
            Self::S => "S",
            Self::B => "B",
            Self::N => "N",
        }
    }
}

/// Data elements selectable in `:FORMat:ELEMents` (`2002-900-01` §3.15).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002DataElement {
    Reading,
    Units,
    ReadingNumber,
    Channel,
}

impl Keithley2002DataElement {
    pub const fn scpi_token(self) -> &'static str {
        match self {
            Self::Reading => "READ",
            Self::Units => "UNIT",
            Self::ReadingNumber => "RNUM",
            Self::Channel => "CHAN",
        }
    }
}

/// Returns the range table for a ranged Keithley 2002 function.
pub fn ranges_for_function(func: Keithley2002Function) -> &'static [(f64, &'static str)] {
    match func {
        Keithley2002Function::DcVolts => KEITHLEY2002_DCV_RANGES_V,
        Keithley2002Function::AcVolts => KEITHLEY2002_ACV_RANGES_V,
        Keithley2002Function::DcCurrent => KEITHLEY2002_DCI_RANGES_A,
        Keithley2002Function::AcCurrent => KEITHLEY2002_ACI_RANGES_A,
        Keithley2002Function::Resistance2W => KEITHLEY2002_OHM2W_RANGES,
        Keithley2002Function::Resistance4W => KEITHLEY2002_OHM4W_RANGES,
        Keithley2002Function::Frequency | Keithley2002Function::Temperature => &[],
    }
}

/// Snaps a nominal or target magnitude to the covering canonical Keithley 2002 range.
///
/// The Keithley 2002 autoranges up at 105% of nominal range (`SPEC-2002` p. 3); this helper
/// uses `1.05 * fs` for ranges up to `200 V` / `2 A` / `1 GΩ` and respects the `1000 V` DCV
/// (`±1100 V` peak) and `750 V` ACV top ranges.
pub fn covering_2002_range(func: Keithley2002Function, val: f64) -> f64 {
    let abs_v = val.abs();
    let table = ranges_for_function(func);
    for &(fs, _) in table {
        if abs_v <= fs * 1.05 {
            return fs;
        }
    }
    table.last().map(|(fs, _)| *fs).unwrap_or(20.0)
}

/// Formats a Keithley 2002 range value into canonical metrology notation (`"200 mV"`, `"20 V"`, `"20 kΩ"`).
pub fn format_2002_range_label(func: Keithley2002Function, range_val: f64) -> String {
    let abs_r = range_val.abs();
    for &(fs, lbl) in ranges_for_function(func) {
        if (abs_r - fs).abs() <= fs * 0.05 {
            return lbl.to_string();
        }
    }
    format!("{abs_r:E}")
}

/// Validates that a target measurement magnitude does not exceed Keithley 2002 hardware input limits.
pub fn validate_input_limits(
    func: Keithley2002Function,
    magnitude: f64,
) -> Result<(), Keithley2002Error> {
    if !magnitude.is_finite() {
        return Err(Keithley2002Error::InvalidParameter(
            "Measurement magnitude/range must be finite".to_string(),
        ));
    }
    let abs_v = magnitude.abs();
    match func {
        Keithley2002Function::DcVolts if abs_v > KEITHLEY2002_MAX_DCV_PEAK_V => {
            Err(Keithley2002Error::InputLimitExceeded(format!(
                "{abs_v:.3} V exceeds Keithley 2002 ±{KEITHLEY2002_MAX_DCV_PEAK_V:.0} V peak DCV limit"
            )))
        }
        Keithley2002Function::AcVolts if abs_v > KEITHLEY2002_MAX_ACV_RMS_V => {
            Err(Keithley2002Error::InputLimitExceeded(format!(
                "{abs_v:.3} V rms exceeds Keithley 2002 {KEITHLEY2002_MAX_ACV_RMS_V:.0} V rms ACV limit"
            )))
        }
        Keithley2002Function::DcCurrent | Keithley2002Function::AcCurrent
            if abs_v > KEITHLEY2002_MAX_CURRENT_A =>
        {
            Err(Keithley2002Error::InputLimitExceeded(format!(
                "{abs_v:.3} A exceeds Keithley 2002 {KEITHLEY2002_MAX_CURRENT_A:.1} A fused current input limit"
            )))
        }
        _ => Ok(()),
    }
}
