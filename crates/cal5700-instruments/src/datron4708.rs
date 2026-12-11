//! Driver, state parsers, calibration backup manifest, and Section 8 autocalibration engine
//! for Datron / Wavetek 4708 and 4808 Autocal Multifunction Standards over IEEE-488 ("R2D2").
//!
//! Safety & protocol invariants:
//! - Never sends SCPI commands (`*IDN?`, `*RST`, `*OPC?`, `*CLS`), which trigger `STB` bit 7 (`0x80`)
//!   syntax errors and cause the instrument to ignore the command string.
//! - Uses `K0L0Q2=` (`CR+LF+EOI`, scientific notation + unit legend, SRQ disabled) and `V3=` / `V2=` / `X8=`
//!   for safe non-destructive identification.
//! - Enforces Datron's two-step High-Voltage engage sequence (`> 110 V` DC or `> 75 V` RMS AC, or `R8`):
//!   programs function, range, sense, and amplitude in `O0` standby first, checks `serial_poll()`,
//!   and then sends `O1=` as a separate bus transaction.
//! - Auto-detects whether `F4` Resistance (`10 Ω..100 MΩ`) maps to `R2..R9` or `R1..R8` while safely in `O0`.

use crate::CalFunction;
use cal5700_transport::{GpibSession, TransportError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

const DEFAULT_DATRON_TIMEOUT: Duration = Duration::from_secs(15);
const DATRON_OHM_DECADES: [f64; 8] = [10.0, 100.0, 1.0e3, 10.0e3, 100.0e3, 1.0e6, 10.0e6, 100.0e6];

/// Supported Datron / Wavetek multifunction standard models.
/// Kept as a dedicated enum so existing exhaustive matches on `CalibratorModel` remain unbroken.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronModel {
    Datron4808,
    Datron4708,
}

impl DatronModel {
    pub const ALL: [Self; 2] = [Self::Datron4808, Self::Datron4708];

    pub const fn is_datron(self) -> bool {
        true
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Datron4808 => "Datron 4808",
            Self::Datron4708 => "Datron 4708",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Datron4808 => "4808",
            Self::Datron4708 => "4708",
        }
    }

    /// Positively matches known Datron/Wavetek `4708` (`890077`) and `4808` (`890088` / `890198`)
    /// `V3=` firmware identifiers, returning `None` when the firmware string does not establish the model.
    pub fn try_from_firmware_v3(v3_reply: &str) -> Option<Self> {
        let s = v3_reply.trim().to_ascii_uppercase();
        if s.contains("890077") || s.contains("4708") {
            Some(Self::Datron4708)
        } else if s.contains("890088") || s.contains("890198") || s.contains("4808") {
            Some(Self::Datron4808)
        } else {
            None
        }
    }

    /// Detects `Datron4808` (`890088` / `890198`) vs `Datron4708` (`890077`) from the `V3=` firmware string.
    /// Call [`Self::try_from_firmware_v3`] whenever positive model confirmation is required.
    pub fn from_firmware_v3(v3_reply: &str) -> Self {
        Self::try_from_firmware_v3(v3_reply).unwrap_or(Self::Datron4808)
    }

    /// Standard full-bench option complement for the model.
    pub fn default_options(self) -> Vec<DatronOption> {
        match self {
            Self::Datron4808 => vec![
                DatronOption::Opt10Dcv,
                DatronOption::Opt20Acv,
                DatronOption::Opt30Hv1000V,
                DatronOption::Opt40Current,
                DatronOption::Opt50Resistance,
            ],
            Self::Datron4708 => vec![
                DatronOption::Opt10Dcv,
                DatronOption::Opt20Acv,
                DatronOption::Opt30Hv1000V,
                DatronOption::Opt40Current,
                DatronOption::Opt50Resistance,
            ],
        }
    }
}

/// Hardware options available across the Datron 4708 and 4808 families.
/// Note: on 4708, physical Option 30 bundles DCI/ACI + Resistance (`Opt40Current` + `Opt50Resistance`)
/// while Option 10/20 include 1000 V (`Opt30Hv1000V`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronOption {
    /// Option 10: DC Voltage (`100 µV..200 V` on 4808; `100 µV..1000 V` on 4708).
    Opt10Dcv,
    /// Option 20: AC Voltage (`1 mV..200 V` on 4808; `1 mV..1000 V` on 4708).
    Opt20Acv,
    /// Option 30 (4808) / Standard HV (4708 Opt 10/20): `1000 V` DCV & ACV high-voltage amplifier.
    Opt30Hv1000V,
    /// Option 40 (4808) / Option 30 (4708): DC & AC Current (`100 µA..1 A` / `2 A`).
    Opt40Current,
    /// Option 50 (4808) / Option 30 (4708): Cardinal Resistance (`10 Ω..100 MΩ`).
    Opt50Resistance,
    /// Option 60 (4808 only): `10 A` transconductance range (`R6`) via Model 4600.
    Opt60Current10A,
    /// Option 70 (4808 only): `10 Hz..30 MHz` Wideband AC option.
    Opt70Wideband,
}

/// Datron `F0..F4` function code.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronFunction {
    /// `F0`: DC Voltage (`V`).
    DcVolts = 0,
    /// `F1`: AC Voltage (`V~`).
    AcVolts = 1,
    /// `F2`: DC Current (`A`).
    DcCurrent = 2,
    /// `F3`: AC Current (`A~`).
    AcCurrent = 3,
    /// `F4`: Cardinal Resistance (`R`).
    Resistance = 4,
}

impl DatronFunction {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::DcVolts),
            1 => Some(Self::AcVolts),
            2 => Some(Self::DcCurrent),
            3 => Some(Self::AcCurrent),
            4 => Some(Self::Resistance),
            _ => None,
        }
    }

    pub const fn to_cal_function(self, remote_sense: bool) -> CalFunction {
        match self {
            Self::DcVolts => CalFunction::DcVolts,
            Self::AcVolts => CalFunction::AcVolts,
            Self::DcCurrent => CalFunction::DcCurrent,
            Self::AcCurrent => CalFunction::AcCurrent,
            Self::Resistance => {
                if remote_sense {
                    CalFunction::Resistance4W
                } else {
                    CalFunction::Resistance2W
                }
            }
        }
    }

    /// Formats a Datron `(function, range_code)` pair into a human-readable metrology range label
    /// such as `"10 V"`, `"100 mA"`, or `"10 kΩ"`.
    pub fn format_range_human(
        self,
        range_code: u8,
        autorange: bool,
        res_base: DatronResistanceRangeBase,
    ) -> String {
        let r_tag = if autorange {
            format!("r{range_code}")
        } else {
            format!("R{range_code}")
        };
        let nom = match self {
            Self::DcVolts => match range_code {
                1 => Some("100 µV"),
                2 => Some("1 mV"),
                3 => Some("10 mV"),
                4 => Some("100 mV"),
                5 => Some("1 V"),
                6 => Some("10 V"),
                7 => Some("100 V"),
                8 => Some("1000 V"),
                _ => None,
            },
            Self::AcVolts => match range_code {
                2 => Some("1 mV"),
                3 => Some("10 mV"),
                4 => Some("100 mV"),
                5 => Some("1 V"),
                6 => Some("10 V"),
                7 => Some("100 V"),
                8 => Some("1000 V"),
                _ => None,
            },
            Self::DcCurrent | Self::AcCurrent => match range_code {
                1 => Some("100 µA"),
                2 => Some("1 mA"),
                3 => Some("10 mA"),
                4 => Some("100 mA"),
                5 => Some("1 A"),
                6 => Some("10 A"),
                _ => None,
            },
            Self::Resistance => match res_base.nominal_ohms_for_range_code(range_code) {
                Some(v) if v < 999.0 => return format!("{v:.0} Ω"),
                Some(v) if v < 999_000.0 => return format!("{:.0} kΩ", v / 1.0e3),
                Some(v) => return format!("{:.0} MΩ", v / 1.0e6),
                None => None,
            },
        };
        match nom {
            Some(lbl) => lbl.to_string(),
            None => r_tag,
        }
    }
}

