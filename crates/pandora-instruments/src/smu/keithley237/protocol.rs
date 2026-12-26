//! Keithley 236 / 237 / 238 native IEEE-488.1 DDC command formatting and reply parsing.

use crate::smu::SmuSourceMode;

/// Integration time selections for the `S<n>X` DDC command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationTime {
    /// `S0X`: 416 µs (Fast, 4-digit resolution)
    Fast416us,
    /// `S1X`: 4 ms (Medium, 5-digit resolution)
    Medium4ms,
    /// `S2X`: 16.67 ms (Line cycle 60 Hz, 5-digit resolution)
    LineCycle60Hz,
    /// `S3X`: 20.00 ms (Line cycle 50 Hz, 5-digit resolution)
    LineCycle50Hz,
}

impl IntegrationTime {
    pub const fn command(self) -> &'static str {
        match self {
            Self::Fast416us => "S0X",
            Self::Medium4ms => "S1X",
            Self::LineCycle60Hz => "S2X",
            Self::LineCycle50Hz => "S3X",
        }
    }

    /// Maps a requested NPLC (assuming 60 Hz default) to the closest Keithley 237 `S` command.
    pub fn from_nplc(nplc: f64) -> Self {
        Self::from_nplc_with_line_freq(nplc, 60.0)
    }

    /// Maps a requested NPLC and mains line frequency (50 Hz vs 60 Hz) to the closest
    /// Keithley 236/237/238 `S` integration time command (`S0`..`S3`, Operator's Manual pp. 3-58, 3-68).
    pub fn from_nplc_with_line_freq(nplc: f64, line_freq_hz: f64) -> Self {
        if nplc < 0.1 {
            Self::Fast416us
        } else if nplc < 0.5 {
            Self::Medium4ms
        } else if line_freq_hz.is_finite() && line_freq_hz <= 55.0 {
            Self::LineCycle50Hz
        } else {
            Self::LineCycle60Hz
        }
    }
}

/// Parsed reading from Keithley 237 `G5,0,0X` (Source + Measure, ASCII with prefix/suffix).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct K237Reading {
    pub voltage_v: f64,
    pub current_a: f64,
    /// `true` when the **source** prefix is `O` (source in compliance; Figure 3-3, p. 3-29).
    pub compliance_hit: bool,
    /// `true` when the **measure** prefix is `O` (measurement overlimit, overflow at >112.5% of range, or sweep aborted; pp. 3-29, 3-34).
    pub measure_overflow: bool,
}

/// Parses a Keithley 237 `U0X` identification string (e.g. `237A10`).
pub fn parse_u0_idn(reply: &str) -> Option<(String, String)> {
    let t = reply.trim();
    if t.len() >= 3 && (t.starts_with("236") || t.starts_with("237") || t.starts_with("238")) {
        let model = t[..3].to_string();
        let rev = t[3..].trim().to_string();
        Some((model, rev))
    } else {
        None
    }
}

/// Parses a Keithley 237 `U1X` error status string (`ERS<26 binary digits>`).
/// Returns a list of active error descriptions (empty when no error bits are set).
pub fn parse_u1_error_status(reply: &str) -> Vec<&'static str> {
    let t = reply.trim();
    let bits = t.strip_prefix("ERS").unwrap_or(t);
    const LABELS: [&str; 12] = [
        "Trigger Overrun",
        "IDDC (Illegal Device-Dependent Command)",
        "IDDCO (Illegal DDC Option)",
        "Interlock Present (Open)",
        "Illegal Measure Range",
        "Illegal Source Range",
        "Invalid Sweep Mix",
        "Log Cannot Cross Zero",
        "Autoranging Source With Pulse Sweep",
        "In Calibration",
        "In Standby",
        "Unit Is A 236 (No 1100 V Range)",
    ];
    let mut active = Vec::new();
    for (idx, ch) in bits.chars().enumerate() {
        if ch == '1' {
            if let Some(&label) = LABELS.get(idx) {
                active.push(label);
            }
        }
    }
    active
}

/// Parses a Keithley 237 `G5,0,0X` or `G5,2,0X` ASCII reading reply into `(voltage_v, current_a, compliance_hit)`.
///
/// Examples:
/// - `NSDCV+1.0000E+01,NMDCI+1.23456E-03,B0000` (Source V = +10 V, Measure I = +1.23456 mA, Normal)
/// - `OSDCV+5.0000E+01,OMDCI+1.00000E-02,B0000` (Overlimit / Compliance hit)
/// - `+1.0000E+01,+1.23456E-03` (Prefixless `G5,2,0X` fallback using `source_mode`)
pub fn parse_g5_reading(reply: &str, source_mode: SmuSourceMode) -> Result<K237Reading, String> {
    let fields: Vec<&str> = reply.trim().split(',').map(str::trim).collect();
    if fields.len() < 2 {
        return Err(format!("Unexpected Keithley 237 reading reply: {reply:?}"));
    }

    let (src_val, src_is_v, src_over) =
        parse_prefixed_token(fields[0], source_mode == SmuSourceMode::Voltage)?;
    let (meas_val, meas_is_v, meas_over) =
        parse_prefixed_token(fields[1], source_mode == SmuSourceMode::Current)?;

    let (voltage_v, current_a) = match (src_is_v, meas_is_v) {
        (true, false) => (src_val, meas_val),
        (false, true) => (meas_val, src_val),
        _ => match source_mode {
            SmuSourceMode::Voltage => (src_val, meas_val),
            SmuSourceMode::Current => (meas_val, src_val),
        },
    };

    Ok(K237Reading {
        voltage_v,
        current_a,
        compliance_hit: src_over,
        measure_overflow: meas_over,
    })
}

fn parse_prefixed_token(tok: &str, default_is_voltage: bool) -> Result<(f64, bool, bool), String> {
    let trimmed = tok.trim();
    if trimmed.is_empty() {
        return Err("Empty Keithley 237 token".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || !c.is_ascii()) {
        return Err(format!(
            "Unprintable or non-ASCII character in Keithley 237 token: {tok:?}"
        ));
    }
    let uc = trimmed.to_ascii_uppercase();
    let sign_pos = uc
        .find(['+', '-'])
        .or_else(|| uc.find(|c: char| c.is_ascii_digit()));
    let Some(idx) = sign_pos else {
        return Err(format!("No numeric value in Keithley 237 token: {tok:?}"));
    };
    let prefix = &uc[..idx];
    if !prefix.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Err(format!("Invalid Keithley 237 prefix in token: {tok:?}"));
    }
    let num_str = &uc[idx..];
    let val = num_str
        .parse::<f64>()
        .map_err(|e| format!("Invalid Keithley 237 number {num_str:?}: {e}"))?;
    if !val.is_finite() {
        return Err(format!("Non-finite Keithley 237 reading: {tok:?}"));
    }
    if val.abs() >= crate::smu::SMU_OVERLOAD_THRESHOLD {
        return Err(format!("Overload Keithley 237 reading: {tok:?}"));
    }

    let overlimit = prefix.starts_with('O');
    let is_voltage = if prefix.ends_with('V') {
        true
    } else if prefix.ends_with('I') {
        false
    } else {
        default_is_voltage
    };
    Ok((val, is_voltage, overlimit))
}
