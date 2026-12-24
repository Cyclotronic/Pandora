//! Service, self-test, and Selfcal correction helpers for the Datron / Wavetek Model 1281.

use super::{Datron1281Driver, Datron1281Error};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Datron 1281.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1281SelfTestResult {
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

    /// Queries whether internal Selfcal corrections are applied (`SELFCORR?`).
    pub fn query_selfcorr(&mut self) -> Result<bool, Datron1281Error> {
        let raw = self.link.query("SELFCORR?", self.io_timeout)?;
        let up = raw.trim().to_ascii_uppercase();
        let enabled = up == "1" || up.contains("ON");
        self.live_state.selfcorr_enabled = enabled;
        self.live_state.updated_at = Utc::now();
        Ok(enabled)
    }

    /// Enables or disables internal Selfcal corrections (`SELFCORR ON` / `SELFCORR OFF`).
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
}