/// Hardware range-code base for `F4` Resistance (`10 Ω..100 MΩ`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum DatronResistanceRangeBase {
    /// Standard mapping (`R2` = `10 Ω` .. `R9` = `100 MΩ`).
    #[default]
    R2ToR9,
    /// Alternate firmware mapping (`R1` = `10 Ω` .. `R8` = `100 MΩ`).
    R1ToR8,
}

impl DatronResistanceRangeBase {
    pub const fn all_range_codes(self) -> [u8; 8] {
        match self {
            Self::R2ToR9 => [2, 3, 4, 5, 6, 7, 8, 9],
            Self::R1ToR8 => [1, 2, 3, 4, 5, 6, 7, 8],
        }
    }

    pub const fn range_code_for_decade_index(self, decade_idx: usize) -> Option<u8> {
        if decade_idx >= 8 {
            return None;
        }
        match self {
            Self::R2ToR9 => Some((decade_idx as u8) + 2),
            Self::R1ToR8 => Some((decade_idx as u8) + 1),
        }
    }

    pub fn nominal_ohms_for_range_code(self, range_code: u8) -> Option<f64> {
        let idx = match self {
            Self::R2ToR9 if (2..=9).contains(&range_code) => (range_code - 2) as usize,
            Self::R1ToR8 if (1..=8).contains(&range_code) => (range_code - 1) as usize,
            _ => return None,
        };
        Some(DATRON_OHM_DECADES[idx])
    }

    pub fn range_code_for_nominal_ohms(self, nominal_ohms: f64) -> Result<u8, DatronError> {
        for (idx, &nom) in DATRON_OHM_DECADES.iter().enumerate() {
            if (nominal_ohms - nom).abs() <= nom * 0.05 {
                return Ok(self.range_code_for_decade_index(idx).unwrap());
            }
        }
        Err(DatronError::InvalidParameter(format!(
            "unsupported Datron cardinal resistance `{nominal_ohms} Ω` (expected 10 Ω..100 MΩ decade)"
        )))
    }
}

/// Decoded IEEE-488 Serial Poll Status Byte (`STB`) from a Datron 4708 / 4808.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatronStbDecoded {
    pub raw: u8,
    /// `bit 7` (`0x80`): Syntax or unimplemented option error (`1` = command string ignored).
    pub syntax_or_option_error: bool,
    /// `bit 6` (`0x40`): Request Service (`RQS`).
    pub rqs: bool,
    /// `bit 5` (`0x20`): When `true`, `bits 0..4` encode an Error / Overload / Fail code.
    pub error_mode: bool,
    pub error_code: Option<u8>,
    /// `bit 0` when `bit 5 == 0`: Output ON (`O1`).
    pub operate_on: bool,
    /// `bit 1` when `bit 5 == 0`: Main regulator at compliance/limit.
    pub main_reg_at_limit: bool,
    /// `bit 2` when `bit 5 == 0`: Auxiliary regulator at limit.
    pub aux_reg_at_limit: bool,
    /// `bit 3` when `bit 5 == 0`: High Voltage active at binding posts.
    pub high_voltage_active: bool,
}

impl DatronStbDecoded {
    pub const fn decode(raw: u8) -> Self {
        let syntax_or_option_error = (raw & 0x80) != 0;
        let rqs = (raw & 0x40) != 0;
        let error_mode = (raw & 0x20) != 0;
        if error_mode {
            Self {
                raw,
                syntax_or_option_error,
                rqs,
                error_mode: true,
                error_code: Some(raw & 0x1F),
                operate_on: false,
                main_reg_at_limit: false,
                aux_reg_at_limit: false,
                high_voltage_active: false,
            }
        } else {
            Self {
                raw,
                syntax_or_option_error,
                rqs,
                error_mode: false,
                error_code: None,
                operate_on: (raw & 0x01) != 0,
                main_reg_at_limit: (raw & 0x02) != 0,
                aux_reg_at_limit: (raw & 0x04) != 0,
                high_voltage_active: (raw & 0x08) != 0,
            }
        }
    }

    pub const fn has_fault(&self) -> bool {
        self.syntax_or_option_error
            || self.error_mode
            || self.main_reg_at_limit
            || self.aux_reg_at_limit
    }
}

/// Parsed `V2=` status word (e.g. `" R6F0O0G0S0W0Q2D0L0K0"`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatronStatusWord {
    pub autorange: bool,
    pub range_code: u8,
    pub function: DatronFunction,
    pub operate: bool,
    pub remote_guard: bool,
    pub remote_sense: bool,
    pub cal_enabled_w1: bool,
    pub srq_mask_q: u8,
    pub delay_override_d1: bool,
    pub notation_l: u8,
    pub terminator_k: u8,
    pub raw: String,
}

impl DatronStatusWord {
    pub fn parse(reply: &str) -> Result<Self, DatronError> {
        let s = reply.trim();
        let bytes = s.as_bytes();
        if bytes.len() < 18 {
            return Err(DatronError::Protocol(format!(
                "short Datron V2 status word: {s:?}"
            )));
        }

        let mut autorange = false;
        let mut range_code = None;
        let mut func = None;
        let mut operate = None;
        let mut remote_guard = false;
        let mut remote_sense = false;
        let mut cal_enabled_w1 = false;
        let mut srq_mask_q = 0u8;
        let mut delay_override_d1 = false;
        let mut notation_l = 0u8;
        let mut terminator_k = 0u8;

        let mut i = 0usize;
        while i + 1 < bytes.len() {
            let c = bytes[i] as char;
            let d_ch = bytes[i + 1];
            if !d_ch.is_ascii_digit() {
                i += 1;
                continue;
            }
            let d = d_ch - b'0';
            match c {
                'r' => {
                    autorange = true;
                    range_code = Some(d);
                }
                'R' => {
                    autorange = false;
                    range_code = Some(d);
                }
                'F' | 'f' => func = DatronFunction::from_code(d),
                'O' | 'o' => operate = Some(d != 0),
                'G' | 'g' => remote_guard = d != 0,
                'S' | 's' => remote_sense = d != 0,
                'W' | 'w' => cal_enabled_w1 = d != 0,
                'Q' | 'q' => srq_mask_q = d,
                'D' | 'd' => delay_override_d1 = d != 0,
                'L' | 'l' => notation_l = d,
                'K' | 'k' => terminator_k = d,
                _ => {}
            }
            i += 2;
        }

        let Some(range_code) = range_code else {
            return Err(DatronError::Protocol(format!(
                "missing R<code> in Datron V2 status word: {s:?}"
            )));
        };
        let Some(function) = func else {
            return Err(DatronError::Protocol(format!(
                "missing F<code> in Datron V2 status word: {s:?}"
            )));
        };
        let Some(operate) = operate else {
            return Err(DatronError::Protocol(format!(
                "missing O<code> in Datron V2 status word: {s:?}"
            )));
        };

        Ok(Self {
            autorange,
            range_code,
            function,
            operate,
            remote_guard,
            remote_sense,
            cal_enabled_w1,
            srq_mask_q,
            delay_override_d1,
            notation_l,
            terminator_k,
            raw: s.to_string(),
        })
    }
}

/// Safe non-SCPI identification snapshot returned by `Datron4708Driver::identify()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronIdentity {
    pub model: DatronModel,
    /// `true` only when `V3=` matched a known 4708 or 4808 firmware identifier.
    #[serde(default)]
    pub model_verified: bool,
    pub firmware_v3: String,
    pub cal_message_x8: String,
    pub status_v2: DatronStatusWord,
    pub stb: DatronStbDecoded,
}

/// Real-time telemetry snapshot of a Datron 4708 / 4808 for UI monitoring.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronLiveState {
    pub updated_at: DateTime<Utc>,
    pub model: DatronModel,
    pub firmware_v3: String,
    pub cal_message_x8: String,
    pub operate: bool,
    pub high_voltage_active: bool,
    pub function: DatronFunction,
    pub range_code: u8,
    pub autorange: bool,
    pub output_value: f64,
    pub output_unit: String,
    pub frequency_hz: Option<f64>,
    pub remote_sense: bool,
    pub remote_guard: bool,
    pub cal_enabled_w1: bool,
    pub stb: DatronStbDecoded,
}

