//! Service and self-test helpers for the Fluke 8508A Reference Multimeter.

use super::{Fluke8508aDriver, Fluke8508aError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Fluke 8508A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke8508aSelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

impl Fluke8508aDriver {
    /// Executes IEEE-488.2 self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Fluke8508aSelfTestResult, Fluke8508aError> {
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(60))
        };
        let raw = self.link.query("*TST?", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        Ok(Fluke8508aSelfTestResult {
            passed: code == 0 && errors.is_empty(),
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }
}
