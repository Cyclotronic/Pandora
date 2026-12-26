//! Keithley Model 2001 SCPI-1991.0 command builders, response parsers, identification
//! (including B-firmware detection for Keithley 1801 Nanovolt Preamp gating), and
//! error-queue handling.

use super::{
    Keithley1801FilterSpeed, Keithley2001AutozeroType, Keithley2001DataElement, Keithley2001Driver,
    Keithley2001Error, Keithley2001FilterType, Keithley2001Function, Keithley2001LiveState,
    Keithley2001Options, KEITHLEY2001_MAX_DIGITS, KEITHLEY2001_MAX_FILTER_COUNT,
    KEITHLEY2001_MAX_NPLC, KEITHLEY2001_MIN_DIGITS, KEITHLEY2001_MIN_FILTER_COUNT,
    KEITHLEY2001_MIN_NPLC, KEITHLEY2001_OVERLOAD_THRESHOLD,
};
use crate::HardwareStateCertainty;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Parsed `*IDN?` response from a Keithley Model 2001 (`2001-900-00`).
///
/// Format: `KEITHLEY INSTRUMENTS INC., MODEL 2001, <serial>, <main_fw>/<disp_fw>`
/// Example B-firmware: `KEITHLEY INSTRUMENTS INC., MODEL 2001, 0812345, B17/A02`
/// Example A-firmware: `KEITHLEY INSTRUMENTS INC., MODEL 2001, 0512345, A08/A02`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keithley2001Identity {
    pub manufacturer: String,
    pub model: String,
    pub serial: String,
    pub firmware_main: String,
    pub firmware_display: String,
    pub raw: String,
}

impl Keithley2001Identity {
    pub fn firmware_display_str(&self) -> String {
        if self.firmware_display.is_empty() {
            self.firmware_main.clone()
        } else if self.firmware_main.is_empty() {
            self.firmware_display.clone()
        } else {
            format!("{}/{}", self.firmware_main, self.firmware_display)
        }
    }

    /// Returns `true` if and only if the main firmware revision starts with ASCII `'B'`
    /// (e.g., `B15`, `B17`). Keithley 2001 meters with A-series firmware (`A08`, `A10`, etc.)
    /// do not support the Model 1801 Nanovolt Preamp option.
    pub fn supports_1801_preamp(&self) -> bool {
        self.firmware_main
            .trim()
            .as_bytes()
            .first()
            .is_some_and(|b| b.eq_ignore_ascii_case(&b'B'))
    }
}

/// Parses and validates a Keithley Model 2001 `*IDN?` response.
pub fn parse_idn_reply(raw: &str) -> Result<Keithley2001Identity, Keithley2001Error> {
    let trimmed = raw.trim();
    let parts: Vec<&str> = trimmed.split(',').map(str::trim).collect();
    if parts.len() < 4 {
        return Err(Keithley2001Error::UnexpectedIdentity(trimmed.to_string()));
    }
    let mfg = parts[0];
    let model = parts[1];
    let serial = parts[2];
    let fw = parts[3];

    let mfg_up = mfg.to_ascii_uppercase();
    let model_up = model.to_ascii_uppercase();
    if !mfg_up.contains("KEITHLEY") || !model_up.contains("2001") {
        return Err(Keithley2001Error::UnexpectedIdentity(trimmed.to_string()));
    }

    let (fw_main, fw_disp) = match fw.split_once('/') {
        Some((a, b)) => (a.trim().to_string(), b.trim().to_string()),
        None => (fw.to_string(), String::new()),
    };

    Ok(Keithley2001Identity {
        manufacturer: mfg.to_string(),
        model: model.to_string(),
        serial: serial.to_string(),
        firmware_main: fw_main,
        firmware_display: fw_disp,
        raw: trimmed.to_string(),
    })
}

/// Parses one `:SYSTem:ERRor?` FIFO queue reply (`<code>,"<message>"`).
pub fn parse_error_reply(raw: &str) -> Result<(i32, String), Keithley2001Error> {
    let trimmed = raw.trim();
    let (code_str, msg_str) = match trimmed.split_once(',') {
        Some((c, m)) => (c.trim(), m.trim()),
        None => (trimmed, ""),
    };
    let code = code_str.parse::<i32>().map_err(|e| {
        Keithley2001Error::Parse(format!("Unreadable :SYST:ERR? code ({trimmed:?}): {e}"))
    })?;
    let msg = msg_str
        .trim_matches('"')
        .trim_matches('\'')
        .trim()
        .to_string();
    Ok((code, msg))
}