/// Structured output programming request for `Datron4708Driver::program_and_verify_output()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronOutputRequest {
    pub function: DatronFunction,
    pub range_code: u8,
    /// Explicit amplitude (`M<val>`). Omit in `F4` Resistance to source cardinal `A1` / `A0`.
    pub amplitude: Option<f64>,
    /// Optional cardinal selector (`0` = Zero `A0`, `1` = `+FS` `A1`, `2` = `-FS` `A2`).
    pub cardinal: Option<u8>,
    pub frequency_hz: Option<f64>,
    pub remote_sense: bool,
    pub remote_guard: bool,
    pub override_hv_delay: bool,
    pub engage_output: bool,
}

impl DatronOutputRequest {
    pub fn dcv(range_code: u8, volts: f64, remote_sense: bool, engage_output: bool) -> Self {
        Self {
            function: DatronFunction::DcVolts,
            range_code,
            amplitude: Some(volts),
            cardinal: None,
            frequency_hz: None,
            remote_sense,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn acv(
        range_code: u8,
        volts_rms: f64,
        freq_hz: f64,
        remote_sense: bool,
        engage_output: bool,
    ) -> Self {
        Self {
            function: DatronFunction::AcVolts,
            range_code,
            amplitude: Some(volts_rms),
            cardinal: None,
            frequency_hz: Some(freq_hz),
            remote_sense,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn dci(range_code: u8, amps: f64, engage_output: bool) -> Self {
        Self {
            function: DatronFunction::DcCurrent,
            range_code,
            amplitude: Some(amps),
            cardinal: None,
            frequency_hz: None,
            remote_sense: false,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn aci(range_code: u8, amps_rms: f64, freq_hz: f64, engage_output: bool) -> Self {
        Self {
            function: DatronFunction::AcCurrent,
            range_code,
            amplitude: Some(amps_rms),
            cardinal: None,
            frequency_hz: Some(freq_hz),
            remote_sense: false,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    pub fn resistance_cardinal(
        range_code: u8,
        zero_short_a0: bool,
        remote_sense: bool,
        engage_output: bool,
    ) -> Self {
        Self {
            function: DatronFunction::Resistance,
            range_code,
            amplitude: None,
            cardinal: Some(if zero_short_a0 { 0 } else { 1 }),
            frequency_hz: None,
            remote_sense,
            remote_guard: false,
            override_hv_delay: false,
            engage_output,
        }
    }

    /// Returns `true` when Datron hardware requires `O1=` to be sent as a separate command string
    /// (`> 110 V` DC, `> 75 V` AC, or `R8` `1000 V` range on `F0`/`F1`).
    pub fn requires_two_step_hv(&self) -> bool {
        let mag = self.amplitude.unwrap_or(0.0).abs();
        match self.function {
            DatronFunction::DcVolts => {
                self.range_code == 8
                    || mag > 110.0
                    || (self.range_code == 7 && matches!(self.cardinal, Some(1 | 2)) && mag > 110.0)
            }
            DatronFunction::AcVolts => {
                self.range_code == 8
                    || mag > 75.0
                    || (self.range_code >= 7 && matches!(self.cardinal, Some(1 | 2)))
            }
            _ => false,
        }
    }
}

/// Verified output state and true readback value (`V0=`) returned by `program_and_verify_output()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronVerifiedOutput {
    /// Parsed `V0=` value (in `F4` Resistance, the true calibrated cardinal value stored in NVM!).
    pub readback_value: f64,
    pub readback_unit: String,
    pub frequency_hz: Option<f64>,
    pub status: DatronStatusWord,
    pub stb: DatronStbDecoded,
    pub used_two_step_hv: bool,
}

/// Per-(function, range) dump of non-volatile calibration stores `X0..X6`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DatronCalStoreEntry {
    pub function: DatronFunction,
    pub range_code: u8,
    pub x0_zero_cal: String,
    pub x1_gain_cal: String,
    pub x2_std_factor: String,
    pub x3_zero_off: String,
    pub x4_gain_off: String,
    pub x5_linearity: String,
    pub x6_ref_div: String,
}

/// Complete calibration NVM backup manifest across all active functions/ranges + `X8` stamp,
/// sealed with a FIPS 180-4 SHA-256 hex digest.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronCalBackupManifest {
    pub captured_at: DateTime<Utc>,
    pub model: DatronModel,
    pub firmware_v3: String,
    pub cal_message_x8: String,
    pub resistance_base: DatronResistanceRangeBase,
    pub entries: Vec<DatronCalStoreEntry>,
    pub sha256_hex: String,
}

impl DatronCalBackupManifest {
    pub fn compute_canonical_sha256(
        model: DatronModel,
        firmware_v3: &str,
        cal_message_x8: &str,
        resistance_base: DatronResistanceRangeBase,
        entries: &[DatronCalStoreEntry],
    ) -> String {
        let mut buf = String::with_capacity(entries.len() * 96 + 128);
        buf.push_str(&format!(
            "MODEL={}\nFW={}\nX8={}\nRBASE={:?}\n",
            model.short_name(),
            firmware_v3.trim(),
            cal_message_x8,
            resistance_base
        ));
        for e in entries {
            buf.push_str(&format!(
                "F{}R{}:X0={}|X1={}|X2={}|X3={}|X4={}|X5={}|X6={}\n",
                e.function.code(),
                e.range_code,
                e.x0_zero_cal.trim(),
                e.x1_gain_cal.trim(),
                e.x2_std_factor.trim(),
                e.x3_zero_off.trim(),
                e.x4_gain_off.trim(),
                e.x5_linearity.trim(),
                e.x6_ref_div.trim(),
            ));
        }
        sha256_hex(buf.as_bytes())
    }

    /// Recomputes the canonical SHA-256 digest and verifies it matches `self.sha256_hex`.
    pub fn verify_integrity(&self) -> bool {
        let expected = Self::compute_canonical_sha256(
            self.model,
            &self.firmware_v3,
            &self.cal_message_x8,
            self.resistance_base,
            &self.entries,
        );
        expected.eq_ignore_ascii_case(&self.sha256_hex)
    }
}

/// Section 8 range-by-range autocalibration action executed by `Datron4708Driver::run_autocal_step()`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum DatronAutocalStepRequest {
    /// Sends `O0W1=` and verifies rear `RUN / CALIBRATION ENABLE` switch is in `ENABLE` (`W1` in `V2=`).
    EnableCalMode,
    /// Transfers the external `10 V` master reference via `C2=` (`STD`), optionally entering its exact value via `M<val>C1=`.
    MasterStandardTransfer { true_10v_reference: Option<f64> },
    /// Performs `C3=` (`±0` / Precal zero) on the specified `(function, range_code)`.
    ZeroPrecal {
        function: DatronFunction,
        range_code: u8,
        remote_sense: bool,
    },
    /// Performs full-scale gain/characterization calibration (`C1=` `SET` non-nominal value + `C0=` `CAL`).
    GainCalibrate {
        function: DatronFunction,
        range_code: u8,
        negative_polarity: bool,
        true_standard_value: Option<f64>,
        frequency_hz: Option<f64>,
        remote_sense: bool,
    },
    /// Triggers `C4=` (DC Coarse Linearity) or `C5=` (DC Fine Linearity) on the specified DCV range.
    DcLinearity { range_code: u8, coarse: bool },
    /// Writes the 16-character non-volatile Aide-Memoire calibration date/stamp (`I<16char>=`) and verifies `X8=`.
    StampAideMemoire { message_16: String },
    /// Safely drops output to `O0` and exits calibration mode (`O0W0=`), verifying `W0` in `V2=`.
    DisableCalMode,
}

/// Verified outcome of a single Section 8 autocalibration step.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronAutocalStepResult {
    pub step_summary: String,
    pub status_v2: DatronStatusWord,
    pub stb: DatronStbDecoded,
    pub x0_zero_cal: Option<String>,
    pub x1_gain_cal: Option<String>,
    pub x8_stamp: Option<String>,
}

/// Driver errors surfaced by `Datron4708Driver`.
#[derive(Debug)]
pub enum DatronError {
    Transport(TransportError),
    SyntaxOrOptionRejected {
        context: String,
        stb: u8,
    },
    HardwareFaultOrOverload {
        context: String,
        stb: DatronStbDecoded,
    },
    CalSwitchLocked(String),
    InvalidParameter(String),
    Protocol(String),
}

impl fmt::Display for DatronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "Datron GPIB transport error: {e}"),
            Self::SyntaxOrOptionRejected { context, stb } => write!(
                f,
                "Datron rejected command ({context}): STB=0x{stb:02X} (bit 7 syntax/option error)"
            ),
            Self::HardwareFaultOrOverload { context, stb } => write!(
                f,
                "Datron hardware fault/overload ({context}): STB=0x{:02X} (err_code={:?})",
                stb.raw, stb.error_code
            ),
            Self::CalSwitchLocked(msg) => write!(f, "Datron calibration locked: {msg}"),
            Self::InvalidParameter(msg) => write!(f, "Datron invalid parameter: {msg}"),
            Self::Protocol(msg) => write!(f, "Datron protocol/readback error: {msg}"),
        }
    }
}

