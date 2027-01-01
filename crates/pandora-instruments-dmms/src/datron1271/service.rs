//! Service, self-test, Selfcal, Special Internal, and External Calibration helpers
//! for the Datron / Wavetek Model 1271.

use super::{Datron1271Driver, Datron1271Error};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Calibration unlock scope for the Datron 1271 `ENBCAL` command.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Datron1271CalScope {
    /// Internal Selfcal (`ENBCAL SELF[,<pass>]` -> `*CAL?`).
    SelfCal,
    /// External standard calibration (`ENBCAL EXTNL[,<pass>]` -> `CAL?`, `SRCE_CAL?`).
    External,
    /// Special Internal calibration scope (`ENBCAL SPECIAL[,<pass>]` -> `CLRMEM SELF`, `SRCE_CAL?`, `*CAL?`).
    Special,
}

impl Datron1271CalScope {
    pub const fn token(self) -> &'static str {
        match self {
            Self::SelfCal => "SELF",
            Self::External => "EXTNL",
            Self::Special => "SPECIAL",
        }
    }
}

/// Outcome of an IEEE-488.2 `*TST?` self-test on the Datron 1271.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1271SelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
    pub timestamp: DateTime<Utc>,
}

/// Outcome of a Datron 1271 calibration step (`*CAL?`, `SRCE_CAL?`, or `CAL? <value>`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1271CalStepResult {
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

    /// Unlocks Datron 1271 calibration memory (`ENBCAL <SELF|EXTNL|SPECIAL>[,<passnumber>]`).
    pub fn enable_calibration(
        &mut self,
        scope: Datron1271CalScope,
        passnumber: &str,
    ) -> Result<(), Datron1271Error> {
        let pass = passnumber.trim();
        let cmd = if pass.is_empty() {
            format!("ENBCAL {}", scope.token())
        } else {
            if !pass.chars().all(|c| c.is_ascii_digit()) || pass.len() > 6 {
                return Err(Datron1271Error::InvalidParameter(
                    "Datron 1271 ENBCAL passnumber must be empty or 1-6 numeric digits (0..999999)"
                        .into(),
                ));
            }
            format!("ENBCAL {},{}", scope.token(), pass)
        };
        self.link.write(&cmd, self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron1271Error::Errors(errors));
        }
        Ok(())
    }

    /// Exits Datron 1271 calibration mode and optionally stamps an 8-character calibration date
    /// (`EXITCAL` or `EXITCAL "<date>"`).
    pub fn exit_calibration(&mut self, date_stamp: Option<&str>) -> Result<(), Datron1271Error> {
        let cmd = match date_stamp.map(str::trim).filter(|s| !s.is_empty()) {
            Some(stamp) => {
                let sanitized: String = stamp
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '.' | ' '))
                    .take(8)
                    .collect();
                if sanitized.is_empty() {
                    "EXITCAL".to_string()
                } else {
                    format!("EXITCAL \"{sanitized}\"")
                }
            }
            None => "EXITCAL".to_string(),
        };
        self.link.write(&cmd, self.io_timeout)?;
        Ok(())
    }

    /// Re-locks Datron 1271 calibration memory (`EXITCAL`).
    pub fn disable_calibration(&mut self) -> Result<(), Datron1271Error> {
        self.exit_calibration(None)
    }

    /// Queries the Datron 1271 external calibration due date string (`EXT_DUE?`).
    pub fn query_ext_due(&mut self) -> Result<String, Datron1271Error> {
        let raw = self.link.query("EXT_DUE?", self.io_timeout)?;
        Ok(raw.trim().trim_matches('"').to_string())
    }

    /// Clears internal Selfcal memory (`CLRMEM SELF`) under `ENBCAL SPECIAL`.
    pub fn clear_selfcal_memory(&mut self) -> Result<(), Datron1271Error> {
        self.link.write("CLRMEM SELF", self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron1271Error::Errors(errors));
        }
        Ok(())
    }

    /// Runs Datron 1271 internal source characterization (`SRCE_CAL?`).
    pub fn run_source_cal(&mut self) -> Result<Datron1271CalStepResult, Datron1271Error> {
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(900))
        };
        let raw = self.link.query("SRCE_CAL?", tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron1271Error::Errors(errors));
            }
            return Err(Datron1271Error::Parse(format!(
                "Datron 1271 SRCE_CAL? returned non-zero status `{}`",
                raw.trim()
            )));
        }
        Ok(Datron1271CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes Datron 1271 internal Selfcal (`*CAL?`) and drains the error queue.
    pub fn run_selfcal(&mut self) -> Result<Datron1271CalStepResult, Datron1271Error> {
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
                return Err(Datron1271Error::Errors(errors));
            }
            return Err(Datron1271Error::Parse(format!(
                "Datron 1271 *CAL? returned non-zero status `{}`",
                raw.trim()
            )));
        }
        Ok(Datron1271CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes a Datron 1271 external calibration step (`<setup_cmd>`, then `CAL?` or `CAL? <val>`).
    pub fn run_external_cal_point(
        &mut self,
        setup_cmd: &str,
        certified_value: Option<f64>,
    ) -> Result<Datron1271CalStepResult, Datron1271Error> {
        let cal_cmd = match certified_value {
            None => "CAL?".to_string(),
            Some(v) => {
                if !v.is_finite() || v.abs() > 2.0e9 {
                    return Err(Datron1271Error::InvalidParameter(format!(
                        "certified standard value `{v}` is outside valid Datron 1271 range"
                    )));
                }
                if v == 0.0 {
                    "CAL?".to_string()
                } else {
                    format!("CAL? {v:.9E}")
                }
            }
        };
        self.link.write(setup_cmd, self.io_timeout)?;
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(300))
        };
        let raw = self.link.query(&cal_cmd, tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron1271Error::Errors(errors));
            }
            return Err(Datron1271Error::Parse(format!(
                "Datron 1271 `{cal_cmd}` returned non-zero status `{}`",
                raw.trim()
            )));
        }
        Ok(Datron1271CalStepResult {
            passed,
            code,
            raw_reply: raw.trim().to_string(),
            errors,
            timestamp: Utc::now(),
        })
    }

    /// Executes the Datron 1271 **Special Internal** calibration procedure:
    /// `ENBCAL SPECIAL[,<pass>]` -> optional `CLRMEM SELF` -> optional `SRCE_CAL?` -> `*CAL?` ->
    /// optional `SELFCORR ON` -> `EXITCAL ["<date>"]`.
    pub fn run_special_internal_cal(
        &mut self,
        passnumber: &str,
        clear_selfcal_memory: bool,
        run_source_cal: bool,
        enable_selfcorr_after: bool,
        date_stamp: Option<&str>,
    ) -> Result<Datron1271CalStepResult, Datron1271Error> {
        self.enable_calibration(Datron1271CalScope::Special, passnumber)?;
        let res = (|| -> Result<Datron1271CalStepResult, Datron1271Error> {
            if clear_selfcal_memory {
                self.clear_selfcal_memory()?;
            }
            if run_source_cal {
                let _ = self.run_source_cal()?;
            }
            let sc = self.run_selfcal()?;
            if enable_selfcorr_after {
                self.set_selfcorr(true)?;
            }
            Ok(sc)
        })();
        let exit_res = self.exit_calibration(if res.is_ok() { date_stamp } else { None });
        match (res, exit_res) {
            (Ok(step), Ok(())) => Ok(step),
            (Err(e), _) => Err(e),
            (Ok(_), Err(e)) => Err(e),
        }
    }
}