/// Parses a single ASCII numeric reading returned by `:READ?`, `:FETCh?`, or `:DATA?`.
///
/// Handles optional trailing unit/status tokens and detects the overflow sentinel `+9.9E37`.
pub fn parse_reading_reply(raw: &str) -> Result<f64, Keithley2001Error> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Keithley2001Error::Parse(
            "Empty reading reply from Keithley 2001".to_string(),
        ));
    }
    let first_field = trimmed.split(',').next().unwrap_or(trimmed).trim();
    let num_len = first_field
        .bytes()
        .take_while(|&b| b.is_ascii_digit() || matches!(b, b'+' | b'-' | b'.' | b'e' | b'E'))
        .count();
    let num_slice = &first_field[..num_len];
    let val = num_slice.parse::<f64>().map_err(|e| {
        Keithley2001Error::Parse(format!(
            "Unreadable Keithley 2001 reading ({trimmed:?}): {e}"
        ))
    })?;
    if !val.is_finite() {
        return Err(Keithley2001Error::Parse(format!(
            "Non-finite Keithley 2001 reading: {trimmed:?}"
        )));
    }
    if val.abs() >= KEITHLEY2001_OVERLOAD_THRESHOLD {
        return Err(Keithley2001Error::Overload);
    }
    Ok(val)
}

/// Builds `:SENSe:FUNCtion '<name>'`.
pub fn build_select_function_cmd(func: Keithley2001Function) -> String {
    format!(":SENS:FUNC '{}'", func.scpi_func_name())
}

/// Builds `:SENSe:<func>:RANGe:AUTO ON` or fixed `:SENSe:<func>:RANGe:AUTO OFF; :SENSe:<func>:RANGe <val>`.
pub fn build_range_cmd(
    func: Keithley2001Function,
    range: Option<f64>,
) -> Result<String, Keithley2001Error> {
    if !func.supports_manual_range() {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Function {:?} does not support manual :RANGe selection",
            func
        )));
    }
    let prefix = func.scpi_sense_prefix();
    match range {
        None => Ok(format!(":SENS:{prefix}:RANG:AUTO ON")),
        Some(r) => {
            if !r.is_finite() || r <= 0.0 {
                return Err(Keithley2001Error::InvalidParameter(format!(
                    "Range must be finite and > 0, got {r}"
                )));
            }
            Ok(format!(
                ":SENS:{prefix}:RANG:AUTO OFF; :SENS:{prefix}:RANG {r:E}"
            ))
        }
    }
}

/// Builds `:SENSe:<func>:NPLCycles <n>` with Model 2001 verified `[0.01, 10.0]` bounds.
pub fn build_nplc_cmd(func: Keithley2001Function, nplc: f64) -> Result<String, Keithley2001Error> {
    if !func.supports_nplc_and_filter() {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Function {:?} does not support :NPLCycles",
            func
        )));
    }
    if !nplc.is_finite() || !(KEITHLEY2001_MIN_NPLC..=KEITHLEY2001_MAX_NPLC).contains(&nplc) {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "NPLC {nplc} out of Keithley 2001 range [{KEITHLEY2001_MIN_NPLC}, {KEITHLEY2001_MAX_NPLC}]"
        )));
    }
    Ok(format!(":SENS:{}:NPLC {nplc:.4}", func.scpi_sense_prefix()))
}

/// Builds `:SENSe:<VOLT|CURR>:AC:DETector:BANDwidth` and `:FUNCtion` commands for Keithley 2001.
pub fn build_ac_detector_cmd(
    func: Keithley2001Function,
    expected_freq_hz: Option<f64>,
) -> Option<String> {
    if !matches!(
        func,
        Keithley2001Function::AcVolts | Keithley2001Function::AcCurrent
    ) {
        return None;
    }
    let prefix = func.scpi_sense_prefix();
    let max_bw = if matches!(func, Keithley2001Function::AcVolts) {
        2_000_000.0
    } else {
        100_000.0
    };
    let freq = expected_freq_hz
        .filter(|f| f.is_finite() && *f > 0.0)
        .unwrap_or(1000.0);
    let det_func = if freq < 20.0 { "LFRM" } else { "RMS" };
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

/// Builds `:SENSe:<func>:DIGits <n>` with Model 2001 `4..=8` (3½ to 7½ digits) bounds.
pub fn build_digits_cmd(
    func: Keithley2001Function,
    digits: u8,
) -> Result<String, Keithley2001Error> {
    if !(KEITHLEY2001_MIN_DIGITS..=KEITHLEY2001_MAX_DIGITS).contains(&digits) {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Digits {digits} out of Keithley 2001 range [{KEITHLEY2001_MIN_DIGITS}, {KEITHLEY2001_MAX_DIGITS}]"
        )));
    }
    let prefix = func.scpi_sense_prefix();
    if matches!(func, Keithley2001Function::Frequency) {
        Ok(format!(":SENS:{prefix}:DIG {digits}"))
    } else {
        Ok(format!(
            ":SENS:{prefix}:DIG:AUTO OFF; :SENS:{prefix}:DIG {digits}"
        ))
    }
}