impl std::error::Error for DatronError {}

impl From<TransportError> for DatronError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

/// High-assurance IEEE-488 driver for Datron / Wavetek 4708 and 4808 standards.
pub struct Datron4708Driver<'a, S: GpibSession + ?Sized = dyn GpibSession> {
    session: &'a mut S,
    timeout: Duration,
    detected_model: Option<DatronModel>,
    resistance_base: Option<DatronResistanceRangeBase>,
}

impl<'a, S: GpibSession + ?Sized> Datron4708Driver<'a, S> {
    pub fn new(session: &'a mut S) -> Self {
        Self {
            session,
            timeout: DEFAULT_DATRON_TIMEOUT,
            detected_model: None,
            resistance_base: None,
        }
    }

    pub fn with_timeout(session: &'a mut S, timeout: Duration) -> Self {
        Self {
            session,
            timeout: timeout.max(DEFAULT_DATRON_TIMEOUT),
            detected_model: None,
            resistance_base: None,
        }
    }

    pub fn session_mut(&mut self) -> &mut S {
        self.session
    }

    pub fn cached_resistance_base(&self) -> Option<DatronResistanceRangeBase> {
        self.resistance_base
    }

    /// Reads and decodes the IEEE-488 Serial Poll Status Byte (`STB`).
    pub fn serial_poll(&mut self) -> Result<DatronStbDecoded, DatronError> {
        let raw = self.session.read_stb()?;
        Ok(DatronStbDecoded::decode(raw))
    }

    fn verify_stb_clean(&mut self, context: &str) -> Result<DatronStbDecoded, DatronError> {
        let stb = self.serial_poll()?;
        if stb.syntax_or_option_error {
            return Err(DatronError::SyntaxOrOptionRejected {
                context: context.to_string(),
                stb: stb.raw,
            });
        }
        if stb.error_mode || stb.main_reg_at_limit || stb.aux_reg_at_limit {
            return Err(DatronError::HardwareFaultOrOverload {
                context: context.to_string(),
                stb,
            });
        }
        Ok(stb)
    }

    /// Queries `V2=` and parses the instrument status word.
    pub fn query_status_v2(&mut self) -> Result<DatronStatusWord, DatronError> {
        let raw = self.session.query("V2=", self.timeout)?;
        DatronStatusWord::parse(&raw)
    }

    /// Queries `V0=` and parses `(numeric_value, unit_legend)`.
    pub fn query_output_v0(&mut self) -> Result<(f64, String), DatronError> {
        let raw = self.session.query("V0=", self.timeout)?;
        parse_datron_value_and_legend(&raw)
    }

    fn is_simulated(&self) -> bool {
        matches!(
            self.session.endpoint(),
            cal5700_transport::EndpointConfig::Simulated { .. }
        )
    }

    fn write_single_r2d2(&mut self, token_eq: &str) -> Result<(), DatronError> {
        self.session.write(token_eq, self.timeout)?;
        if !self.is_simulated() {
            std::thread::sleep(Duration::from_millis(15));
        }
        Ok(())
    }

    fn init_framing_single_tokens(&mut self) -> Result<DatronStbDecoded, DatronError> {
        self.write_single_r2d2("K0=")?;
        self.write_single_r2d2("L0=")?;
        self.write_single_r2d2("Q2=")?;
        self.verify_stb_clean("K0=/L0=/Q2= framing init")
    }

    /// Safe non-SCPI identification: configures `K0=`, `L0=`, `Q2=` individually (`CR+LF+EOI`,
    /// scientific + legend, SRQ off) and queries `V3=` (firmware part/issue), `V2=` (status word),
    /// and `X8=` (16-char cal stamp). Never sends `*IDN?` or chained R2D2 writes!
    pub fn identify(&mut self) -> Result<DatronIdentity, DatronError> {
        if self.session.is_desync_suspected() {
            self.session.clear()?;
        }
        let stb = self.init_framing_single_tokens()?;

        let v3_raw = self.session.query("V3=", self.timeout)?;
        let firmware_v3 = v3_raw.trim().to_string();
        let verified_opt = DatronModel::try_from_firmware_v3(&firmware_v3);
        let model = verified_opt.unwrap_or(DatronModel::Datron4808);
        self.detected_model = verified_opt;

        let status_v2 = self.query_status_v2()?;
        let x8_raw = self.session.query("X8=", self.timeout)?;
        let cal_message_x8 = strip_cr_lf(&x8_raw)
            .strip_prefix(' ')
            .unwrap_or_else(|| strip_cr_lf(&x8_raw))
            .to_string();

        Ok(DatronIdentity {
            model,
            model_verified: verified_opt.is_some(),
            firmware_v3,
            cal_message_x8,
            status_v2,
            stb,
        })
    }

    /// Places the Datron standard into `O0=` (Output OFF / Standby) and verifies `O0` via `V2=`.
    pub fn standby(&mut self) -> Result<DatronStatusWord, DatronError> {
        self.write_single_r2d2("O0=")?;
        let status = self.query_status_v2()?;
        if status.operate {
            return Err(DatronError::Protocol(format!(
                "Datron failed to enter O0 standby (V2={})",
                status.raw
            )));
        }
        Ok(status)
    }

    /// Resets the Datron 4708 / 4808 to safe post-run idle state (`0 V DC`, local sense `S0=`,
    /// local guard `G0=`, output OFF `O0=`) using single unchained IEEE-488 R2D2 writes.
    pub fn restore_safe_idle_state(&mut self) -> Result<DatronStatusWord, DatronError> {
        let _ = self.write_single_r2d2("O0=");
        let _ = self.write_single_r2d2("F0=");
        let _ = self.write_single_r2d2("R5=");
        let _ = self.write_single_r2d2("S0=");
        let _ = self.write_single_r2d2("G0=");
        let _ = self.write_single_r2d2("M+0.000000=");
        self.standby()
    }

