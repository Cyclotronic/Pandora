//! Keithley Model 2002 SCPI-1991.0 command builders, response parsers, identification,
//! and error-queue handling.

use super::{
    Keithley2002AcDetector, Keithley2002AutozeroType, Keithley2002DataElement, Keithley2002Driver,
    Keithley2002Error, Keithley2002FilterType, Keithley2002Function, Keithley2002LiveState,
    Keithley2002Options, KEITHLEY2002_MAX_DIGITS, KEITHLEY2002_MAX_FILTER_COUNT,
    KEITHLEY2002_MAX_NPLC, KEITHLEY2002_MIN_DIGITS, KEITHLEY2002_MIN_FILTER_COUNT,
    KEITHLEY2002_MIN_NPLC, KEITHLEY2002_OVERLOAD_THRESHOLD,
};
use crate::HardwareStateCertainty;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Parsed `*IDN?` response from a Keithley Model 2002 (`2002-900-01` §3.10).
///
/// Format: `KEITHLEY INSTRUMENTS INC., MODEL 2002, <serial>, <main_fw>/<disp_fw>`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2002Identity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware_main: String,
    pub firmware_display: String,
    pub raw: String,
}

impl Keithley2002Identity {
    pub fn firmware_display_str(&self) -> String {
        if self.firmware_display.is_empty() {
            self.firmware_main.clone()
        } else if self.firmware_main.is_empty() {
            self.firmware_display.clone()
        } else {
            format!("{}/{}", self.firmware_main, self.firmware_display)
        }
    }
}

/// Parses and validates a Keithley Model 2002 `*IDN?` response.
pub fn parse_idn_reply(raw: &str) -> Result<Keithley2002Identity, Keithley2002Error> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if parts.len() < 4 {
        return Err(Keithley2002Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let mfg = parts[0];
    let model = parts[1];
    let serial = parts[2];
    let fw = parts[3];

    let mfg_up = mfg.to_ascii_uppercase();
    let model_up = model.to_ascii_uppercase();
    if !mfg_up.contains("KEITHLEY") || !model_up.contains("2002") {
        return Err(Keithley2002Error::UnexpectedIdentity(trimmed.to_string()));
    }

    let (fw_main, fw_disp) = match fw.split_once('/') {
        Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
        None => (fw.to_string(), String::new()),
    };

    Ok(Keithley2002Identity {
        manufacturer: mfg.to_string(),
        model: model.to_string(),
        serial: serial.to_string(),
        firmware_main: fw_main,
        firmware_display: fw_disp,
        raw: trimmed.to_string(),
    })
}

/// Parses one `:SYSTem:ERRor?` FIFO queue reply (`<code>,"<message>"`).
pub fn parse_error_reply(raw: &str) -> Result<(i32, String), Keithley2002Error> {
    let trimmed = raw.trim();
    let (code_str, msg_str) = match trimmed.split_once(',') {
        Some((c, m)) => (c.trim(), m.trim()),
        None => (trimmed, ""),
    };
    let code = code_str.parse::<i32>().map_err(|e| {
        Keithley2002Error::Parse(format!("Unreadable :SYST:ERR? code ({trimmed:?}): {e}"))
    })?;
    let msg = msg_str
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string();
    Ok((code, msg))
}

/// Parses a single ASCII numeric reading returned by `:READ?`, `:FETCh?`, `:MEASure?`, or `:DATA?`.
///
/// Handles optional trailing unit/status tokens (e.g. `"+1.00000000E+01VDC,..."`) and detects
/// the Keithley 2002 overflow sentinel `+9.9E37`.
pub fn parse_reading_reply(raw: &str) -> Result<f64, Keithley2002Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Keithley2002Error::Parse(
            "Empty reading reply from Keithley 2002".to_string(),
        ));
    }
    let first_field = trimmed.split(',').next().unwrap_or(trimmed).trim();
    // Extract the leading numeric float prefix in case `:FORMat:ELEMents` includes `UNIT`.
    let num_len = first_field
        .bytes()
        .take_while(|&b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
        .count();
    let num_slice = &first_field[..num_len];
    let val = num_slice.parse::<f64>().map_err(|e| {
        Keithley2002Error::Parse(format!(
            "Unreadable Keithley 2002 reading ({trimmed:?}): {e}"
        ))
    })?;
    if !val.is_finite() {
        return Err(Keithley2002Error::Parse(format!(
            "Non-finite Keithley 2002 reading: {trimmed:?}"
        )));
    }
    if val.abs() >= KEITHLEY2002_OVERLOAD_THRESHOLD {
        return Err(Keithley2002Error::Overload);
    }
    Ok(val)
}

