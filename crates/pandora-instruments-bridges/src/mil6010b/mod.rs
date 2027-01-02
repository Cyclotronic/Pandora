//! Clean-room IEEE-488 GPIB driver for the Measurements International Model 6010B
//! Direct Current Comparator (DCC) Resistance Bridge.

use chrono::{DateTime, Utc};
use pandora_transport::{GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Factory default IEEE-488 GPIB primary address for the MIL 6010B DCC Bridge.
pub const MIL6010B_DEFAULT_GPIB_PAD: u8 = 15;

/// Minimum supported test current `Ix` (mA).
pub const MIL6010B_MIN_IX_MA: f64 = 0.001;

/// Maximum supported internal test current `Ix` (mA) on MIL 6010B hardware.
pub const MIL6010B_MAX_IX_MA: f64 = 200.0;

/// Maximum supported resistance ratio (`Rx / Rs` or `Rs / Rx`) on the MIL 6010B DCC Bridge (1:14).
pub const MIL6010B_MAX_RATIO: f64 = 14.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mil6010bBridgeError {
    /// First character of the command that caused the error (e.g. `'M'`, `'I'`, `'T'`, `'A'`, `'B'`, `'J'`).
    pub command: char,
    /// Numeric error code reported by the MIL 6010B (`2..=15`, `25`).
    pub code: u16,
    /// Symbolic error name (e.g. `"CHECK_CONNS"`, `"VALUE_OUT_RANGE"`).
    pub name: &'static str,
    /// Human-readable description of the error.
    pub description: &'static str,
    /// Raw ASCII error string returned by the bridge (e.g. `"EM13"`).
    pub raw: String,
}

impl std::fmt::Display for Mil6010bBridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "MIL 6010B error `{}` (cmd '{}', code {} {}): {}",
            self.raw, self.command, self.code, self.name, self.description
        )
    }
}

/// Decoded 3-character MIL 6010B `Q` status reply (`<R|L><S|s><Q|q>`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mil6010bStatus {
    /// Raw trimmed status string (e.g. `"RSq"`).
    pub raw: String,
    /// `true` when bridge is under Remote IEEE-488 control (`'R'`).
    pub remote: bool,
    /// `true` when Standby is ON (`'S'`), `false` when Standby is OFF / active (`'s'`).
    pub standby_on: bool,
    /// `true` when the front-panel Remote key was pressed by the operator (`'Q'`).
    pub remote_key_pressed: bool,
}

impl Mil6010bStatus {
    /// Human-readable status summary for UI display and activity logging.
    pub fn summary(&self) -> String {
        let ctrl = if self.remote { "Remote" } else { "Local" };
        let stby = if self.standby_on {
            "Standby ON"
        } else {
            "Measuring (Standby OFF)"
        };
        if self.remote_key_pressed {
            format!("{ctrl}, {stby}, Front-Panel Remote Key Pressed")
        } else {
            format!("{ctrl}, {stby}")
        }
    }
}

#[derive(Debug, Error)]
pub enum Mil6010bError {
    #[error("transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("invalid MIL 6010B parameter: {0}")]
    InvalidParameter(String),
    #[error("{0}")]
    BridgeError(Mil6010bBridgeError),
    #[error("MIL 6010B switched to local control by operator (front-panel Remote key pressed)")]
    OperatorReturnedToLocal,
    #[error("parse error: {0}")]
    Parse(String),
    #[error("MIL 6010B standby/status poll timed out after {0} attempts")]
    StatusTimeout(usize),
}

/// Bridge connection orientation for MIL 6010B ratio-to-resistance conversion.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum Mil6010bOrientation {
    /// Automatically selects `Rs * ratio` vs `Rs / ratio` based on which is closer to `rx_nominal_ohms`
    /// (e.g., `Rx = 1 Ω`, `Rs = 10 Ω`, bridge ratio `10.0027` -> `Rs / ratio = 0.99973 Ω`).
    #[default]
    Auto,
    /// Bridge outputs `Rx / Rs` (`Rx = Rs * ratio`).
    RxOverRs,
    /// Bridge outputs `Rs / Rx` (`Rx = Rs / ratio`).
    RsOverRx,
}

impl Mil6010bOrientation {
    pub const ALL: [Self; 3] = [Self::Auto, Self::RxOverRs, Self::RsOverRx];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto (by nominal)",
            Self::RxOverRs => "Rx = Rs × Ratio",
            Self::RsOverRx => "Rx = Rs / Ratio",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::RxOverRs => "Rs × R",
            Self::RsOverRx => "Rs / R",
        }
    }
}

/// Identifies which IAL instrument role or manual standard supplies a DCC bridge terminal (`Rx` or `Rs`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum DccTerminalSourceType {
    /// Active IAL instrument assigned the `DUT` role (default for `Rx`).
    #[default]
    DutCalibrator,
    /// Active IAL instrument assigned the `Measurement Reference` / `Standard` role (secondary calibrator).
    ReferenceCalibrator,
    /// Manual `FixedPointStandard` from the IAL footprint inventory / bench setup (default for `Rs`).
    FixedStandard,
}

impl DccTerminalSourceType {
    pub const ALL: [Self; 3] = [
        Self::DutCalibrator,
        Self::ReferenceCalibrator,
        Self::FixedStandard,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DutCalibrator => "DUT calibrator",
            Self::ReferenceCalibrator => "Reference calibrator",
            Self::FixedStandard => "Fixed standard",
        }
    }

    pub const fn pps_token(self) -> &'static str {
        match self {
            Self::DutCalibrator => "dut",
            Self::ReferenceCalibrator => "reference",
            Self::FixedStandard => "fixed_standard",
        }
    }

    pub fn from_pps_token(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "reference" | "ref" | "reference_calibrator" => Self::ReferenceCalibrator,
            "fixed" | "fixed_standard" | "standard" | "manual" => Self::FixedStandard,
            _ => Self::DutCalibrator,
        }
    }
}

fn default_rs_source_type() -> DccTerminalSourceType {
    DccTerminalSourceType::FixedStandard
}

