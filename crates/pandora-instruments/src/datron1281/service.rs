//! Service, self-test, Selfcal, and External Calibration helpers for the Datron / Wavetek Model 1281.

use super::{Datron1281Driver, Datron1281Error, Datron1281InputTerminal};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Calibration unlock scope for the Datron 1281 `ENBCAL` command.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Datron1281CalScope {
    /// Internal Selfcal (`ENBCAL SELF,<pass>` -> `*CAL?`).
    SelfCal,
    /// External standard calibration (`ENBCAL EXT,<pass>` -> `ZERO?`, `CAL <val>`).
    External,
    /// Both internal Selfcal and external calibration (`ENBCAL ALL,<pass>`).
    All,
}

impl Datron1281CalScope {
    pub const fn token(self) -> &'static str {
        match self {
            Self::SelfCal => "SELF",
            Self::External => "EXT",
            Self::All => "ALL",
        }
    }
}

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Datron 1281.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1281SelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

/// Outcome of a Datron 1281 calibration step (`*CAL?`, `ZERO?`, or `CAL <value>`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1281CalStepResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

impl Datron1281Driver {
    /// Executes IEEE-488.2 self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Datron1281SelfTestResult, Datron1281Error> {
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(60))
        };
        let raw = self.link.query("*TST?", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        Ok(Datron1281SelfTestResult {
            passed: code == 0 && errors.is_empty(),
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Enables or disables internal Selfcal corrections (`SELFCORR ON` / `SELFCORR OFF`).
    ///
    /// Note: `SELFCORR` is command-only on the Datron 1281 (no `SELFCORR?` query exists);
    /// commanded state is tracked locally in `live_state.selfcorr_enabled`.
    pub fn set_selfcorr(&mut self, enable: bool) -> Result<(), Datron1281Error> {
        let cmd = if enable {
            "SELFCORR ON"
        } else {
            "SELFCORR OFF"
        };
        self.link.write(cmd, self.io_timeout)?;
        self.live_state.selfcorr_enabled = enable;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Unlocks Datron 1281 calibration memory (`ENBCAL <SELF|EXT|ALL>,<passnumber>`).
    ///
    /// Requires the rear-panel `CAL ENABLE` key/switch to be set to `ENABLE` and the session
    /// to be opened with `WriteGateMode::MeterDatron1281CalUnlocked`.
    pub fn enable_calibration(
        &mut self,
        scope: Datron1281CalScope,
        passnumber: &str,
    ) -> Result<(), Datron1281Error> {
        let pass = passnumber.trim();
        if pass.is_empty() || !pass.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(Datron1281Error::InvalidParameter(
                "Datron 1281 ENBCAL passnumber must be non-empty alphanumeric (default 1281)"
                    .into(),
            ));
        }
        let cmd = format!("ENBCAL {},{}", scope.token(), pass);
        self.link.write(&cmd, self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron1281Error::Errors(errors));
        }
        Ok(())
    }

    /// Re-locks Datron 1281 calibration memory (`ENBCAL OFF`).
    pub fn disable_calibration(&mut self) -> Result<(), Datron1281Error> {
        self.link.write("ENBCAL OFF", self.io_timeout)?;
        Ok(())
    }

    /// Executes Datron 1281 internal Selfcal (`*CAL?`) and drains the error queue.
    ///
    /// Requires `ENBCAL SELF,<pass>` (or `ALL`) and rear-panel `CAL ENABLE` switch active.
    pub fn run_selfcal(&mut self) -> Result<Datron1281CalStepResult, Datron1281Error> {
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(900))
        };
        let raw = self.link.query("*CAL?", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron1281Error::Errors(errors));
            }
            return Err(Datron1281Error::Parse(format!(
                "Datron 1281 *CAL? returned non-zero status `{}`",
                raw.trim()
            )));
        }
        Ok(Datron1281CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes Datron 1281 external 4-wire zero calibration (`INPUT <terminal>` then `ZERO?`).
    ///
    /// Requires `ENBCAL EXT,<pass>` (or `ALL`) and a low-thermal 4-wire short connected to `terminal`.
    pub fn run_external_zero(
        &mut self,
        terminal: Datron1281InputTerminal,
    ) -> Result<Datron1281CalStepResult, Datron1281Error> {
        self.set_input_terminal(terminal)?;
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(300))
        };
        let raw = self.link.query("ZERO?", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron1281Error::Errors(errors));
            }
            return Err(Datron1281Error::Parse(format!(
                "Datron 1281 ZERO? on {:?} returned non-zero status `{}`",
                terminal,
                raw.trim()
            )));
        }
        Ok(Datron1281CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes a Datron 1281 external standard calibration point (`<setup_cmd>`, then `CAL <val>`).
    ///
    /// Requires `ENBCAL EXT,<pass>` (or `ALL`) and the certified external standard applied to the
    /// active input terminals.
    pub fn run_external_standard_cal(
        &mut self,
        setup_cmd: &str,
        certified_value: f64,
    ) -> Result<Datron1281CalStepResult, Datron1281Error> {
        if !certified_value.is_finite() || certified_value <= 0.0 || certified_value > 2.0e9 {
            return Err(Datron1281Error::InvalidParameter(format!(
                "certified standard value `{certified_value}` is outside valid Datron 1281 range"
            )));
        }
        self.link.write(setup_cmd, self.io_timeout)?;
        let cal_cmd = format!("CAL {certified_value:.9E}");
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(300))
        };
        self.link.write(&cal_cmd, tmo)?;
        let _ = self.link.query("*OPC?", tmo);
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron1281Error::Errors(errors));
        }
        Ok(Datron1281CalStepResult {
            passed: true,
            code: 0,
            raw_reply: "0".to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }
}