    /// Safely in `O0` standby, selects `F4=`, `R2=` and queries `V0=` to detect whether
    /// `10 Ω..100 MΩ` map to `R2..R9` (`R2` ≈ `10 Ω`) or `R1..R8` (`R2` ≈ `100 Ω`).
    /// Never probes `R1` when `R2` already resolves the decade (avoiding timeouts on `R2..R9` 4808 units!).
    pub fn detect_resistance_range_base(
        &mut self,
    ) -> Result<DatronResistanceRangeBase, DatronError> {
        self.standby()?;

        self.write_single_r2d2("F4=")?;
        self.write_single_r2d2("R2=")?;
        let stb_r2 = self.serial_poll()?;
        let base = if !stb_r2.syntax_or_option_error && !stb_r2.error_mode {
            match self.session.query("V0=", self.timeout) {
                Ok(v0_str) => match parse_datron_value_and_legend(&v0_str) {
                    Ok((val, _)) if (50.0..=200.0).contains(&val.abs()) => {
                        DatronResistanceRangeBase::R1ToR8
                    }
                    Ok(_) => DatronResistanceRangeBase::R2ToR9,
                    Err(_) => DatronResistanceRangeBase::R2ToR9,
                },
                Err(_) => {
                    self.session.clear()?;
                    let _ = self.init_framing_single_tokens();
                    DatronResistanceRangeBase::R2ToR9
                }
            }
        } else {
            self.session.clear()?;
            let _ = self.init_framing_single_tokens();
            DatronResistanceRangeBase::R2ToR9
        };

        // Restore clean `O0` DCV `10 V` standby state using individual commands.
        self.write_single_r2d2("O0=")?;
        self.write_single_r2d2("F0=")?;
        self.write_single_r2d2("R6=")?;
        let _ = self.verify_stb_clean("restore O0=/F0=/R6= after F4 probe")?;
        self.resistance_base = Some(base);
        Ok(base)
    }

    /// Programs function, range, sense (`S0`/`S1`), guard (`G0`/`G1`), amplitude (`M` or `A0..A2`),
    /// and frequency (`H`) using strictly unchained individual `=` commands (required by 4808 firmware),
    /// executes `O1=` in its own bus transaction after setup, verifies `V2=` & `serial_poll()`,
    /// and returns the actual `V0=` readback (including true calibrated cardinal resistance in `F4`!).
    pub fn program_and_verify_output(
        &mut self,
        req: &DatronOutputRequest,
    ) -> Result<DatronVerifiedOutput, DatronError> {
        let two_step_hv = req.engage_output && req.requires_two_step_hv();

        // Pre-validate the full logical state against WriteGate safety envelopes BEFORE touching the bus!
        let mut gate_preview = format!("O0F{}R{}", req.function.code(), req.range_code);
        if let Some(card) = req.cardinal {
            if card > 2 {
                return Err(DatronError::InvalidParameter(format!(
                    "invalid Datron cardinal code A{card}"
                )));
            }
            gate_preview.push_str(&format!("A{card}"));
        } else if let Some(amp) = req.amplitude {
            if !amp.is_finite() {
                return Err(DatronError::InvalidParameter(
                    "non-finite Datron amplitude".into(),
                ));
            }
            gate_preview.push_str(&format!("M{}", format_datron_sci(amp)));
        } else if req.function == DatronFunction::Resistance {
            gate_preview.push_str("A1");
        }
        if let Some(freq) = req.frequency_hz {
            if !freq.is_finite() || freq <= 0.0 {
                return Err(DatronError::InvalidParameter(format!(
                    "invalid Datron AC frequency `{freq}` Hz"
                )));
            }
            gate_preview.push_str(&format!("H{freq:.1}"));
        }
        gate_preview.push('=');
        cal5700_transport::gate::check_gate(&gate_preview, self.session.gate_mode())?;

        // 1. Enter O0 standby first as an individual command
        self.write_single_r2d2("O0=")?;

        // 2. Guard & HV delay override (only when non-default or explicitly requested)
        if req.remote_guard {
            self.write_single_r2d2("G1=")?;
        }
        if req.override_hv_delay {
            self.write_single_r2d2("D1=")?;
        }

        // 3. Function & Range as individual commands
        self.write_single_r2d2(&format!("F{}=", req.function.code()))?;
        self.write_single_r2d2(&format!("R{}=", req.range_code))?;

        // 4. Cardinal (`A0..A2`) or Amplitude (`M<sci>`) as individual command
        if let Some(card) = req.cardinal {
            self.write_single_r2d2(&format!("A{card}="))?;
        } else if let Some(amp) = req.amplitude {
            self.write_single_r2d2(&format!("M{}=", format_datron_sci(amp)))?;
        } else if req.function == DatronFunction::Resistance {
            self.write_single_r2d2("A1=")?;
        }

        // 5. Frequency (`H<hz>=`) for AC functions
        if let Some(freq) = req.frequency_hz {
            if matches!(
                req.function,
                DatronFunction::AcVolts | DatronFunction::AcCurrent
            ) {
                self.write_single_r2d2(&format!("H{freq:.1}="))?;
            }
        }

        // 6. Local/Remote Sense (`S0=` required on Current and on DCV/ACV <= 100 mV `R1..R4`)
        let allow_s1 = match req.function {
            DatronFunction::Resistance => true,
            DatronFunction::DcVolts | DatronFunction::AcVolts => req.range_code >= 5,
            DatronFunction::DcCurrent | DatronFunction::AcCurrent => false,
        };
        let eff_sense = req.remote_sense && allow_s1;
        self.write_single_r2d2(if eff_sense { "S1=" } else { "S0=" })?;

        let mut stb = self.verify_stb_clean(&gate_preview)?;

        // 7. Engage `O1=` as its own dedicated command transaction
        if req.engage_output {
            if two_step_hv && !req.override_hv_delay && !self.is_simulated() {
                std::thread::sleep(Duration::from_millis(3200));
            }
            self.write_single_r2d2("O1=")?;
            stb = self.verify_stb_clean("O1= output engage")?;
        }

        let mut status = self.query_status_v2()?;
        // On 4808 hardware with `D0` safety delay active on >=10 V / HV ranges, re-assert `O1=` after delay if still `O0`
        if req.engage_output && !status.operate && !self.is_simulated() {
            std::thread::sleep(Duration::from_millis(3200));
            self.write_single_r2d2("O1=")?;
            stb = self.verify_stb_clean("O1= post-delay engage")?;
            status = self.query_status_v2()?;
        }

        if status.function != req.function {
            return Err(DatronError::Protocol(format!(
                "Datron function mismatch: expected {:?}, got {:?} (V2={})",
                req.function, status.function, status.raw
            )));
        }
        if status.range_code != req.range_code {
            return Err(DatronError::Protocol(format!(
                "Datron range mismatch: expected R{}, got R{} (V2={})",
                req.range_code, status.range_code, status.raw
            )));
        }
        if status.operate != req.engage_output {
            return Err(DatronError::Protocol(format!(
                "Datron operate mismatch: expected O{}, got O{} (V2={})",
                u8::from(req.engage_output),
                u8::from(status.operate),
                status.raw
            )));
        }

        let (readback_value, readback_unit) = self.query_output_v0()?;
        let frequency_hz = if matches!(
            req.function,
            DatronFunction::AcVolts | DatronFunction::AcCurrent
        ) {
            let v1_raw = self.session.query("V1=", self.timeout)?;
            let (f_val, _) = parse_datron_value_and_legend(&v1_raw)?;
            Some(f_val)
        } else {
            None
        };

        Ok(DatronVerifiedOutput {
            readback_value,
            readback_unit,
            frequency_hz,
            status,
            stb,
            used_two_step_hv: two_step_hv,
        })
    }

    /// Queries internal specification tolerance `(rel_pu, lower_limit, upper_limit)` for
    /// `interval_idx` (`0` = `24h`, `1` = `90d`, `2` = `1y`) via `P0..P2` and `U0..U5`.
    pub fn query_spec_limits(&mut self, interval_idx: u8) -> Result<(f64, f64, f64), DatronError> {
        if interval_idx > 2 {
            return Err(DatronError::InvalidParameter(format!(
                "Datron spec interval index {interval_idx} out of range 0..=2"
            )));
        }
        let p_raw = self
            .session
            .query(&format!("P{interval_idx}="), self.timeout)?;
        let u_lo_raw = self
            .session
            .query(&format!("U{interval_idx}="), self.timeout)?;
        let u_hi_raw = self
            .session
            .query(&format!("U{}=", interval_idx + 3), self.timeout)?;
        let (rel_pu, _) = parse_datron_value_and_legend(&p_raw)?;
        let (lo, _) = parse_datron_value_and_legend(&u_lo_raw)?;
        let (hi, _) = parse_datron_value_and_legend(&u_hi_raw)?;
        Ok((rel_pu, lo, hi))
    }