/// Configuration parameters for a MIL 6010B DCC resistance bridge measurement run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Mil6010bConfig {
    /// Unknown resistor test current `Ix` in milliamps (`I<mA>`).
    #[serde(default = "default_ix_ma")]
    pub ix_ma: f64,
    /// Current reversal period `T` in seconds (`T<secs>`).
    #[serde(default = "default_reversal_time_secs")]
    pub reversal_time_secs: u32,
    /// Certified reference standard resistor `Rs` in Ohms (`A<Rs>`).
    #[serde(default = "default_rs_ohms")]
    pub rs_ohms: f64,
    /// Optional certified uncertainty of reference standard `Rs` in ppm (combined RSS with 6010B bridge uncertainty).
    #[serde(default)]
    pub rs_uncert_ppm: f64,
    /// Nominal value of unknown resistor `Rx` in Ohms (`B<Rx>`).
    #[serde(default = "default_rx_nominal_ohms")]
    pub rx_nominal_ohms: f64,
    /// Optional uncertainty of unknown resistor `Rx` in ppm (from IAL instrument specs or fixed standard metadata).
    #[serde(default)]
    pub rx_uncert_ppm: f64,
    /// IAL source role supplying the `Rx` terminal (`DUT calibrator`, `Reference calibrator`, or `Fixed standard`).
    #[serde(default)]
    pub rx_source_type: DccTerminalSourceType,
    /// Cardinal output token programmed into the `Rx` calibrator (empty when `rx_source_type == FixedStandard`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rx_source_token: String,
    /// Selected IAL footprint ID for `Rx` (used when `rx_source_type == FixedStandard` or specific calibrator binding).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rx_footprint_id: Option<String>,
    /// IAL source role supplying the `Rs` terminal (`DUT calibrator`, `Reference calibrator`, or `Fixed standard`).
    #[serde(default = "default_rs_source_type")]
    pub rs_source_type: DccTerminalSourceType,
    /// Cardinal output token programmed into the `Rs` calibrator (empty when `rs_source_type == FixedStandard`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub rs_source_token: String,
    /// Selected IAL footprint ID for `Rs` (used when `rs_source_type == FixedStandard` or specific calibrator binding).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rs_footprint_id: Option<String>,
    /// Measurement count `M` (`M<count>`).
    #[serde(default = "default_meas_count")]
    pub meas_count: u32,
    /// Statistics batch count `J` (`J<stat_count>`).
    #[serde(default = "default_stat_count")]
    pub stat_count: u32,
    /// When `true`, bridge output values are interpreted as ratio (`Rx / Rs` or `Rs / Rx` per `orientation`).
    /// When `false`, bridge output values are interpreted directly as `Rx` in Ohms.
    #[serde(default = "default_true")]
    pub output_is_ratio: bool,
    /// Bridge connection orientation controlling whether ratio is multiplied or divided against `rs_ohms`.
    #[serde(default)]
    pub orientation: Mil6010bOrientation,
}

fn default_ix_ma() -> f64 {
    10.0
}
fn default_reversal_time_secs() -> u32 {
    8
}
fn default_rs_ohms() -> f64 {
    100.0
}
fn default_rx_nominal_ohms() -> f64 {
    100.0
}
fn default_meas_count() -> u32 {
    10
}
fn default_stat_count() -> u32 {
    10
}
fn default_true() -> bool {
    true
}

impl Default for Mil6010bConfig {
    fn default() -> Self {
        Self {
            ix_ma: default_ix_ma(),
            reversal_time_secs: default_reversal_time_secs(),
            rs_ohms: default_rs_ohms(),
            rs_uncert_ppm: 0.0,
            rx_nominal_ohms: default_rx_nominal_ohms(),
            rx_uncert_ppm: 0.0,
            rx_source_type: DccTerminalSourceType::DutCalibrator,
            rx_source_token: String::new(),
            rx_footprint_id: None,
            rs_source_type: default_rs_source_type(),
            rs_source_token: String::new(),
            rs_footprint_id: None,
            meas_count: default_meas_count(),
            stat_count: default_stat_count(),
            output_is_ratio: true,
            orientation: Mil6010bOrientation::Auto,
        }
    }
}

impl Mil6010bConfig {
    /// Returns the nominal bridge ratio `Rx / Rs` (returns `0.0` if `rs_ohms <= 0`).
    pub fn ratio_rx_over_rs(&self) -> f64 {
        if self.rs_ohms.is_finite() && self.rs_ohms > 0.0 && self.rx_nominal_ohms.is_finite() {
            self.rx_nominal_ohms / self.rs_ohms
        } else {
            0.0
        }
    }

    /// Computes the expected reference standard current `Is` (mA) = `Ix * (Rx / Rs)`.
    /// Returns `0.0` if `rs_ohms <= 0` or any input is non-finite.
    pub fn expected_is_ma(&self) -> f64 {
        let ratio = self.ratio_rx_over_rs();
        if self.ix_ma.is_finite() && ratio.is_finite() && ratio > 0.0 {
            self.ix_ma * ratio
        } else {
            0.0
        }
    }

    /// Validates all bridge configuration parameters before bus transmission.
    pub fn validate(&self) -> Result<(), Mil6010bError> {
        if !self.ix_ma.is_finite()
            || self.ix_ma < MIL6010B_MIN_IX_MA
            || self.ix_ma > MIL6010B_MAX_IX_MA
        {
            return Err(Mil6010bError::InvalidParameter(format!(
                "test current Ix ({} mA) must be within {MIL6010B_MIN_IX_MA}..={MIL6010B_MAX_IX_MA} mA",
                self.ix_ma
            )));
        }
        if self.reversal_time_secs < 2 || self.reversal_time_secs > 999 {
            return Err(Mil6010bError::InvalidParameter(format!(
                "reversal time T ({} s) must be within 2..=999 s",
                self.reversal_time_secs
            )));
        }
        if !self.rs_ohms.is_finite() || self.rs_ohms <= 0.0 || self.rs_ohms > 1.0e9 {
            return Err(Mil6010bError::InvalidParameter(format!(
                "reference resistor Rs ({}) must be finite and > 0 Ohm",
                self.rs_ohms
            )));
        }
        if !self.rx_nominal_ohms.is_finite()
            || self.rx_nominal_ohms <= 0.0
            || self.rx_nominal_ohms > 1.0e9
        {
            return Err(Mil6010bError::InvalidParameter(format!(
                "unknown nominal Rx ({}) must be finite and > 0 Ohm",
                self.rx_nominal_ohms
            )));
        }
        let ratio = self.rx_nominal_ohms / self.rs_ohms;
        let inv_ratio = self.rs_ohms / self.rx_nominal_ohms;
        if ratio > MIL6010B_MAX_RATIO || inv_ratio > MIL6010B_MAX_RATIO {
            return Err(Mil6010bError::InvalidParameter(format!(
                "Invalid bridge ratio Rx/Rs = {ratio:.4} (Rx = {} Ω, Rs = {} Ω): MIL 6010B maximum ratio is 1:14 (valid Rx/Rs range: {:.4} ..= {:.0})",
                self.rx_nominal_ohms,
                self.rs_ohms,
                1.0 / MIL6010B_MAX_RATIO,
                MIL6010B_MAX_RATIO
            )));
        }
        if !self.rs_uncert_ppm.is_finite() || self.rs_uncert_ppm < 0.0 {
            return Err(Mil6010bError::InvalidParameter(format!(
                "reference standard uncertainty Rs_uncert ({} ppm) must be finite and >= 0",
                self.rs_uncert_ppm
            )));
        }
        if self.meas_count == 0 || self.stat_count == 0 {
            return Err(Mil6010bError::InvalidParameter(
                "measurement count M and statistics count J must be >= 1".into(),
            ));
        }
        Ok(())
    }

    /// Formats the 5 ordered MIL 6010B configuration commands (`I`, `T`, `A`, `B`, `M`).
    pub fn build_config_commands(&self) -> Result<Vec<String>, Mil6010bError> {
        self.validate()?;
        Ok(vec![
            format!("I{:.3}", self.ix_ma),
            format!("T{}", self.reversal_time_secs),
            format!("A{:.6}", self.rs_ohms),
            format!("B{:.6}", self.rx_nominal_ohms),
            format!("M{}", self.meas_count),
        ])
    }
}

/// One parsed resistance / ratio sample from the MIL 6010B DCC Bridge.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mil6010bReading {
    pub timestamp: DateTime<Utc>,
    pub sample_index: usize,
    pub raw_reply: String,
    pub raw_value: f64,
    pub ratio: f64,
    pub rx_ohms: f64,
    pub deviation_ppm: f64,
    /// Combined measurand uncertainty in ppm (MIL 6010B ratio uncertainty RSS with `Rs` uncertainty).
    #[serde(default)]
    pub uncertainty_ppm: f64,
    /// Combined measurand uncertainty in Ohms (`rx_ohms * uncertainty_ppm * 1e-6`).
    #[serde(default)]
    pub uncertainty_ohms: f64,
}