/// Builds `:SENSe:FUNCtion '<name>'`.
pub fn build_select_function_cmd(func: Keithley2002Function) -> String {
    format!(":SENS:FUNC '{}'", func.scpi_func_name())
}

/// Builds `:SENSe:<func>:RANGe:AUTO ON` or fixed `:SENSe:<func>:RANGe:AUTO OFF; :SENSe:<func>:RANGe <val>`.
pub fn build_range_cmd(
    func: Keithley2002Function,
    range: Option<f64>,
) -> Result<String, Keithley2002Error> {
    if !func.supports_manual_range() {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Function {:?} does not support manual :RANGe selection",
            func
        )));
    }
    let prefix = func.scpi_sense_prefix();
    match range {
        None => Ok(format!(":SENS:{prefix}:RANG:AUTO ON")),
        Some(r) => {
            if !r.is_finite() || r <= 0.0 {
                return Err(Keithley2002Error::InvalidParameter(format!(
                    "Range must be finite and > 0, got {r}"
                )));
            }
            let r_str = format_scpi_range_value(r);
            Ok(format!(
                ":SENS:{prefix}:RANG:AUTO OFF; :SENS:{prefix}:RANG {r_str}"
            ))
        }
    }
}

/// Formats a Keithley 2002 manual range value in clean plain decimal (e.g. `0.2`, `2`, `20`,
/// `200`, `1000`, `0.0002`) so SCPI-1991.0 parsers never receive signless exponents like `2E0`.
fn format_scpi_range_value(r: f64) -> String {
    if r >= 1.0 && (r - r.round()).abs() <= r * 1e-12 {
        format!("{}", r.round() as u64)
    } else if (1e-4..1e9).contains(&r) {
        let s = format!("{r:.6}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        trimmed.to_string()
    } else {
        format!("{r:E}")
    }
}

/// Builds `:SENSe:<func>:NPLCycles <n>` with manual-verified `[0.01, 50.0]` bounds.
pub fn build_nplc_cmd(func: Keithley2002Function, nplc: f64) -> Result<String, Keithley2002Error> {
    if !func.supports_nplc_and_filter() {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Function {:?} does not support :NPLCycles",
            func
        )));
    }
    if !nplc.is_finite() || !(KEITHLEY2002_MIN_NPLC..=KEITHLEY2002_MAX_NPLC).contains(&nplc) {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "NPLC {nplc} out of Keithley 2002 range [{KEITHLEY2002_MIN_NPLC}, {KEITHLEY2002_MAX_NPLC}]"
        )));
    }
    Ok(format!(":SENS:{}:NPLC {nplc:.4}", func.scpi_sense_prefix()))
}

/// Builds `:SENSe:<VOLT|CURR>:AC:DETector:FUNCtion` and `:BANDwidth` commands
/// per Keithley 2002 manual §3.18.3 for AC voltage and AC current measurements.
pub fn build_ac_detector_cmd(
    func: Keithley2002Function,
    expected_freq_hz: Option<f64>,
) -> Option<String> {
    if !matches!(
        func,
        Keithley2002Function::AcVolts | Keithley2002Function::AcCurrent
    ) {
        return None;
    }
    let prefix = func.scpi_sense_prefix();
    let max_bw = if matches!(func, Keithley2002Function::AcVolts) {
        2_000_000.0
    } else {
        100_000.0
    };
    let freq = expected_freq_hz
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(1000.0);
    let det_func = if matches!(func, Keithley2002Function::AcVolts) && freq < 20.0 {
        "LFRM"
    } else {
        "RMS"
    };
    let band_hz: f64 = if freq < 20.0 {
        1.0
    } else if freq < 300.0 {
        20.0
    } else {
        300.0
    };
    let band_hz = band_hz.min(max_bw);
    Some(format!(
        ":SENS:{prefix}:DET:FUNC {det_func}; :SENS:{prefix}:DET:BAND {band_hz:.1}"
    ))
}