    /// Safely places the standard in `O0` standby, iterates across all active functions and ranges,
    /// reads `X0..X6` calibration stores + `X8` aide-memoire message, and seals a SHA-256 manifest.
    pub fn backup_calibration_stores(&mut self) -> Result<DatronCalBackupManifest, DatronError> {
        let id = self.identify()?;
        let res_base = match self.resistance_base {
            Some(b) => b,
            None => self.detect_resistance_range_base()?,
        };
        self.standby()?;

        let dci_ranges: &[u8] = match id.model {
            DatronModel::Datron4808 => &[1, 2, 3, 4, 5, 6],
            DatronModel::Datron4708 => &[1, 2, 3, 4, 5],
        };
        let aci_ranges: &[u8] = match id.model {
            DatronModel::Datron4808 => &[1, 2, 3, 4, 5, 6],
            DatronModel::Datron4708 => &[1, 2, 3, 4, 5],
        };
        let res_ranges = res_base.all_range_codes();

        let groups: &[(DatronFunction, &[u8])] = &[
            (DatronFunction::DcVolts, &[1, 2, 3, 4, 5, 6, 7, 8]),
            (DatronFunction::AcVolts, &[2, 3, 4, 5, 6, 7, 8]),
            (DatronFunction::DcCurrent, dci_ranges),
            (DatronFunction::AcCurrent, aci_ranges),
            (DatronFunction::Resistance, &res_ranges),
        ];

        let mut entries = Vec::with_capacity(38);
        for &(func, ranges) in groups {
            self.write_single_r2d2("O0=")?;
            self.write_single_r2d2(&format!("F{}=", func.code()))?;
            for &r in ranges {
                let sel_cmd = format!("R{r}=");
                self.write_single_r2d2(&sel_cmd)?;
                let stb = self.serial_poll()?;
                if stb.syntax_or_option_error || stb.error_mode {
                    // Uninstalled optional range (e.g. Opt 60 10A not fitted): clear, restore framing, and skip cleanly.
                    self.session.clear()?;
                    let _ = self.init_framing_single_tokens();
                    self.write_single_r2d2("O0=")?;
                    self.write_single_r2d2(&format!("F{}=", func.code()))?;
                    continue;
                }

                let x0 = strip_cr_lf(&self.session.query("X0=", self.timeout)?).to_string();
                let x1 = strip_cr_lf(&self.session.query("X1=", self.timeout)?).to_string();
                let x2 = strip_cr_lf(&self.session.query("X2=", self.timeout)?).to_string();
                let x3 = strip_cr_lf(&self.session.query("X3=", self.timeout)?).to_string();
                let x4 = strip_cr_lf(&self.session.query("X4=", self.timeout)?).to_string();
                let x5 = strip_cr_lf(&self.session.query("X5=", self.timeout)?).to_string();
                let x6 = strip_cr_lf(&self.session.query("X6=", self.timeout)?).to_string();

                entries.push(DatronCalStoreEntry {
                    function: func,
                    range_code: r,
                    x0_zero_cal: x0,
                    x1_gain_cal: x1,
                    x2_std_factor: x2,
                    x3_zero_off: x3,
                    x4_gain_off: x4,
                    x5_linearity: x5,
                    x6_ref_div: x6,
                });
            }
        }

        // Restore safe `O0` DCV `10 V` standby using individual commands.
        self.write_single_r2d2("O0=")?;
        self.write_single_r2d2("F0=")?;
        self.write_single_r2d2("R6=")?;
        let _ = self.verify_stb_clean("restore O0=/F0=/R6= after cal store backup")?;

        let sha256_hex = DatronCalBackupManifest::compute_canonical_sha256(
            id.model,
            &id.firmware_v3,
            &id.cal_message_x8,
            res_base,
            &entries,
        );

        Ok(DatronCalBackupManifest {
            captured_at: Utc::now(),
            model: id.model,
            firmware_v3: id.firmware_v3,
            cal_message_x8: id.cal_message_x8,
            resistance_base: res_base,
            entries,
            sha256_hex,
        })
    }