/// Live telemetry snapshot of the MIL 6010B DCC Bridge for UI rendering.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mil6010bLiveState {
    pub updated_at: DateTime<Utc>,
    pub connected: bool,
    pub standby: bool,
    pub measuring: bool,
    pub status_raw: String,
    #[serde(default)]
    pub status_summary: String,
    #[serde(default)]
    pub last_error: Option<String>,
    pub config: Mil6010bConfig,
    pub latest_reading: Option<Mil6010bReading>,
    pub sample_count: usize,
    pub rolling_mean_ohms: Option<f64>,
    pub rolling_median_ohms: Option<f64>,
    pub rolling_stdev_ohms: Option<f64>,
    pub rolling_min_ohms: Option<f64>,
    pub rolling_max_ohms: Option<f64>,
    pub rolling_mean_ppm: Option<f64>,
    pub rolling_stdev_ppm: Option<f64>,
}

impl Default for Mil6010bLiveState {
    fn default() -> Self {
        Self {
            updated_at: Utc::now(),
            connected: false,
            standby: true,
            measuring: false,
            status_raw: String::new(),
            status_summary: String::new(),
            last_error: None,
            config: Mil6010bConfig::default(),
            latest_reading: None,
            sample_count: 0,
            rolling_mean_ohms: None,
            rolling_median_ohms: None,
            rolling_stdev_ohms: None,
            rolling_min_ohms: None,
            rolling_max_ohms: None,
            rolling_mean_ppm: None,
            rolling_stdev_ppm: None,
        }
    }
}

/// Maps a MIL 6010B numeric error code to its `(symbolic_name, description)`.
pub fn mil6010b_error_code_info(code: u16) -> (&'static str, &'static str) {
    match code {
        2 => (
            "VALUE_OUT_RANGE",
            "Command value is outside the allowed range",
        ),
        3 => (
            "VALUE_MISSING",
            "No value was provided for a command that requires one",
        ),
        5 => (
            "ILLEGAL_NOW",
            "Command cannot be executed during ongoing bridge activity",
        ),
        6 => ("TERM_EXPECTED", "Command terminator was missing"),
        7 => (
            "VAL_INVALID_CHAR",
            "Command value contains a non-numeric character",
        ),
        8 => (
            "NOT_REMOTE_CTRL",
            "Command requires remote control while bridge is in local mode",
        ),
        9 => (
            "VALUE_TOO_LONG",
            "Command value string exceeds maximum length",
        ),
        10 => (
            "VAL_BAD",
            "Command value string cannot be decoded as a valid number",
        ),
        11 => (
            "NEED_STANDBY_OFF",
            "Command cannot be performed while Standby is ON",
        ),
        12 => (
            "NEED_IX_ON",
            "Command cannot be performed with zero primary current (Ix = 0)",
        ),
        13 => (
            "CHECK_CONNS",
            "Measurement failed — check for loose or intermittent resistor connections",
        ),
        14 => (
            "LOW_VOLT",
            "Measurement failed — primary current (Ix) setting is too low",
        ),
        15 => (
            "RATIO_RANGE",
            "Measurement failed — resistor ratio exceeds 6010B range",
        ),
        25 => ("ERROR_UNKNOWN", "Unspecified bridge error"),
        _ => ("ERROR_UNKNOWN", "Unrecognized MIL 6010B error code"),
    }
}

/// Parses a MIL 6010B error reply of the form `E<cmd><code_digits>` (e.g. `"EM13"`, `"EI2"`).
///
/// Returns `Some(Mil6010bBridgeError)` when `raw` starts with `'E'` followed by a command
/// character and numeric error code; returns `None` for non-error replies.
pub fn parse_error_reply(raw: &str) -> Option<Mil6010bBridgeError> {
    let trimmed = raw.trim();
    let mut chars = trimmed.chars();
    if chars.next() != Some('E') {
        return None;
    }
    let command = chars.next()?;
    let rest: String = chars.collect();
    if rest.is_empty() || !rest.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let code = rest.parse::<u16>().ok()?;
    let (name, description) = mil6010b_error_code_info(code);
    Some(Mil6010bBridgeError {
        command,
        code,
        name,
        description,
        raw: trimmed.to_string(),
    })
}

/// Parses the 3-character MIL 6010B `Q` status reply (`<R|L><S|s><Q|q>`, e.g. `"RSq"`).
///
/// If the bridge replied with an `E<cmd><num>` error instead, returns `Err(Mil6010bError::BridgeError)`.
pub fn parse_status_reply(raw: &str) -> Result<Mil6010bStatus, Mil6010bError> {
    let trimmed = raw.trim();
    if let Some(err) = parse_error_reply(trimmed) {
        return Err(Mil6010bError::BridgeError(err));
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() < 3 {
        return Err(Mil6010bError::Parse(format!(
            "MIL 6010B status reply `{trimmed}` is shorter than 3 characters"
        )));
    }
    let remote = match bytes[0] {
        b'R' => true,
        b'L' => false,
        _ => {
            return Err(Mil6010bError::Parse(format!(
                "unexpected MIL 6010B remote/local status byte in `{trimmed}`"
            )))
        }
    };
    let standby_on = match bytes[1] {
        b'S' => true,
        b's' => false,
        _ => {
            return Err(Mil6010bError::Parse(format!(
                "unexpected MIL 6010B standby status byte in `{trimmed}`"
            )))
        }
    };
    let remote_key_pressed = match bytes[2] {
        b'Q' => true,
        b'q' => false,
        _ => {
            return Err(Mil6010bError::Parse(format!(
                "unexpected MIL 6010B remote-key status byte in `{trimmed}`"
            )))
        }
    };
    Ok(Mil6010bStatus {
        raw: trimmed.to_string(),
        remote,
        standby_on,
        remote_key_pressed,
    })
}

/// Returns `true` when the MIL 6010B `Q` status string indicates Standby is OFF / bridge is busy
/// (character index 1 == `'s'`).
pub fn is_status_standby_busy(status_reply: &str) -> bool {
    status_reply.as_bytes().get(1) == Some(&b's')
}

/// Parses a MIL 6010B ASCII measurement reply.
///
/// - Error replies (`E<cmd><num>`, e.g. `"EM13"`) return `Err(Mil6010bError::BridgeError)`.
/// - To-Local report (`"A"`) returns `Err(Mil6010bError::OperatorReturnedToLocal)`.
/// - Prefixed measurement replies (`"&1.00000123"`, `"R1.00000123"`, `"S100.0001"`) strip the
///   single leading report-type character before parsing; plain numeric replies are also accepted.
pub fn parse_measurement_reply(raw: &str) -> Result<f64, Mil6010bError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Mil6010bError::Parse("empty MIL 6010B reading reply".into()));
    }
    if let Some(err) = parse_error_reply(trimmed) {
        return Err(Mil6010bError::BridgeError(err));
    }
    if trimmed == "A" {
        return Err(Mil6010bError::OperatorReturnedToLocal);
    }
    let candidate = if trimmed
        .chars()
        .next()
        .is_some_and(|c| c == '&' || c.is_ascii_alphabetic())
    {
        trimmed[1..].trim()
    } else {
        trimmed
    };
    let val = candidate
        .parse::<f64>()
        .map_err(|e| Mil6010bError::Parse(format!("invalid MIL 6010B reading `{trimmed}`: {e}")))?;
    if !val.is_finite() {
        return Err(Mil6010bError::Parse(format!(
            "non-finite MIL 6010B reading `{trimmed}`"
        )));
    }
    Ok(val)
}

