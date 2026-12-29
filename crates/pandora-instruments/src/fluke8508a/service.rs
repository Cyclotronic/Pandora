//! Service and self-test helpers for the Fluke 8508A Reference Multimeter.

use super::{Fluke8508aDriver, Fluke8508aError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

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
    fn run_test_command_polled(
        &mut self,
        cmd: &str,
        max_wait: Duration,
        cancel: &AtomicBool,
    ) -> Result<Fluke8508aSelfTestResult, Fluke8508aError> {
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
                    return Err(Fluke8508aError::Parse(format!(
                        "Fluke 8508A `{cmd}` cancelled by operator"
                    )));
                }
                if start.elapsed() >= max_wait {
                    return Err(Fluke8508aError::Parse(format!(
                        "Fluke 8508A `{cmd}` timed out after {}s",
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
        Ok(Fluke8508aSelfTestResult {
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
    ) -> Result<Fluke8508aSelfTestResult, Fluke8508aError> {
        self.run_test_command_polled("*TST?", Duration::from_secs(600), cancel)
    }

    pub fn run_confidence_test(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Fluke8508aSelfTestResult, Fluke8508aError> {
        self.run_test_command_polled("CNFTST?", Duration::from_secs(180), cancel)
    }

    /// Executes IEEE-488.2 self-test (`*TST?`) and drains any queued errors.
    pub fn run_self_test(&mut self) -> Result<Fluke8508aSelfTestResult, Fluke8508aError> {
        self.run_self_test_cancellable(&AtomicBool::new(false))
    }
}