    /// Executes a Section 8 range-by-range autocalibration step (`W1=`, `C2=` `STD`, `C3=` `±0`,
    /// `C1=` `SET`, `C0=` `CAL`, `C4=`/`C5=` Lin, `I<16char>=`, `W0=`), checking `serial_poll()`
    /// and `V2=` after each bus transaction.
    pub fn run_autocal_step(
        &mut self,
        step: &DatronAutocalStepRequest,
    ) -> Result<DatronAutocalStepResult, DatronError> {
        match step {
            DatronAutocalStepRequest::EnableCalMode => {
                self.write_single_r2d2("O0=")?;
                self.write_single_r2d2("W1=")?;
                let stb = self.serial_poll()?;
                if stb.syntax_or_option_error {
                    self.session.clear()?;
                    let _ = self.init_framing_single_tokens();
                    return Err(DatronError::CalSwitchLocked(
                        "W1= rejected (verify rear RUN / CALIBRATION ENABLE keyswitch is in ENABLE)"
                            .into(),
                    ));
                }
                let status_v2 = self.query_status_v2()?;
                if !status_v2.cal_enabled_w1 {
                    return Err(DatronError::CalSwitchLocked(format!(
                        "W1 not active in V2 status word: {}",
                        status_v2.raw
                    )));
                }
                Ok(DatronAutocalStepResult {
                    step_summary: "Calibration mode enabled (W1)".to_string(),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: None,
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::MasterStandardTransfer { true_10v_reference } => {
                self.ensure_w1_active()?;
                if let Some(ref_v) = *true_10v_reference {
                    self.write_single_r2d2(&format!("M{}=", format_datron_sci(ref_v)))?;
                    self.write_single_r2d2("C1=")?;
                    let _ = self.verify_stb_clean("M<10V>= / C1= master ref SET")?;
                }
                self.write_single_r2d2("C2=")?;
                let stb = self.verify_stb_clean("C2= STD master reference transfer")?;
                let status_v2 = self.query_status_v2()?;
                let x2 = strip_cr_lf(&self.session.query("X2=", self.timeout)?).to_string();
                Ok(DatronAutocalStepResult {
                    step_summary: format!("Master STD transfer complete (X2={})", x2.trim()),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: Some(x2),
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::ZeroPrecal {
                function,
                range_code,
                remote_sense,
            } => {
                self.ensure_w1_active()?;
                let req = DatronOutputRequest {
                    function: *function,
                    range_code: *range_code,
                    amplitude: None,
                    cardinal: Some(0), // A0 Zero
                    frequency_hz: None,
                    remote_sense: *remote_sense,
                    remote_guard: false,
                    override_hv_delay: false,
                    engage_output: true,
                };
                let _ = self.program_and_verify_output(&req)?;
                self.session.write("C3=", self.timeout)?;
                let stb = self.verify_stb_clean("C3= zero precal trigger")?;
                let x0 = strip_cr_lf(&self.session.query("X0=", self.timeout)?).to_string();
                let status_v2 = self.standby()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!(
                        "Zero precal C3 complete on {:?} R{}",
                        function, range_code
                    ),
                    status_v2,
                    stb,
                    x0_zero_cal: Some(x0),
                    x1_gain_cal: None,
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::GainCalibrate {
                function,
                range_code,
                negative_polarity,
                true_standard_value,
                frequency_hz,
                remote_sense,
            } => {
                self.ensure_w1_active()?;
                let cardinal = if *negative_polarity { 2 } else { 1 };
                let req = DatronOutputRequest {
                    function: *function,
                    range_code: *range_code,
                    amplitude: None,
                    cardinal: Some(cardinal),
                    frequency_hz: *frequency_hz,
                    remote_sense: *remote_sense,
                    remote_guard: false,
                    override_hv_delay: false,
                    engage_output: true,
                };
                let _ = self.program_and_verify_output(&req)?;

                if let Some(std_val) = *true_standard_value {
                    self.write_single_r2d2(&format!("M{}=", format_datron_sci(std_val)))?;
                    self.write_single_r2d2("C1=")?;
                    let _ = self.verify_stb_clean("M<std>= / C1= SET non-nominal standard")?;
                }

                self.write_single_r2d2("C0=")?;
                let stb = self.verify_stb_clean("C0= CAL gain trigger")?;
                let x1 = strip_cr_lf(&self.session.query("X1=", self.timeout)?).to_string();
                let status_v2 = self.standby()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!(
                        "Gain cal C0 complete on {:?} R{} (A{cardinal})",
                        function, range_code
                    ),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: Some(x1),
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::DcLinearity { range_code, coarse } => {
                self.ensure_w1_active()?;
                self.write_single_r2d2("O0=")?;
                self.write_single_r2d2("F0=")?;
                let sel = format!("R{range_code}=");
                self.write_single_r2d2(&sel)?;
                let _ = self.verify_stb_clean(&sel)?;
                let trig = if *coarse { "C4=" } else { "C5=" };
                self.write_single_r2d2(trig)?;
                let stb = self.verify_stb_clean(trig)?;
                let x5 = strip_cr_lf(&self.session.query("X5=", self.timeout)?).to_string();
                let status_v2 = self.standby()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!("DC linearity {trig} complete on R{range_code}"),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: Some(x5),
                    x8_stamp: None,
                })
            }
            DatronAutocalStepRequest::StampAideMemoire { message_16 } => {
                // `I<16 chars>=` requires `W1` to have been active in a PRIOR command string!
                self.ensure_w1_active()?;
                if !message_16
                    .bytes()
                    .all(|b| (0x20..=0x7E).contains(&b) && b != b'=' && b != b';')
                {
                    return Err(DatronError::InvalidParameter(
                        "Aide-Memoire message must contain printable ASCII without `=` or `;`"
                            .into(),
                    ));
                }
                let padded: String = format!("{message_16:<16}").chars().take(16).collect();
                let cmd = format!("I{padded}=");
                self.session.write(&cmd, self.timeout)?;
                let stb = self.verify_stb_clean("I<16char>= Aide-Memoire NVM write")?;
                let x8_raw = self.session.query("X8=", self.timeout)?;
                let x8 = strip_cr_lf(&x8_raw)
                    .strip_prefix(' ')
                    .unwrap_or_else(|| strip_cr_lf(&x8_raw))
                    .to_string();
                let status_v2 = self.query_status_v2()?;
                Ok(DatronAutocalStepResult {
                    step_summary: format!("Aide-Memoire X8 stamped: {x8:?}"),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: None,
                    x8_stamp: Some(x8),
                })
            }
            DatronAutocalStepRequest::DisableCalMode => {
                self.write_single_r2d2("O0=")?;
                self.write_single_r2d2("W0=")?;
                let stb = self.verify_stb_clean("O0=/W0= disable cal mode")?;
                let status_v2 = self.query_status_v2()?;
                if status_v2.cal_enabled_w1 || status_v2.operate {
                    return Err(DatronError::Protocol(format!(
                        "Datron failed to exit cal mode / standby (V2={})",
                        status_v2.raw
                    )));
                }
                Ok(DatronAutocalStepResult {
                    step_summary: "Calibration mode disabled (O0 / W0)".to_string(),
                    status_v2,
                    stb,
                    x0_zero_cal: None,
                    x1_gain_cal: None,
                    x8_stamp: None,
                })
            }
        }
    }

    fn ensure_w1_active(&mut self) -> Result<(), DatronError> {
        let status = self.query_status_v2()?;
        if !status.cal_enabled_w1 {
            self.session.write("W1=", self.timeout)?;
            let stb = self.serial_poll()?;
            if stb.syntax_or_option_error {
                self.session.clear()?;
                return Err(DatronError::CalSwitchLocked(
                    "W1= rejected (rear RUN / CALIBRATION ENABLE switch in RUN)".into(),
                ));
            }
            let recheck = self.query_status_v2()?;
            if !recheck.cal_enabled_w1 {
                return Err(DatronError::CalSwitchLocked(
                    "W1 failed to latch in V2 status word".into(),
                ));
            }
        }
        Ok(())
    }

    /// Captures a complete `DatronLiveState` telemetry snapshot for GUI display.
    pub fn snapshot_live_state(&mut self) -> Result<DatronLiveState, DatronError> {
        let id = self.identify()?;
        let (output_value, output_unit) = self.query_output_v0()?;
        let frequency_hz = if matches!(
            id.status_v2.function,
            DatronFunction::AcVolts | DatronFunction::AcCurrent
        ) {
            let v1 = self.session.query("V1=", self.timeout)?;
            parse_datron_value_and_legend(&v1).ok().map(|(f, _)| f)
        } else {
            None
        };
        let stb = self.serial_poll()?;

        Ok(DatronLiveState {
            updated_at: Utc::now(),
            model: id.model,
            firmware_v3: id.firmware_v3,
            cal_message_x8: id.cal_message_x8,
            operate: id.status_v2.operate,
            high_voltage_active: stb.high_voltage_active,
            function: id.status_v2.function,
            range_code: id.status_v2.range_code,
            autorange: id.status_v2.autorange,
            output_value,
            output_unit,
            frequency_hz,
            remote_sense: id.status_v2.remote_sense,
            remote_guard: id.status_v2.remote_guard,
            cal_enabled_w1: id.status_v2.cal_enabled_w1,
            stb,
        })
    }
}

fn strip_cr_lf(s: &str) -> &str {
    s.trim_end_matches(['\r', '\n'])
}

fn format_datron_sci(val: f64) -> String {
    let v = if val == 0.0 { 0.0 } else { val };
    let raw = format!("{v:.7e}");
    if let Some((mant, exp_str)) = raw.split_once('e') {
        if let Ok(exp) = exp_str.parse::<i32>() {
            let sign = if exp < 0 { '-' } else { '+' };
            let abs_exp = exp.unsigned_abs();
            return format!("{mant}e{sign}{abs_exp:02}");
        }
    }
    raw
}

/// Parses Datron `V0=` / `V1=` / `P0=` / `U0=` responses such as `" +1.0000018E+04R \r\n"`.
pub fn parse_datron_value_and_legend(raw: &str) -> Result<(f64, String), DatronError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(DatronError::Protocol("empty Datron numeric reply".into()));
    }
    let bytes = trimmed.as_bytes();
    let mut p = 0usize;
    if bytes[p] == b'+' || bytes[p] == b'-' {
        p += 1;
    }
    while p < bytes.len() && (bytes[p].is_ascii_digit() || bytes[p] == b'.') {
        p += 1;
    }
    if p < bytes.len() && (bytes[p] == b'E' || bytes[p] == b'e') {
        p += 1;
        if p < bytes.len() && (bytes[p] == b'+' || bytes[p] == b'-') {
            p += 1;
        }
        while p < bytes.len() && bytes[p].is_ascii_digit() {
            p += 1;
        }
    }
    let num_slice = &trimmed[..p];
    let unit_slice = trimmed[p..].trim();
    let val = num_slice.parse::<f64>().map_err(|_| {
        DatronError::Protocol(format!("failed to parse Datron numeric reply {trimmed:?}"))
    })?;
    if !val.is_finite() {
        return Err(DatronError::Protocol(format!(
            "non-finite Datron numeric reply {trimmed:?}"
        )));
    }
    Ok((val, unit_slice.to_string()))
}

// ============================================================================
// Pure-Rust FIPS 180-4 SHA-256 Digest Helper (Zero External Crate Risk)
// ============================================================================

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, word_bytes) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word_bytes[0], word_bytes[1], word_bytes[2], word_bytes[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let mut a = h[0];
        let mut b = h[1];
        let mut c = h[2];
        let mut d = h[3];
        let mut e = h[4];
        let mut f = h[5];
        let mut g = h[6];
        let mut hh = h[7];

        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use cal5700_transport::{
        BusDirection, BusMonitor, EndpointConfig, SimBench, SimSession, WriteGateMode,
    };
    use parking_lot::Mutex;
    use std::sync::Arc;

    #[test]
    fn fips_sha256_vectors_match() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn identify_and_detect_resistance_base_on_4808_and_4708_never_send_idn() {
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let verify = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        };

        // 1. Test 4808 with standard R2..R9 resistance mapping
        let mut sess4808 = SimSession::with_monitor(
            "datron4808",
            EndpointConfig::Simulated {
                profile: "4808".into(),
                pad: 16,
            },
            verify,
            bench.clone(),
            16,
            monitor.clone(),
        );
        {
            let mut drv = Datron4708Driver::new(&mut sess4808);
            let id = drv.identify().expect("identify 4808");
            assert_eq!(id.model, DatronModel::Datron4808);
            assert_eq!(id.firmware_v3, "890088 - 06");
            assert_eq!(id.cal_message_x8.len(), 16);
            assert!(!id.status_v2.operate);

            let base_std = drv
                .detect_resistance_range_base()
                .expect("detect R2..R9 base");
            assert_eq!(base_std, DatronResistanceRangeBase::R2ToR9);
            assert_eq!(base_std.range_code_for_nominal_ohms(10_000.0).unwrap(), 5);
        }

        // 2. Flip simulator to alternate R1..R8 mapping + 4708 profile and re-detect
        bench.lock().datron.resistance_uses_r1_to_r8 = true;
        let mut sess4708 = SimSession::with_monitor(
            "datron4708",
            EndpointConfig::Simulated {
                profile: "4708".into(),
                pad: 16,
            },
            verify,
            bench.clone(),
            16,
            monitor.clone(),
        );
        {
            let mut drv = Datron4708Driver::new(&mut sess4708);
            let id = drv.identify().expect("identify 4708");
            assert_eq!(id.model, DatronModel::Datron4708);
            assert_eq!(id.firmware_v3, "890077 - 04");

            let base_alt = drv
                .detect_resistance_range_base()
                .expect("detect R1..R8 base");
            assert_eq!(base_alt, DatronResistanceRangeBase::R1ToR8);
            assert_eq!(base_alt.range_code_for_nominal_ohms(10_000.0).unwrap(), 4);
        }

        // Verify ZERO `*IDN?`, `*RST`, `*CLS`, or `*OPC?` commands ever left the driver!
        while let Ok(ev) = rx.try_recv() {
            if ev.direction == BusDirection::Tx {
                assert!(
                    !ev.payload.contains('*'),
                    "SCPI command `{}` must never be sent to Datron!",
                    ev.payload
                );
            }
        }
    }

    #[test]
    fn program_hv_two_step_cardinal_ohms_backup_and_autocal_against_sim3458a() {
        let t = Duration::from_millis(200);
        let bench = Arc::new(Mutex::new(SimBench::new()));
        let cal_hv = WriteGateMode::CalibrationUnlocked {
            allow_hv_above_100v: true,
            allow_wizard_cco: false,
        };
        let verify_hv = WriteGateMode::VerificationOutput {
            allow_hv_above_100v: true,
        };

        let mut dat_sess = SimSession::new(
            "datron4808",
            EndpointConfig::Simulated {
                profile: "4808".into(),
                pad: 16,
            },
            cal_hv,
            bench.clone(),
            16,
        );
        let mut dmm_sess = SimSession::new(
            "hp3458a",
            EndpointConfig::Simulated {
                profile: "3458A".into(),
                pad: 22,
            },
            verify_hv,
            bench.clone(),
            22,
        );

        let mut drv = Datron4708Driver::new(&mut dat_sess);
        let _ = drv.identify().unwrap();

        // 1. Pre-calibration backup manifest with SHA-256 integrity check
        let manifest = drv.backup_calibration_stores().expect("backup cal stores");
        assert_eq!(manifest.model, DatronModel::Datron4808);
        assert!(manifest.entries.len() >= 35);
        assert!(manifest.verify_integrity());

        // 2. Two-step High-Voltage 1000 V DCV output coupled into Sim3458A
        let out_1000v = drv
            .program_and_verify_output(&DatronOutputRequest::dcv(8, 1000.0, true, true))
            .expect("1000 V HV output");
        assert!(out_1000v.used_two_step_hv);
        assert!(out_1000v.stb.high_voltage_active);
        assert!((out_1000v.readback_value - 1000.0).abs() < 1e-6);

        dmm_sess
            .write("DCV 1000; NPLC 10; TARM HOLD; TARM SGL", t)
            .unwrap();
        let dmm_hv: f64 = dmm_sess.read_to_eoi(t).unwrap().parse().unwrap();
        assert!((dmm_hv - 1000.0).abs() < 0.05, "got {dmm_hv}");

        // 3. Cardinal 10 kOhm (`F4` `R5`) returns true calibrated resistance via `V0=`
        let out_10k = drv
            .program_and_verify_output(&DatronOutputRequest::resistance_cardinal(
                5, false, true, true,
            ))
            .expect("10 kOhm cardinal output");
        assert!(!out_10k.used_two_step_hv);
        assert!((out_10k.readback_value - 10_000.018).abs() < 1e-4);
        assert_eq!(out_10k.readback_unit, "R");

        let stby = drv.standby().unwrap();
        assert!(!stby.operate);

        // 4. Section 8 Autocalibration workflow (`W1=`, `C2=`, `C3=`, `C1=`+`C0=`, `I<16char>=`, `W0=`)
        drv.run_autocal_step(&DatronAutocalStepRequest::EnableCalMode)
            .expect("enable W1");
        drv.run_autocal_step(&DatronAutocalStepRequest::MasterStandardTransfer {
            true_10v_reference: Some(10.000_005),
        })
        .expect("STD C2");
        drv.run_autocal_step(&DatronAutocalStepRequest::ZeroPrecal {
            function: DatronFunction::DcVolts,
            range_code: 6,
            remote_sense: true,
        })
        .expect("Zero C3");
        drv.run_autocal_step(&DatronAutocalStepRequest::GainCalibrate {
            function: DatronFunction::DcVolts,
            range_code: 6,
            negative_polarity: false,
            true_standard_value: Some(10.000_000),
            frequency_hz: None,
            remote_sense: true,
        })
        .expect("Gain C0 DCV 10V");
        drv.run_autocal_step(&DatronAutocalStepRequest::GainCalibrate {
            function: DatronFunction::Resistance,
            range_code: 5,
            negative_polarity: false,
            true_standard_value: Some(10_000.042),
            frequency_hz: None,
            remote_sense: true,
        })
        .expect("Gain C0 OHM 10k");

        let stamp_res = drv
            .run_autocal_step(&DatronAutocalStepRequest::StampAideMemoire {
                message_16: "2026-12-07 CAL".to_string(),
            })
            .expect("stamp X8");
        assert_eq!(stamp_res.x8_stamp.as_deref(), Some("2026-12-07 CAL  "));

        drv.run_autocal_step(&DatronAutocalStepRequest::DisableCalMode)
            .expect("disable W0");

        // Verify post-cal 10 V DCV residual < 0.8 ppm and updated 10 kOhm true value = 10000.042 Ohm!
        let _ = drv
            .program_and_verify_output(&DatronOutputRequest::dcv(6, 10.0, true, true))
            .unwrap();
        dmm_sess.write("DCV 10; NPLC 50; TARM SGL", t).unwrap();
        let post_10v: f64 = dmm_sess.read_to_eoi(t).unwrap().parse().unwrap();
        let post_ppm = ((post_10v - 10.0) / 10.0).abs() * 1e6;
        assert!(post_ppm < 0.8, "expected sub-ppm residual, got {post_ppm}");

        let post_10k = drv
            .program_and_verify_output(&DatronOutputRequest::resistance_cardinal(
                5, false, true, false,
            ))
            .unwrap();
        assert!((post_10k.readback_value - 10_000.042).abs() < 1e-4);
    }
}
