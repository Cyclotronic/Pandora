//! Service, self-test, and Selfcal correction helpers for the Datron / Wavetek Model 4950.

use super::{Datron4950Driver, Datron4950Error};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Datron 4950.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950SelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

impl Datron4950Driver {
    /// Executes IEEE-488.2 self-test (`*TST?`) with MAV polling and drains any queued errors.
    pub fn run_self_test_cancellable(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Datron4950SelfTestResult, Datron4950Error> {
        let _ = self.link.write("*CLS", self.io_timeout);
        let _ = self.drain_errors();
        let max_wait = Duration::from_secs(600);
        let raw = if self.is_simulated_endpoint() {
            self.link.query("*TST?", Duration::from_secs(5))?
        } else {
            self.link.write("*TST?", self.io_timeout)?;
            let start = Instant::now();
            loop {
                if cancel.load(Ordering::SeqCst) {
                    let _ = self.link.clear();
                    return Err(Datron4950Error::Parse(
                        "Datron 4950 `*TST?` cancelled by operator".into(),
                    ));
                }
                if start.elapsed() >= max_wait {
                    return Err(Datron4950Error::Parse(
                        "Datron 4950 `*TST?` timed out after 600s".into(),
                    ));
                }
                match self.link.read_stb() {
                    Ok(stb) => {
                        if (stb & 0x10) != 0 {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(500));
                    }
                    Err(_) => break,
                }
            }
            let remaining = max_wait
                .saturating_sub(start.elapsed())
                .max(Duration::from_secs(15));
            self.link.read_to_eoi(remaining)?
        };
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        Ok(Datron4950SelfTestResult {
            passed: code == 0 && errors.is_empty(),
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes IEEE-488.2 self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Datron4950SelfTestResult, Datron4950Error> {
        self.run_self_test_cancellable(&AtomicBool::new(false))
    }

    /// Queries whether internal Selfcal corrections are applied (`SELFCORR?`).
    pub fn query_selfcorr(&mut self) -> Result<bool, Datron4950Error> {
        let raw = self.link.query("SELFCORR?", self.io_timeout)?;
        let up = raw.trim().to_ascii_uppercase();
        let enabled = up == "1" || up.contains("ON");
        self.live_state.selfcorr_enabled = enabled;
        self.live_state.updated_at = Utc::now();
        Ok(enabled)
    }

    /// Enables or disables internal Selfcal corrections (`SELFCORR ON` / `SELFCORR OFF`).
    pub fn set_selfcorr(&mut self, enable: bool) -> Result<(), Datron4950Error> {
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