/// Published MIL 6010B DCC bridge ratio accuracy in ppm as a function of measured ratio (`Rx / Rs`)
/// and measurand resistance `Rx` (Ω).
pub fn mil6010b_bridge_uncertainty_ppm(ratio: f64, rx_ohms: f64) -> f64 {
    let eff_ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio.max(1.0 / ratio)
    } else {
        1.0
    };
    let ratio_base = if eff_ratio <= 10.0 { 0.01 } else { 0.02 };
    let rx = rx_ohms.abs();
    if (0.1..=10_000.0).contains(&rx) {
        ratio_base
    } else if rx < 0.1 {
        (ratio_base * 2.0).max(0.05)
    } else if rx <= 100_000.0 {
        (ratio_base * 5.0).max(0.10)
    } else {
        (ratio_base * 25.0).max(0.50)
    }
}

/// Computes combined measurand uncertainty `(uncertainty_ppm, uncertainty_ohms)` from the
/// MIL 6010B DCC bridge ratio uncertainty and optional reference standard `Rs` uncertainty (ppm).
pub fn compute_measurand_uncertainty(ratio: f64, rx_ohms: f64, rs_uncert_ppm: f64) -> (f64, f64) {
    let u_bridge = mil6010b_bridge_uncertainty_ppm(ratio, rx_ohms);
    let u_rs = if rs_uncert_ppm.is_finite() && rs_uncert_ppm > 0.0 {
        rs_uncert_ppm
    } else {
        0.0
    };
    let u_ppm = (u_bridge * u_bridge + u_rs * u_rs).sqrt();
    let u_ohms = rx_ohms.abs() * u_ppm * 1.0e-6;
    (u_ppm, u_ohms)
}

/// Computes derived `(ratio, rx_ohms, deviation_ppm)` from a parsed bridge numeric reading.
///
/// Respects [`Mil6010bConfig::orientation`]:
/// - [`Mil6010bOrientation::Auto`] chooses `Rs * raw` vs `Rs / raw` by whichever is closer to
///   `cfg.rx_nominal_ohms` (so `Rx = 1 Ω`, `Rs = 10 Ω`, `raw = 10.0026984` yields `Rs / raw ≈ 0.99973 Ω`
///   rather than `100.026984 Ω`).
/// - [`Mil6010bOrientation::RxOverRs`] computes `Rx = Rs * raw`.
/// - [`Mil6010bOrientation::RsOverRx`] computes `Rx = Rs / raw`.
pub fn compute_bridge_values(raw_value: f64, cfg: &Mil6010bConfig) -> (f64, f64, f64) {
    let (ratio, rx_ohms) = if cfg.output_is_ratio {
        let use_div = match cfg.orientation {
            Mil6010bOrientation::RxOverRs => false,
            Mil6010bOrientation::RsOverRx => true,
            Mil6010bOrientation::Auto => {
                if raw_value.abs() > 1e-18 && cfg.rx_nominal_ohms > 0.0 && cfg.rs_ohms > 0.0 {
                    let cand_mul = raw_value * cfg.rs_ohms;
                    let cand_div = cfg.rs_ohms / raw_value;
                    let err_mul = ((cand_mul - cfg.rx_nominal_ohms) / cfg.rx_nominal_ohms).abs();
                    let err_div = ((cand_div - cfg.rx_nominal_ohms) / cfg.rx_nominal_ohms).abs();
                    // Only auto-invert when `Rs / raw` is decisively closer than `Rs * raw`
                    // (e.g. Rx = 1 Ω vs Rs = 10 Ω with bridge ratio ~10), avoiding 1:1 ε² flips.
                    err_div * 2.0 < err_mul
                } else {
                    false
                }
            }
        };
        if use_div && raw_value.abs() > 1e-18 {
            (1.0 / raw_value, cfg.rs_ohms / raw_value)
        } else {
            (raw_value, raw_value * cfg.rs_ohms)
        }
    } else {
        let r = if cfg.rs_ohms > 0.0 {
            raw_value / cfg.rs_ohms
        } else {
            0.0
        };
        (r, raw_value)
    };
    let deviation_ppm = if cfg.rx_nominal_ohms > 0.0 {
        ((rx_ohms - cfg.rx_nominal_ohms) / cfg.rx_nominal_ohms) * 1.0e6
    } else {
        0.0
    };
    (ratio, rx_ohms, deviation_ppm)
}

/// Minimum interval between IEEE-488 serial-poll (`read_stb`) operations on physical MIL 6010B
/// hardware. The MIL 6010B is a slow DCC bridge; 1000 ms pacing prevents bus congestion.
pub const MIL6010B_MIN_SPOLL_PERIOD: Duration = Duration::from_millis(1000);

/// High-level driver for the MIL 6010B Direct Current Comparator Resistance Bridge.
pub struct Mil6010bDriver {
    link: Box<dyn GpibSession>,
    io_timeout: Duration,
    live_state: Mil6010bLiveState,
    samples_ohms: Vec<f64>,
    last_spoll_at: Option<std::time::Instant>,
}