/// Builds `:SENSe:<func>:DIGits <n>` with per-function manual-verified bounds:
/// `4..=5` for Frequency, `4..=7` for Temperature, and `4..=9` for all other functions.
pub fn build_digits_cmd(
    func: Keithley2002Function,
    digits: u8,
) -> Result<String, Keithley2002Error> {
    let max_digits = match func {
        Keithley2002Function::Frequency => 5,
        Keithley2002Function::Temperature => 7,
        _ => KEITHLEY2002_MAX_DIGITS,
    };
    if !(KEITHLEY2002_MIN_DIGITS..=max_digits).contains(&digits) {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Digits {digits} out of Keithley 2002 {:?} range [{KEITHLEY2002_MIN_DIGITS}, {max_digits}]",
            func
        )));
    }
    let prefix = func.scpi_sense_prefix();
    if matches!(func, Keithley2002Function::Frequency) {
        Ok(format!(":SENS:{prefix}:DIG {digits}"))
    } else {
        Ok(format!(
            ":SENS:{prefix}:DIG:AUTO OFF; :SENS:{prefix}:DIG {digits}"
        ))
    }
}

/// Builds `:SENSe:<VOLT:AC|CURR:AC>:DETector:FUNCtion <tok>`, enforcing that `PEAK` and `LFRMS`
/// are accepted only for AC Voltage (`:SENS:CURR:AC:DET:FUNC` accepts only `RMS` and `AVER`).
pub fn build_ac_detector_func_cmd(
    func: Keithley2002Function,
    detector: Keithley2002AcDetector,
) -> Result<String, Keithley2002Error> {
    if !detector.is_valid_for_function(func) {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "AC detector {:?} ({}) is not valid for Keithley 2002 {:?}",
            detector,
            detector.scpi_token(),
            func
        )));
    }
    Ok(format!(
        ":SENS:{}:DET:FUNC {}",
        func.scpi_sense_prefix(),
        detector.scpi_token()
    ))
}

/// Builds `:SENSe:<func>:AVERage` filter configuration commands.
pub fn build_filter_cmd(
    func: Keithley2002Function,
    enabled: bool,
    filter_type: Keithley2002FilterType,
    count: u16,
) -> Result<String, Keithley2002Error> {
    if !func.supports_nplc_and_filter() {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Function {:?} does not support :AVERage digital filter",
            func
        )));
    }
    if !(KEITHLEY2002_MIN_FILTER_COUNT..=KEITHLEY2002_MAX_FILTER_COUNT).contains(&count) {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Filter count {count} out of Keithley 2002 range [{KEITHLEY2002_MIN_FILTER_COUNT}, {KEITHLEY2002_MAX_FILTER_COUNT}]"
        )));
    }
    let prefix = func.scpi_sense_prefix();
    if enabled {
        Ok(format!(
            ":SENS:{prefix}:AVER:AUTO OFF; :SENS:{prefix}:AVER:TCON {}; :SENS:{prefix}:AVER:COUN {count}; :SENS:{prefix}:AVER:STAT ON",
            filter_type.scpi_token()
        ))
    } else {
        Ok(format!(
            ":SENS:{prefix}:AVER:AUTO OFF; :SENS:{prefix}:AVER:STAT OFF"
        ))
    }
}

/// Builds `:SENSe:<RES|FRES>:OCOMpensated ON|OFF`.
pub fn build_ocomp_cmd(
    func: Keithley2002Function,
    enabled: bool,
) -> Result<String, Keithley2002Error> {
    if !func.supports_ocomp() {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Function {:?} does not support :OCOMpensated ohms",
            func
        )));
    }
    let state = if enabled { "ON" } else { "OFF" };
    Ok(format!(":SENS:{}:OCOM {state}", func.scpi_sense_prefix()))
}