/// Builds `:SENSe:<func>:AVERage` filter configuration commands.
pub fn build_filter_cmd(
    func: Keithley2001Function,
    enabled: bool,
    filter_type: Keithley2001FilterType,
    count: u16,
) -> Result<String, Keithley2001Error> {
    if !func.supports_nplc_and_filter() {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Function {:?} does not support :AVERage digital filter",
            func
        )));
    }
    if !(KEITHLEY2001_MIN_FILTER_COUNT..=KEITHLEY2001_MAX_FILTER_COUNT).contains(&count) {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Filter count {count} out of Keithley 2001 range [{KEITHLEY2001_MIN_FILTER_COUNT}, {KEITHLEY2001_MAX_FILTER_COUNT}]"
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
    func: Keithley2001Function,
    enabled: bool,
) -> Result<String, Keithley2001Error> {
    if !func.supports_ocomp() {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Function {:?} does not support :OCOMpensated ohms",
            func
        )));
    }
    let state = if enabled { "ON" } else { "OFF" };
    Ok(format!(":SENS:{}:OCOM {state}", func.scpi_sense_prefix()))
}

/// Builds the idle-gated autozero command sequence (`:INIT:CONT OFF; :ABOR; :SYST:AZER:...`).
pub fn build_autozero_cmd(enabled: bool, az_type: Keithley2001AutozeroType) -> String {
    let state = if enabled { "ON" } else { "OFF" };
    format!(
        ":INIT:CONT OFF; :ABOR; :SYST:AZER:TYPE {}; :SYST:AZER:STAT {state}",
        az_type.scpi_token()
    )
}