impl Mil6010bDriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            io_timeout: Duration::from_secs(15),
            live_state: Mil6010bLiveState::default(),
            samples_ohms: Vec::new(),
            last_spoll_at: None,
        }
    }

    /// Performs an IEEE-488 serial poll (`read_stb`), enforcing a minimum period of
    /// [`MIL6010B_MIN_SPOLL_PERIOD`] (100 ms) between consecutive polls on physical hardware.
    fn spoll_paced(&mut self) -> Result<u8, TransportError> {
        if !self.is_simulated() {
            if let Some(prev) = self.last_spoll_at {
                let elapsed = prev.elapsed();
                if elapsed < MIL6010B_MIN_SPOLL_PERIOD {
                    std::thread::sleep(MIL6010B_MIN_SPOLL_PERIOD - elapsed);
                }
            }
            self.last_spoll_at = Some(std::time::Instant::now());
        }
        self.link.read_stb()
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(2));
        self
    }

    pub fn live_state(&self) -> &Mil6010bLiveState {
        &self.live_state
    }

    fn is_simulated(&self) -> bool {
        self.link.target_name().to_ascii_lowercase().contains("sim")
    }

    /// Queries the MIL 6010B status string (`Q`) and decodes `<R|L><S|s><Q|q>` or `E<cmd><num>`.
    pub fn query_status(&mut self) -> Result<String, Mil6010bError> {
        let reply = self.link.query("Q", self.io_timeout)?;
        let cleaned = reply.trim().to_string();
        self.live_state.connected = true;
        self.live_state.status_raw = cleaned.clone();
        self.live_state.updated_at = Utc::now();
        if let Some(err) = parse_error_reply(&cleaned) {
            self.live_state.last_error = Some(err.to_string());
            self.live_state.status_summary = format!("Error: {} ({})", err.raw, err.name);
            return Err(Mil6010bError::BridgeError(err));
        }
        if let Ok(parsed) = parse_status_reply(&cleaned) {
            self.live_state.standby = parsed.standby_on;
            self.live_state.measuring = !parsed.standby_on;
            self.live_state.status_summary = parsed.summary();
            self.live_state.last_error = None;
        } else {
            self.live_state.status_summary = cleaned.clone();
        }
        Ok(cleaned)
    }

    /// Polls `Q` until the bridge reports exact case-sensitive `"RSq"` (Remote, Standby ON,
    /// front-panel Remote key not pressed), draining any stale queued error replies (`E<cmd><num>`).
    pub fn wait_until_ready(&mut self, max_attempts: usize) -> Result<String, Mil6010bError> {
        let poll_delay = if self.is_simulated() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(500)
        };
        for _ in 0..max_attempts.max(1) {
            let reply = self.link.query("Q", self.io_timeout)?;
            let cleaned = reply.trim().to_string();
            self.live_state.connected = true;
            self.live_state.status_raw = cleaned.clone();
            self.live_state.updated_at = Utc::now();
            if cleaned == "RSq" {
                self.live_state.standby = true;
                self.live_state.measuring = false;
                self.live_state.status_summary = "Remote, Standby ON".to_string();
                self.live_state.last_error = None;
                return Ok(cleaned);
            }
            if parse_error_reply(&cleaned).is_some() {
                let _ = self.spoll_paced();
                std::thread::sleep(poll_delay);
                continue;
            }
            if let Ok(parsed) = parse_status_reply(&cleaned) {
                self.live_state.standby = parsed.standby_on;
                self.live_state.measuring = !parsed.standby_on;
                self.live_state.status_summary = parsed.summary();
                if parsed.remote_key_pressed {
                    return Err(Mil6010bError::OperatorReturnedToLocal);
                }
                if parsed.standby_on && !parsed.remote {
                    let _ = self.link.write("R", self.io_timeout);
                }
            }
            let _ = self.spoll_paced();
            std::thread::sleep(poll_delay);
        }
        Err(Mil6010bError::StatusTimeout(max_attempts))
    }

    /// Places the MIL 6010B into safe Standby (`S`) and waits for ready status (`RSq`).
    ///
    /// Note: `S` should only be sent to stop an active bridge measurement and bring it to standby.
    pub fn standby(&mut self) -> Result<String, Mil6010bError> {
        self.link.write("S", self.io_timeout)?;
        let settle = if self.is_simulated() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(500)
        };
        std::thread::sleep(settle);
        let _ = self.spoll_paced();
        let status = self.wait_until_ready(30)?;
        self.live_state.standby = true;
        self.live_state.measuring = false;
        self.live_state.updated_at = Utc::now();
        Ok(status)
    }

    /// Ensures the MIL 6010B is fully stopped, any stale queued errors are cleared, and the
    /// bridge reports exact case-sensitive `"RSq"` before configuring a new measurement.
    ///
    /// `S` is sent ONLY if the bridge reports Standby OFF (`'s'`, i.e., actively measuring).
    pub fn ensure_standby(&mut self) -> Result<String, Mil6010bError> {
        let _ = self.link.clear();
        let _ = self.spoll_paced();
        let poll_delay = if self.is_simulated() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(400)
        };
        let mut sent_stop = false;
        for attempt in 0..20 {
            let reply = self.link.query("Q", self.io_timeout)?;
            let cleaned = reply.trim().to_string();
            self.live_state.connected = true;
            self.live_state.status_raw = cleaned.clone();
            self.live_state.updated_at = Utc::now();

            if cleaned == "RSq" {
                self.live_state.standby = true;
                self.live_state.measuring = false;
                self.live_state.status_summary = "Remote, Standby ON".to_string();
                self.live_state.last_error = None;
                return Ok(cleaned);
            }

            if parse_error_reply(&cleaned).is_some() {
                // Drain stale queued bridge error (`EA7`, `EI7`, `EN5`, etc.) before configuring.
                let _ = self.spoll_paced();
                std::thread::sleep(poll_delay);
                continue;
            }

            if let Ok(parsed) = parse_status_reply(&cleaned) {
                self.live_state.standby = parsed.standby_on;
                self.live_state.measuring = !parsed.standby_on;
                self.live_state.status_summary = parsed.summary();
                if parsed.remote_key_pressed {
                    return Err(Mil6010bError::OperatorReturnedToLocal);
                }
                if !parsed.standby_on {
                    if !sent_stop || attempt % 3 == 2 {
                        self.link.write("S", self.io_timeout)?;
                        sent_stop = true;
                    }
                    let _ = self.spoll_paced();
                    std::thread::sleep(if self.is_simulated() {
                        Duration::from_millis(5)
                    } else {
                        Duration::from_millis(1000)
                    });
                    continue;
                }
                if !parsed.remote {
                    let _ = self.link.write("R", self.io_timeout);
                    std::thread::sleep(poll_delay);
                    continue;
                }
            }

            let _ = self.spoll_paced();
            std::thread::sleep(poll_delay);
        }
        Err(Mil6010bError::StatusTimeout(20))
    }

    /// Configures `Ix`, `T`, `Rs`, `Rx`, and `M` on the MIL 6010B while in Standby (`RSq`).
    ///
    /// Follows verified MIL 6010B hardware settling timing (2 s after `I` and `T`, 1 s after
    /// `A`, `B`, and `M` on physical hardware; 5 ms in simulation), serial-polling (`read_stb`)
    /// and verifying `Q` -> `RSq` after each step so any parameter error is caught immediately.
    pub fn configure(&mut self, cfg: &Mil6010bConfig) -> Result<(), Mil6010bError> {
        let cmds = cfg.build_config_commands()?;
        for cmd in cmds {
            self.link.write(&cmd, self.io_timeout)?;
            let step_delay = if self.is_simulated() {
                Duration::from_millis(5)
            } else if cmd.starts_with('I') || cmd.starts_with('T') {
                Duration::from_secs(2)
            } else {
                Duration::from_secs(1)
            };
            std::thread::sleep(step_delay);
            let _ = self.spoll_paced();
            let _ = self.query_status()?;
        }
        self.live_state.config = cfg.clone();
        self.live_state.updated_at = Utc::now();
        self.samples_ohms.clear();
        self.live_state.sample_count = 0;
        self.live_state.latest_reading = None;
        Ok(())
    }

    /// Completes the MIL 6010B configuration sequence (`J<stat_count>`), which automatically
    /// begins measurement acquisition on the bridge (there is no separate start command).
    pub fn start_measurement(&mut self, stat_count: u32) -> Result<(), Mil6010bError> {
        if stat_count == 0 {
            return Err(Mil6010bError::InvalidParameter(
                "statistics count J must be >= 1".into(),
            ));
        }
        let cmd = format!("J{stat_count}");
        self.link.write(&cmd, self.io_timeout)?;
        let step_delay = if self.is_simulated() {
            Duration::from_millis(5)
        } else {
            Duration::from_secs(1)
        };
        std::thread::sleep(step_delay);
        self.live_state.standby = false;
        self.live_state.measuring = true;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Polls IEEE-488 serial-poll status (`read_stb`) until the MIL 6010B signals data ready
    /// (`stb != 0`) or `deadline` expires, enforcing at least [`MIL6010B_MIN_SPOLL_PERIOD`]
    /// (100 ms) between serial polls on physical hardware.
    fn wait_for_stb(
        &mut self,
        poll_interval: Duration,
        deadline: std::time::Instant,
    ) -> Option<u8> {
        if self.is_simulated() {
            return self.spoll_paced().ok();
        }
        let effective_interval = poll_interval.max(MIL6010B_MIN_SPOLL_PERIOD);
        loop {
            match self.spoll_paced() {
                Ok(stb) if stb != 0 => return Some(stb),
                Ok(_) => {
                    if std::time::Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(effective_interval);
                }
                Err(_) => return None,
            }
        }
    }

    /// Waits for and reads the next completed measurement-cycle ratio sample from the MIL 6010B
    /// using IEEE-488 serial-poll (`read_stb`) handshaking, then updates rolling statistics.
    ///
    /// In measurement cycle mode the MIL 6010B emits:
    /// - Initial startup/balance reports: `D<N> Measurements:` (STB 65), `R<val>` (STB 80),
    ///   and `S<val>` (STB 81), which are automatically drained before the first cycle sample.
    /// - Two messages per measurement cycle:
    ///   1. `#<sample_num>` (STB 67, polled at >= 100 ms) identifying the bridge sample index.
    ///   2. `&<ratio>` (STB 68, polled at >= 100 ms) containing the measured resistance ratio.
    ///
    /// Any `E<cmd><num>` bridge error or operator return-to-local (`A`) is surfaced immediately.
    pub fn read_next_sample(&mut self) -> Result<Mil6010bReading, Mil6010bError> {
        let per_msg_tmo = if self.is_simulated() {
            Duration::from_secs(5)
        } else {
            let rev_tmo = u64::from(self.live_state.config.reversal_time_secs) * 8 + 45;
            self.io_timeout.max(Duration::from_secs(rev_tmo.max(90)))
        };
        let mut pending_sample_index: Option<usize> = None;
        let mut raw = String::new();
        let mut parsed_ratio: Option<f64> = None;

        for _ in 0..32 {
            let deadline = std::time::Instant::now() + per_msg_tmo;
            if let Some(stb) = self.wait_for_stb(MIL6010B_MIN_SPOLL_PERIOD, deadline) {
                // On unexpected/error non-zero STB (outside normal measurement message codes
                // 65='A'/header, 67='#', 68='&', 80='R', 81='S'), query `Q` immediately to
                // surface any `E<cmd><num>` bridge error state.
                if stb != 0 && !matches!(stb, 65 | 67 | 68 | 80 | 81) {
                    let _ = self.query_status()?;
                }
            }

            raw = self.link.read_to_eoi(per_msg_tmo)?;
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(err) = parse_error_reply(trimmed) {
                self.live_state.last_error = Some(err.to_string());
                self.live_state.status_summary = format!("Error: {} ({})", err.raw, err.name);
                self.live_state.measuring = false;
                self.live_state.standby = true;
                return Err(Mil6010bError::BridgeError(err));
            }
            if trimmed == "A" {
                self.live_state.measuring = false;
                return Err(Mil6010bError::OperatorReturnedToLocal);
            }
            // Skip startup header (`D...`, STB 65), status replies (`RSq`/`Rsq`), and initial
            // auto-balance reports (`R...` STB 80, `S...` STB 81) that precede `&<ratio>` samples.
            if trimmed.starts_with('D')
                || trimmed.starts_with('R')
                || trimmed.starts_with('S')
                || parse_status_reply(trimmed).is_ok()
            {
                continue;
            }
            // First value of each measurement cycle (STB 67): `#<sample_number>`.
            if let Some(rest) = trimmed.strip_prefix('#') {
                if let Ok(idx) = rest.trim().parse::<usize>() {
                    pending_sample_index = Some(idx);
                } else if let Ok(idx_f) = rest.trim().parse::<f64>() {
                    if idx_f.is_finite() && idx_f >= 1.0 {
                        pending_sample_index = Some(idx_f.round() as usize);
                    }
                }
                continue;
            }
            // Second value of each measurement cycle (STB 68): `&<ratio>` (or plain numeric fallback).
            match parse_measurement_reply(trimmed) {
                Ok(v) => {
                    self.live_state.last_error = None;
                    parsed_ratio = Some(v);
                    break;
                }
                Err(Mil6010bError::BridgeError(err)) => {
                    self.live_state.last_error = Some(err.to_string());
                    self.live_state.status_summary = format!("Error: {} ({})", err.raw, err.name);
                    self.live_state.measuring = false;
                    self.live_state.standby = true;
                    return Err(Mil6010bError::BridgeError(err));
                }
                Err(e) => {
                    self.live_state.last_error = Some(e.to_string());
                    return Err(e);
                }
            }
        }

        let raw_value = parsed_ratio.ok_or(Mil6010bError::StatusTimeout(32))?;
        let (ratio, rx_ohms, deviation_ppm) =
            compute_bridge_values(raw_value, &self.live_state.config);
        let (uncertainty_ppm, uncertainty_ohms) =
            compute_measurand_uncertainty(ratio, rx_ohms, self.live_state.config.rs_uncert_ppm);
        self.samples_ohms.push(rx_ohms);
        let sample_index = pending_sample_index.unwrap_or(self.samples_ohms.len());
        let reading = Mil6010bReading {
            timestamp: Utc::now(),
            sample_index,
            raw_reply: raw.trim().to_string(),
            raw_value,
            ratio,
            rx_ohms,
            deviation_ppm,
            uncertainty_ppm,
            uncertainty_ohms,
        };
        self.update_rolling_stats(&reading);
        Ok(reading)
    }

    /// Returns the bridge to local front-panel control (`L`).
    pub fn return_to_local(&mut self) -> Result<(), Mil6010bError> {
        self.link.write("L", self.io_timeout)?;
        self.live_state.measuring = false;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    fn update_rolling_stats(&mut self, reading: &Mil6010bReading) {
        let n = self.samples_ohms.len();
        self.live_state.sample_count = n;
        self.live_state.latest_reading = Some(reading.clone());
        self.live_state.updated_at = reading.timestamp;
        if n == 0 {
            return;
        }
        let mean = self.samples_ohms.iter().sum::<f64>() / (n as f64);
        let mut sorted = self.samples_ohms.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let median = if n % 2 == 1 {
            sorted[n / 2]
        } else {
            0.5 * (sorted[n / 2 - 1] + sorted[n / 2])
        };
        let min_v = sorted[0];
        let max_v = sorted[n - 1];
        let stdev = if n > 1 {
            let var = self
                .samples_ohms
                .iter()
                .map(|x| {
                    let d = x - mean;
                    d * d
                })
                .sum::<f64>()
                / ((n - 1) as f64);
            var.sqrt()
        } else {
            0.0
        };
        let nom = self.live_state.config.rx_nominal_ohms;
        self.live_state.rolling_mean_ohms = Some(mean);
        self.live_state.rolling_median_ohms = Some(median);
        self.live_state.rolling_stdev_ohms = Some(stdev);
        self.live_state.rolling_min_ohms = Some(min_v);
        self.live_state.rolling_max_ohms = Some(max_v);
        if nom > 0.0 {
            self.live_state.rolling_mean_ppm = Some(((mean - nom) / nom) * 1.0e6);
            self.live_state.rolling_stdev_ppm = Some((stdev / nom) * 1.0e6);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_builds_ordered_commands_and_validates_bounds() {
        let cfg = Mil6010bConfig {
            ix_ma: 10.0,
            reversal_time_secs: 8,
            rs_ohms: 100.000_125,
            rs_uncert_ppm: 0.5,
            rx_nominal_ohms: 100.0,
            meas_count: 10,
            stat_count: 10,
            output_is_ratio: true,
            orientation: Mil6010bOrientation::Auto,
            ..Default::default()
        };
        let cmds = cfg.build_config_commands().unwrap();
        assert_eq!(
            cmds,
            vec!["I10.000", "T8", "A100.000125", "B100.000000", "M10"]
        );

        let mut at_200 = cfg.clone();
        at_200.ix_ma = 200.0;
        assert!(at_200.build_config_commands().is_ok());

        let mut over_200 = cfg.clone();
        over_200.ix_ma = 200.1;
        assert!(over_200.build_config_commands().is_err());

        let mut bad = cfg.clone();
        bad.ix_ma = 0.0;
        assert!(bad.build_config_commands().is_err());

        // 1:14 ratio boundary enforcement (Rx/Rs)
        let mut max_ratio_ok = cfg.clone();
        max_ratio_ok.rs_ohms = 100.0;
        max_ratio_ok.rx_nominal_ohms = 1400.0;
        assert!(max_ratio_ok.validate().is_ok());

        let mut over_ratio = cfg.clone();
        over_ratio.rs_ohms = 100.0;
        over_ratio.rx_nominal_ohms = 1400.1;
        assert!(over_ratio.validate().is_err());

        let mut under_ratio = cfg.clone();
        under_ratio.rs_ohms = 1500.0;
        under_ratio.rx_nominal_ohms = 100.0;
        assert!(under_ratio.validate().is_err());

        let (u_ppm, u_ohms) = compute_measurand_uncertainty(10.0, 1000.0, 0.0);
        assert!((u_ppm - 0.01).abs() < 1e-12);
        assert!((u_ohms - 1.0e-5).abs() < 1e-12);
    }

    #[test]
    fn parses_prefixed_and_plain_readings_and_status() {
        assert!(is_status_standby_busy("0s00"));
        assert!(!is_status_standby_busy("0S00"));
        assert!(!is_status_standby_busy("0000"));

        let v1 = parse_measurement_reply("R1.00000250\r\n").unwrap();
        assert!((v1 - 1.000_002_5).abs() < 1e-12);
        let v2 = parse_measurement_reply(" 0.99999810").unwrap();
        assert!((v2 - 0.999_998_1).abs() < 1e-12);
        let v3 = parse_measurement_reply("&1.00000500").unwrap();
        assert!((v3 - 1.000_005).abs() < 1e-12);
        assert!(parse_measurement_reply("").is_err());

        // Status decoding (`Q` reply)
        let st = parse_status_reply("RSq").unwrap();
        assert!(st.remote && st.standby_on && !st.remote_key_pressed);
        assert_eq!(st.summary(), "Remote, Standby ON");
        let st_busy = parse_status_reply("Rsq").unwrap();
        assert!(st_busy.remote && !st_busy.standby_on && !st_busy.remote_key_pressed);
        assert_eq!(st_busy.summary(), "Remote, Measuring (Standby OFF)");
        let st_key = parse_status_reply("LSQ").unwrap();
        assert!(!st_key.remote && st_key.standby_on && st_key.remote_key_pressed);

        // Error decoding (`E<cmd><num>`)
        let err13 = parse_error_reply("EM13").expect("EM13 must parse as bridge error");
        assert_eq!(err13.command, 'M');
        assert_eq!(err13.code, 13);
        assert_eq!(err13.name, "CHECK_CONNS");
        assert!(matches!(
            parse_measurement_reply("EM15"),
            Err(Mil6010bError::BridgeError(ref e)) if e.code == 15 && e.name == "RATIO_RANGE"
        ));
        assert!(matches!(
            parse_status_reply("EI2"),
            Err(Mil6010bError::BridgeError(ref e)) if e.code == 2 && e.name == "VALUE_OUT_RANGE"
        ));
        assert!(matches!(
            parse_measurement_reply("A"),
            Err(Mil6010bError::OperatorReturnedToLocal)
        ));
        assert!(parse_error_reply("RSq").is_none());

        let cfg = Mil6010bConfig {
            rs_ohms: 100.0,
            rx_nominal_ohms: 100.0,
            output_is_ratio: true,
            ..Default::default()
        };
        let (ratio, rx, ppm) = compute_bridge_values(1.000_002_5, &cfg);
        assert!((ratio - 1.000_002_5).abs() < 1e-12);
        assert!((rx - 100.000_25).abs() < 1e-9);
        assert!((ppm - 2.5).abs() < 1e-6);
    }

    #[test]
    fn ensure_standby_only_sends_s_when_not_already_in_standby() {
        use pandora_transport::{EndpointConfig, GpibSession, TransportError, WriteGateMode};
        use std::collections::VecDeque;
        use std::sync::{Arc, Mutex};

        struct ScriptedBridgeSession {
            ep: EndpointConfig,
            writes: Arc<Mutex<Vec<String>>>,
            replies: VecDeque<String>,
        }
        impl GpibSession for ScriptedBridgeSession {
            fn target_name(&self) -> &str {
                "MIL 6010B (sim)"
            }
            fn endpoint(&self) -> &EndpointConfig {
                &self.ep
            }
            fn gate_mode(&self) -> WriteGateMode {
                WriteGateMode::BridgeMeasurement
            }
            fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
            fn is_desync_suspected(&self) -> bool {
                false
            }
            fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
                self.writes.lock().unwrap().push(cmd.to_string());
                Ok(())
            }
            fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
                Ok(self.replies.pop_front().unwrap_or_else(|| "RSq".into()))
            }
            fn query(&mut self, cmd: &str, _timeout: Duration) -> Result<String, TransportError> {
                self.writes.lock().unwrap().push(cmd.to_string());
                Ok(self.replies.pop_front().unwrap_or_else(|| "RSq".into()))
            }
            fn read_stb(&mut self) -> Result<u8, TransportError> {
                Ok(0)
            }
            fn clear(&mut self) -> Result<(), TransportError> {
                Ok(())
            }
        }

        // Case 1: Bridge already in Standby (`RSq`) -> should query `Q` only, not send `S`.
        let writes1 = Arc::new(Mutex::new(Vec::new()));
        let mut drv_ready = Mil6010bDriver::new(Box::new(ScriptedBridgeSession {
            ep: EndpointConfig::default_calibrator_visa(),
            writes: writes1.clone(),
            replies: VecDeque::from(["RSq".to_string()]),
        }));
        let st1 = drv_ready.ensure_standby().unwrap();
        assert_eq!(st1, "RSq");
        assert!(drv_ready.live_state().standby);
        assert_eq!(*writes1.lock().unwrap(), vec!["Q"]);

        // Case 2: Bridge measuring (`Rsq`) -> should query `Q`, send `S`, then poll `Q` until `RSq`.
        let writes2 = Arc::new(Mutex::new(Vec::new()));
        let mut drv_busy = Mil6010bDriver::new(Box::new(ScriptedBridgeSession {
            ep: EndpointConfig::default_calibrator_visa(),
            writes: writes2.clone(),
            replies: VecDeque::from(["Rsq".to_string(), "RSq".to_string()]),
        }));
        let st2 = drv_busy.ensure_standby().unwrap();
        assert_eq!(st2, "RSq");
        assert!(drv_busy.live_state().standby);
        assert_eq!(*writes2.lock().unwrap(), vec!["Q", "S", "Q"]);

        // Case 3: Queued stale errors (`EA7`, `EI7`) -> drains errors until exact `RSq`, no `S`.
        let writes3 = Arc::new(Mutex::new(Vec::new()));
        let mut drv_err = Mil6010bDriver::new(Box::new(ScriptedBridgeSession {
            ep: EndpointConfig::default_calibrator_visa(),
            writes: writes3.clone(),
            replies: VecDeque::from(["EA7".to_string(), "EI7".to_string(), "RSq".to_string()]),
        }));
        let st3 = drv_err.ensure_standby().unwrap();
        assert_eq!(st3, "RSq");
        assert!(drv_err.live_state().standby);
        assert_eq!(*writes3.lock().unwrap(), vec!["Q", "Q", "Q"]);

        // Case 4: configure() verifies Q -> RSq after each I/T/A/B/M command.
        let writes4 = Arc::new(Mutex::new(Vec::new()));
        let mut drv_cfg = Mil6010bDriver::new(Box::new(ScriptedBridgeSession {
            ep: EndpointConfig::default_calibrator_visa(),
            writes: writes4.clone(),
            replies: VecDeque::from([
                "RSq".to_string(),
                "RSq".to_string(),
                "RSq".to_string(),
                "RSq".to_string(),
                "RSq".to_string(),
            ]),
        }));
        let cfg = Mil6010bConfig {
            ix_ma: 5.0,
            reversal_time_secs: 8,
            rs_ohms: 10.0,
            rx_nominal_ohms: 100.0,
            meas_count: 50,
            stat_count: 50,
            ..Default::default()
        };
        drv_cfg.configure(&cfg).unwrap();
        assert_eq!(
            *writes4.lock().unwrap(),
            vec![
                "I5.000",
                "Q",
                "T8",
                "Q",
                "A10.000000",
                "Q",
                "B100.000000",
                "Q",
                "M50",
                "Q"
            ]
        );

        // Case 5: read_next_sample() drains D/R/S startup reports and pairs `#<n>` (STB 67)
        // with `&<ratio>` (STB 68) in measurement cycle mode.
        let writes5 = Arc::new(Mutex::new(Vec::new()));
        let mut drv_cycle = Mil6010bDriver::new(Box::new(ScriptedBridgeSession {
            ep: EndpointConfig::default_calibrator_visa(),
            writes: writes5,
            replies: VecDeque::from([
                "RSq".to_string(),
                "RSq".to_string(),
                "RSq".to_string(),
                "RSq".to_string(),
                "RSq".to_string(),
                "D50 Measurements:".to_string(),
                "R9.999392868672e+000".to_string(),
                "S9.997865894118e-001".to_string(),
                "#1".to_string(),
                "&1.000270140862e+001".to_string(),
                "#39".to_string(),
                "&1.000269871511e+001".to_string(),
            ]),
        }));
        drv_cycle.configure(&cfg).unwrap();
        drv_cycle.start_measurement(50).unwrap();
        let s1 = drv_cycle.read_next_sample().unwrap();
        assert_eq!(s1.sample_index, 1);
        assert!((s1.ratio - 10.002_701_408_62).abs() < 1e-10);
        assert!((s1.rx_ohms - 100.027_014_086_2).abs() < 1e-9);
        let s2 = drv_cycle.read_next_sample().unwrap();
        assert_eq!(s2.sample_index, 39);
        assert!((s2.ratio - 10.002_698_715_11).abs() < 1e-10);
        assert!((s2.rx_ohms - 100.026_987_151_1).abs() < 1e-9);
    }

    #[test]
    fn spoll_paced_enforces_100ms_minimum_period_on_hardware_session() {
        use pandora_transport::{EndpointConfig, GpibSession, TransportError, WriteGateMode};

        struct HardwareTargetSession {
            ep: EndpointConfig,
        }
        impl GpibSession for HardwareTargetSession {
            fn target_name(&self) -> &str {
                "MIL 6010B (GPIB0::12::INSTR)"
            }
            fn endpoint(&self) -> &EndpointConfig {
                &self.ep
            }
            fn gate_mode(&self) -> WriteGateMode {
                WriteGateMode::BridgeMeasurement
            }
            fn set_gate_mode(&mut self, _mode: WriteGateMode) {}
            fn is_desync_suspected(&self) -> bool {
                false
            }
            fn write(&mut self, _cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
                Ok(())
            }
            fn read_to_eoi(&mut self, _timeout: Duration) -> Result<String, TransportError> {
                Ok("RSq".to_string())
            }
            fn query(&mut self, _cmd: &str, _timeout: Duration) -> Result<String, TransportError> {
                Ok("RSq".to_string())
            }
            fn read_stb(&mut self) -> Result<u8, TransportError> {
                Ok(67)
            }
            fn clear(&mut self) -> Result<(), TransportError> {
                Ok(())
            }
            fn go_local(&mut self) -> Result<(), TransportError> {
                Ok(())
            }
        }

        assert_eq!(MIL6010B_MIN_SPOLL_PERIOD, Duration::from_millis(1000));
        let mut drv = Mil6010bDriver::new(Box::new(HardwareTargetSession {
            ep: EndpointConfig::default_calibrator_visa(),
        }));
        let t0 = std::time::Instant::now();
        assert_eq!(drv.spoll_paced().unwrap(), 67);
        assert_eq!(drv.spoll_paced().unwrap(), 67);
        let elapsed = t0.elapsed();
        assert!(
            elapsed >= Duration::from_millis(950),
            "expected >= 1000 ms spacing between consecutive hardware Spolls, got {elapsed:?}"
        );
    }

    #[test]
    fn compute_bridge_values_handles_both_orientations_and_auto_division() {
        // Case 1: Rx = 1 Ohm, Rs = 10 Ohm, bridge returns 10.0026984 (Rs/Rx) -> Auto divides Rs / ratio
        let cfg_auto_div = Mil6010bConfig {
            rs_ohms: 10.0,
            rx_nominal_ohms: 1.0,
            output_is_ratio: true,
            orientation: Mil6010bOrientation::Auto,
            ..Default::default()
        };
        let (ratio, rx, dev_ppm) = compute_bridge_values(10.0026984, &cfg_auto_div);
        let expected_rx = 10.0 / 10.0026984;
        assert!((rx - expected_rx).abs() < 1e-12, "got rx={rx}");
        assert!((ratio - (1.0 / 10.0026984)).abs() < 1e-12);
        assert!(
            dev_ppm.abs() < 500.0,
            "deviation should be ~-269.8 ppm, got {dev_ppm}"
        );

        // Case 2: Rx = 10 Ohm, Rs = 1 Ohm, bridge returns 10.0026984 (Rx/Rs) -> Auto multiplies Rs * ratio
        let cfg_auto_mul = Mil6010bConfig {
            rs_ohms: 1.0,
            rx_nominal_ohms: 10.0,
            output_is_ratio: true,
            orientation: Mil6010bOrientation::Auto,
            ..Default::default()
        };
        let (_, rx_mul, _) = compute_bridge_values(10.0026984, &cfg_auto_mul);
        assert!((rx_mul - 10.0026984).abs() < 1e-12);

        // Case 3: Explicit 1:1 reversed orientation (RsOverRx) vs forward (RxOverRs)
        let cfg_rev = Mil6010bConfig {
            rs_ohms: 10.0,
            rx_nominal_ohms: 10.0,
            output_is_ratio: true,
            orientation: Mil6010bOrientation::RsOverRx,
            ..Default::default()
        };
        let (_, rx_rev, dev_rev) = compute_bridge_values(1.0001, &cfg_rev);
        assert!((rx_rev - (10.0 / 1.0001)).abs() < 1e-12);
        assert!(dev_rev < -90.0 && dev_rev > -110.0);
    }
}