/// Builds the safe idle-gated autozero command sequence (`2002-900-01` §3.21.6).
///
/// The Model 2002 requires the trigger model to be in the idle state (`:INIT:CONT OFF; :ABOR`)
/// before changing `:SYSTem:AZERo:STATe` or `:SYSTem:AZERo:TYPE`.
pub fn build_autozero_cmd(enabled: bool, az_type: Keithley2002AutozeroType) -> String {
    let state = if enabled { "ON" } else { "OFF" };
    format!(
        ":INIT:CONT OFF; :ABOR; :SYST:AZER:TYPE {}; :SYST:AZER:STAT {state}",
        az_type.scpi_token()
    )
}

/// Builds `:FORMat:ELEMents <item list>`.
pub fn build_format_elements_cmd(
    elements: &[Keithley2002DataElement],
) -> Result<String, Keithley2002Error> {
    if elements.is_empty() {
        return Err(Keithley2002Error::InvalidParameter(
            "At least one :FORMat:ELEMents item must be specified".to_string(),
        ));
    }
    let joined = elements
        .iter()
        .map(|e| e.scpi_token())
        .collect::<Vec<_>>()
        .join(",");
    Ok(format!(":FORM:ELEM {joined}"))
}

/// Builds `:ROUTe:CLOSe (@<ch>)` for internal scanner cards (`2001-SCAN` / `2001-TCSCAN`).
pub fn build_route_close_cmd(channel: u8, max_channels: u8) -> Result<String, Keithley2002Error> {
    if max_channels == 0 {
        return Err(Keithley2002Error::OptionRequired(
            "Internal scanner card (2001-SCAN / 2001-TCSCAN) not installed".to_string(),
        ));
    }
    if channel == 0 || channel > max_channels {
        return Err(Keithley2002Error::InvalidParameter(format!(
            "Scanner channel {channel} out of range 1..={max_channels}"
        )));
    }
    Ok(format!(":ROUT:CLOS (@{channel})"))
}

/// Builds `:DISPlay:WINDow<1|2>:TEXT` commands for custom front-panel VFD messages.
///
/// Window 1 (top) holds up to 20 ASCII characters; Window 2 (bottom) holds up to 32 characters.
pub fn build_display_text_cmd(window: u8, text: Option<&str>) -> Result<String, Keithley2002Error> {
    let max_len = match window {
        1 => 20,
        2 => 32,
        _ => {
            return Err(Keithley2002Error::InvalidParameter(format!(
                "Display window must be 1 or 2, got {window}"
            )))
        }
    };
    match text {
        None => Ok(format!(":DISP:WIND{window}:TEXT:STAT OFF")),
        Some(raw) => {
            let cleaned: String = raw
                .chars()
                .filter(|c| c.is_ascii() && !c.is_ascii_control() && *c != '\'' && *c != '"')
                .take(max_len)
                .collect();
            Ok(format!(
                ":DISP:WIND{window}:TEXT:DATA '{cleaned}'; :DISP:WIND{window}:TEXT:STAT ON"
            ))
        }
    }
}

impl Keithley2002Driver {
    /// Identifies the Keithley 2002 (`*IDN?`), queries installed options (`*OPT?`),
    /// front/rear terminal switch (`:SYST:FRSW?`), line frequency (`:SYST:LFR?`),
    /// active function (`:SENS:FUNC?`), and calibration switch states.
    pub fn identify(&mut self) -> Result<Keithley2002LiveState, Keithley2002Error> {
        let _ = self.link.clear();
        if !self.is_simulated_endpoint() {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));

        let idn_raw = self.link.query("*IDN?", t)?;
        let identity = parse_idn_reply(&idn_raw)?;

        let opt_raw = self.link.query("*OPT?", t).unwrap_or_else(|_| "0,0".into());
        let options = Keithley2002Options::parse_opt_reply(&opt_raw);