/// Builds `:FORMat:ELEMents <item list>`.
pub fn build_format_elements_cmd(
    elements: &[Keithley2001DataElement],
) -> Result<String, Keithley2001Error> {
    if elements.is_empty() {
        return Err(Keithley2001Error::InvalidParameter(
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

/// Builds Keithley 1801 Nanovolt Preamp control commands (`:SENS:<func>:PRE:STAT` & `:FILT`).
pub fn build_preamp_1801_cmd(
    func: Keithley2001Function,
    enabled: bool,
    filter_speed: Keithley1801FilterSpeed,
) -> Result<String, Keithley2001Error> {
    if enabled && !func.supports_1801_preamp() {
        return Err(Keithley2001Error::InvalidParameter(format!(
            "Keithley 1801 Nanovolt Preamp does not support {:?}",
            func
        )));
    }
    let prefix = func.scpi_sense_prefix();
    if enabled {
        Ok(format!(
            ":SENS:{prefix}:PRE:STAT ON; :SENS:{prefix}:PRE:FILT {}",
            filter_speed.scpi_token()
        ))
    } else if func.supports_1801_preamp() {
        Ok(format!(":SENS:{prefix}:PRE:STAT OFF"))
    } else {
        Ok(":SENS:VOLT:DC:PRE:STAT OFF".to_string())
    }
}

/// Builds `:DISPlay:WINDow<1|2>:TEXT` commands for custom front-panel VFD messages.
pub fn build_display_text_cmd(window: u8, text: Option<&str>) -> Result<String, Keithley2001Error> {
    let max_len = match window {
        1 => 20,
        2 => 32,
        _ => {
            return Err(Keithley2001Error::InvalidParameter(format!(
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

impl Keithley2001Driver {
    /// Identifies the Keithley 2001 (`*IDN?`), checks B-series firmware eligibility for the
    /// Model 1801 Nanovolt Preamp, queries installed options (`*OPT?`), front/rear terminal
    /// switch (`:SYST:FRSW?`), line frequency (`:SYST:LFR?`), active function, and
    /// adjustment switch lock state.
    pub fn identify(&mut self) -> Result<Keithley2001LiveState, Keithley2001Error> {
        let _ = self.link.clear();
        if !self.is_simulated_endpoint() {
            std::thread::sleep(Duration::from_millis(30));
        }
        let t = self.io_timeout.max(Duration::from_secs(5));

        let idn_raw = self.link.query("*IDN?", t)?;
        let identity = parse_idn_reply(&idn_raw)?;
        let preamp_1801_firmware_supported = identity.supports_1801_preamp();

        let opt_raw = self.link.query("*OPT?", t).unwrap_or_else(|_| "0,0".into());
        let options = Keithley2001Options::parse_opt_reply(&opt_raw);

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
            .and_then(|s| Keithley2001Function::from_scpi_reply(&s))
            .unwrap_or(Keithley2001Function::DcVolts);

        let cal_unlocked = self
            .link
            .query(":CAL:PROT:SWIT?", t)
            .ok()
            .and_then(|s| s.trim().parse::<i32>().ok())
            .map(|v| v != 0);

        let preamp_1801_enabled = if preamp_1801_firmware_supported && options.has_1801_preamp() {
            self.link
                .query(":SENS:VOLT:DC:PRE:STAT?", t)
                .ok()
                .map(|s| {
                    let up = s.trim().to_ascii_uppercase();
                    up == "1" || up == "ON"
                })
                .unwrap_or(false)
        } else {
            false
        };

        let mut st = Keithley2001LiveState::unknown("Identifying");
        st.state_certainty = HardwareStateCertainty::Verified;
        st.updated_at = Utc::now();
        st.identity = identity;
        st.options = options;
        st.preamp_1801_firmware_supported = preamp_1801_firmware_supported;
        st.preamp_1801_enabled = preamp_1801_enabled;
        st.front_inputs = front_inputs;
        st.line_freq_hz = line_freq_hz;
        st.active_function = active_function;
        st.cal_unlocked = cal_unlocked;

        self.live_state = st.clone();
        Ok(st)
    }

    /// Queries `*OPT?` and updates cached option flags in `live_state`.
    pub fn query_options(&mut self) -> Result<Keithley2001Options, Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query("*OPT?", t)?;
        let opts = Keithley2001Options::parse_opt_reply(&raw);
        self.live_state.options = opts.clone();
        self.live_state.updated_at = Utc::now();
        Ok(opts)
    }

    /// Clears status registers and the SCPI error queue (`*CLS`).
    pub fn clear_status(&mut self) -> Result<(), Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        self.link.write("*CLS", t)?;
        self.live_state.last_error = None;
        Ok(())
    }

    /// Restores front-panel-optimized `:SYSTem:PRESet` defaults.
    pub fn preset(&mut self) -> Result<(), Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(":SYST:PRES", t)?;
        self.live_state.active_function = Keithley2001Function::DcVolts;
        self.live_state.autorange = true;
        self.live_state.preamp_1801_enabled = false;
        self.live_state.display_enabled = true;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Queries `:SYSTem:FRSWitch?` (`true` = front inputs, `false` = rear inputs).
    pub fn query_front_rear_switch(&mut self) -> Result<bool, Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query(":SYST:FRSW?", t)?;
        let val = raw.trim().parse::<i32>().map_err(|e| {
            Keithley2001Error::Parse(format!("Unreadable :SYST:FRSW? reply ({raw:?}): {e}"))
        })?;
        let is_front = val != 0;
        self.live_state.front_inputs = Some(is_front);
        self.live_state.updated_at = Utc::now();
        Ok(is_front)
    }

    /// Queries `:SYSTem:LFRequency?` (`50`, `60`, or `400` Hz).
    pub fn query_line_frequency(&mut self) -> Result<f64, Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(4));
        let raw = self.link.query(":SYST:LFR?", t)?;
        let hz = raw.trim().parse::<f64>().map_err(|e| {
            Keithley2001Error::Parse(format!("Unreadable :SYST:LFR? reply ({raw:?}): {e}"))
        })?;
        self.live_state.line_freq_hz = Some(hz);
        self.live_state.updated_at = Utc::now();
        Ok(hz)
    }

    /// Drains the Keithley 2001 FIFO error queue (`:SYST:ERR?`) until `0,"No error"`.
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Keithley2001Error> {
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
