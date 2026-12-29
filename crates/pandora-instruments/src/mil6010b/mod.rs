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

#[derive(Debug, Error)]
pub enum Mil6010bError {
    #[error("transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("invalid MIL 6010B parameter: {0}")]
    InvalidParameter(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("MIL 6010B standby/status poll timed out after {0} attempts")]
    StatusTimeout(usize),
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
    /// Measurement count `M` (`M<count>`).
    #[serde(default = "default_meas_count")]
    pub meas_count: u32,
    /// Statistics batch count `J` (`J<stat_count>`).
    #[serde(default = "default_stat_count")]
    pub stat_count: u32,
    /// When `true`, bridge output values are interpreted as `Rx / Rs` ratio and multiplied by `rs_ohms`.
    /// When `false`, bridge output values are interpreted directly as `Rx` in Ohms.
    #[serde(default = "default_true")]
    pub output_is_ratio: bool,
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
            meas_count: default_meas_count(),
            stat_count: default_stat_count(),
            output_is_ratio: true,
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

/// Returns `true` when the MIL 6010B `Q` status string indicates a busy / standby-transition state
/// (character index 1 == `'s'`).
pub fn is_status_standby_busy(status_reply: &str) -> bool {
    status_reply.as_bytes().get(1) == Some(&b's')
}

/// Parses a MIL 6010B ASCII measurement reply.
///
/// The bridge prefixes measurement lines with a single status character (e.g. `"R1.00000123"` or
/// `" 1.00000123"`). If the first character is an ASCII letter, it is stripped before parsing;
/// plain numeric replies (`"+1.00000123"`, `"100.00012"`) are also accepted directly.
pub fn parse_measurement_reply(raw: &str) -> Result<f64, Mil6010bError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(Mil6010bError::Parse("empty MIL 6010B reading reply".into()));
    }
    let candidate = if trimmed
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic())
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
/// Ratio is always `Rx / Rs`.
pub fn compute_bridge_values(raw_value: f64, cfg: &Mil6010bConfig) -> (f64, f64, f64) {
    let (ratio, rx_ohms) = if cfg.output_is_ratio {
        (raw_value, raw_value * cfg.rs_ohms)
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

/// High-level driver for the MIL 6010B Direct Current Comparator Resistance Bridge.
pub struct Mil6010bDriver {
    link: Box<dyn GpibSession>,
    io_timeout: Duration,
    live_state: Mil6010bLiveState,
    samples_ohms: Vec<f64>,
}

impl Mil6010bDriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            io_timeout: Duration::from_secs(15),
            live_state: Mil6010bLiveState::default(),
            samples_ohms: Vec::new(),
        }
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

    /// Queries the MIL 6010B status string (`Q`).
    pub fn query_status(&mut self) -> Result<String, Mil6010bError> {
        let reply = self.link.query("Q", self.io_timeout)?;
        let cleaned = reply.trim().to_string();
        self.live_state.connected = true;
        self.live_state.status_raw = cleaned.clone();
        self.live_state.updated_at = Utc::now();
        Ok(cleaned)
    }

    /// Polls `Q` until the bridge is no longer in standby-transition (`reply[1] != 's'`).
    pub fn wait_until_ready(&mut self, max_attempts: usize) -> Result<String, Mil6010bError> {
        let poll_delay = if self.is_simulated() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(500)
        };
        for _ in 0..max_attempts.max(1) {
            let status = self.query_status()?;
            if !is_status_standby_busy(&status) {
                return Ok(status);
            }
            std::thread::sleep(poll_delay);
        }
        Err(Mil6010bError::StatusTimeout(max_attempts))
    }

    /// Places the MIL 6010B into safe Standby (`S`) and waits for ready status (`Q`).
    pub fn standby(&mut self) -> Result<String, Mil6010bError> {
        self.link.write("S", self.io_timeout)?;
        let status = self.wait_until_ready(30)?;
        self.live_state.standby = true;
        self.live_state.measuring = false;
        self.live_state.updated_at = Utc::now();
        Ok(status)
    }

    /// Configures `Ix`, `T`, `Rs`, `Rx`, and `M` on the MIL 6010B while in Standby.
    pub fn configure(&mut self, cfg: &Mil6010bConfig) -> Result<(), Mil6010bError> {
        let cmds = cfg.build_config_commands()?;
        let step_delay = if self.is_simulated() {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(400)
        };
        self.wait_until_ready(20)?;
        for cmd in cmds {
            self.link.write(&cmd, self.io_timeout)?;
            std::thread::sleep(step_delay);
            self.wait_until_ready(20)?;
        }
        self.live_state.config = cfg.clone();
        self.live_state.updated_at = Utc::now();
        self.samples_ohms.clear();
        self.live_state.sample_count = 0;
        self.live_state.latest_reading = None;
        Ok(())
    }

    /// Starts a MIL 6010B measurement / statistics run (`J<stat_count>`).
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
            Duration::from_millis(500)
        };
        std::thread::sleep(step_delay);
        self.live_state.standby = false;
        self.live_state.measuring = true;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Reads the next completed measurement line from the MIL 6010B and updates rolling stats.
    pub fn read_next_sample(&mut self) -> Result<Mil6010bReading, Mil6010bError> {
        let read_tmo = if self.is_simulated() {
            Duration::from_secs(5)
        } else {
            let rev_tmo = u64::from(self.live_state.config.reversal_time_secs) * 6 + 30;
            self.io_timeout.max(Duration::from_secs(rev_tmo.max(60)))
        };
        let raw = self.link.read_to_eoi(read_tmo)?;
        let raw_value = parse_measurement_reply(&raw)?;
        let (ratio, rx_ohms, deviation_ppm) =
            compute_bridge_values(raw_value, &self.live_state.config);
        let (uncertainty_ppm, uncertainty_ohms) =
            compute_measurand_uncertainty(ratio, rx_ohms, self.live_state.config.rs_uncert_ppm);
        self.samples_ohms.push(rx_ohms);
        let reading = Mil6010bReading {
            timestamp: Utc::now(),
            sample_index: self.samples_ohms.len(),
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
        assert!(parse_measurement_reply("").is_err());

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
}
