//! Service, self-test, and Selfcal correction helpers for the Datron / Wavetek Model 1271.

use super::{Datron1271Driver, Datron1271Error};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Datron 1271.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1271SelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

impl Datron1271Driver {
    fn run_test_command_polled(
        &mut self,
        cmd: &str,
        max_wait: Duration,
        cancel: &AtomicBool,
    ) -> Result<Datron1271SelfTestResult, Datron1271Error> {
        let _ = self.link.write("*CLS", self.io_timeout);
        let _ = self.drain_errors();

        let raw = if self.is_simulated_endpoint() {
            self.link.query(cmd, Duration::from_secs(5))?
        } else {
            self.link.write(cmd, self.io_timeout)?;
            let start = Instant::now();
            loop {
                if cancel.load(Ordering::SeqCst) {
                    let _ = self.link.clear();
                    return Err(Datron1271Error::Parse(format!(
                        "Datron 1271 `{cmd}` cancelled by operator"
                    )));
                }
                if start.elapsed() >= max_wait {
                    return Err(Datron1271Error::Parse(format!(
                        "Datron 1271 `{cmd}` timed out after {}s",
                        max_wait.as_secs()
                    )));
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
        Ok(Datron1271SelfTestResult {
            passed: code == 0 && errors.is_empty(),
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    pub fn run_self_test_cancellable(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Datron1271SelfTestResult, Datron1271Error> {
        self.run_test_command_polled("*TST?", Duration::from_secs(900), cancel)
    }

    pub fn run_confidence_test(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Datron1271SelfTestResult, Datron1271Error> {
        self.run_test_command_polled("CNFTST?", Duration::from_secs(180), cancel)
    }

    /// Executes IEEE-488.2 self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Datron1271SelfTestResult, Datron1271Error> {
        self.run_self_test_cancellable(&AtomicBool::new(false))
    }

    /// Enables or disables internal Selfcal corrections (`SELFCORR ON` / `SELFCORR OFF`).
    ///
    /// Note: `SELFCORR` is command-only on the Datron 1271 (no `SELFCORR?` query exists);
    /// commanded state is tracked locally in `live_state.selfcorr_enabled`.
    pub fn set_selfcorr(&mut self, enable: bool) -> Result<(), Datron1271Error> {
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