        let front_inputs = self
            .link
            .query(":SYST:FRSW?", t)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|v| v != 0);

        let line_freq_hz = self
            .link
            .query(":SYST:LFR?", t)
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > 0.0);

        let active_function = self
            .link
            .query(":SENS:FUNC?", t)
            .ok()
            .and_then(|s| Keithley2002Function::from_scpi_reply(&s))
            .unwrap_or(Keithley2002Function::DcVolts);

        let cal_unlocked = self
            .link
            .query(":CAL:PROT:SWIT?", t)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|v| v != 0);

        let low_level_cal_unlocked = self
            .link
            .query(":CAL:PROT:LLEV:SWIT?", t)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|v| v != 0);

        let mut st = Keithley2002LiveState::unknown("Identifying");
        st.state_certainty = HardwareStateCertainty::Verified;
        st.updated_at = Utc::now();
        st.identity = identity;
        st.options = options;
        st.front_inputs = front_inputs;
        st.line_freq_hz = line_freq_hz;
        st.active_function = active_function;
        st.cal_unlocked = cal_unlocked;
        st.low_level_cal_unlocked = low_level_cal_unlocked;

        self.live_state = st.clone();
        Ok(st)
    }

    /// Queries `*OPT?` and updates cached option flags in `live_state`.
    pub fn query_options(&mut self) -> Result<Keithley2002Options, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query("*OPT?", t)?;
        let opts = Keithley2002Options::parse_opt_reply(&raw);
        self.live_state.options = opts.clone();
        self.live_state.updated_at = Utc::now();
        Ok(opts)
    }

    /// Clears status registers and the 10-entry SCPI error queue (`*CLS`).
    pub fn clear_status(&mut self) -> Result<(), Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        self.link.write("*CLS", t)?;
        self.live_state.last_error = None;
        Ok(())
    }

    /// Restores front-panel-optimized `:SYSTem:PRESet` defaults.
    pub fn preset(&mut self) -> Result<(), Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(":SYST:PRES", t)?;
        self.live_state.active_function = Keithley2002Function::DcVolts;
        self.live_state.autorange = true;
        self.live_state.display_enabled = true;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Queries `:SYSTem:FRSWitch?` (`true` = front inputs, `false` = rear inputs).
    pub fn query_front_rear_switch(&mut self) -> Result<bool, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query(":SYST:FRSW?", t)?;
        let val = raw.trim().parse::<i32>().map_err(|e| {
            Keithley2002Error::Parse(format!("Unreadable :SYST:FRSW? reply ({raw:?}): {e}"))
        })?;
        let is_front = val != 0;
        self.live_state.front_inputs = Some(is_front);
        self.live_state.updated_at = Utc::now();
        Ok(is_front)
    }

    /// Queries `:SYSTem:LFRequency?` (`50`, `60`, or `400` Hz).
    pub fn query_line_frequency(&mut self) -> Result<f64, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query(":SYST:LFR?", t)?;
        let hz = raw.trim().parse::<f64>().map_err(|e| {
            Keithley2002Error::Parse(format!("Unreadable :SYST:LFR? reply ({raw:?}): {e}"))
        })?;
        self.live_state.line_freq_hz = Some(hz);
        self.live_state.updated_at = Utc::now();
        Ok(hz)
    }

    /// Queries `:SYSTem:VERSion?` (expected `1991.0`).
    pub fn query_scpi_version(&mut self) -> Result<String, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query(":SYST:VERS?", t)?;
        Ok(raw.trim().to_string())
    }

    /// Drains the 10-entry Keithley 2002 FIFO error queue (`:SYST:ERR?`) until `0,"No error"`.
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Keithley2002Error> {
        let t = Duration::from_secs(3);
        let mut errors = Vec::new();
        for _ in 0..16 {
            let reply = self.link.query(":SYST:ERR?", t)?;
            let (code, msg) = parse_error_reply(&reply)?;
            if code == 0 {
                break;
            }
            errors.push((code, msg));
        }
        self.live_state.last_error = errors.last().cloned();
        Ok(errors)
    }
}
