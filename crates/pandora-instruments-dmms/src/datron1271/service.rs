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

/// Special calibration subsystem target for Datron 1271 `CHSE?` under `ENBCAL SPECIAL`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Datron1271SpecialTarget {
    /// A-D converter multi-resolution alignment (`CHSE? ADC`).
    Adc,
    /// Analog output DAC calibration (`CHSE? DAC`; requires analog output looped to input).
    Dac,
    /// Frequency counter calibration (`CHSE? FREQ`; requires AC option + external reference).
    Freq,
}

impl Datron1271SpecialTarget {
    pub const fn token(self) -> &'static str {
        match self {
            Self::Adc => "ADC",
            Self::Dac => "DAC",
            Self::Freq => "FREQ",
        }
    }
}

/// Options for the OEM Datron 1271 Special Internal Calibration workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1271SpecialInternalOptions {
    pub passnumber: String,
    pub clear_selfcal_memory: bool,
    pub chse_adc: bool,
    pub chse_dac: bool,
    pub chse_freq: bool,
    /// Optional mains line-frequency synchronization (`Some(50)` or `Some(60)`).
    pub line_freq_hz: Option<u8>,
    pub run_source_cal: bool,
    pub run_selfcal: bool,
    pub enable_selfcorr_after: bool,
    pub date_stamp: Option<String>,
}

/// Outcome of a Datron 1271 calibration step (`*CAL?`, `CHSE?`, `SRCE_CAL?`, or `CAL? <value>`).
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

    /// Queries the active mains line-frequency synchronization (`LINEF?` -> 50 or 60 Hz).
    pub fn query_line_frequency(&mut self) -> Result<u8, Datron1271Error> {
        let raw = self.link.query("LINEF?", self.io_timeout)?;
        raw.trim()
            .parse::<u8>()
            .map_err(|_| Datron1271Error::Parse(format!("invalid LINEF? reply `{}`", raw.trim())))
    }

    /// Sets mains line-frequency synchronization (`LINEF 50` or `LINEF 60`) under `ENBCAL SPECIAL`.
    pub fn set_line_frequency(&mut self, hz: u8) -> Result<(), Datron1271Error> {
        if hz != 50 && hz != 60 {
            return Err(Datron1271Error::InvalidParameter(format!(
                "Datron 1271 LINEF must be 50 or 60 Hz (got {hz})"
            )));
        }
        self.link.write(&format!("LINEF {hz}"), self.io_timeout)?;
        let errors = self.drain_errors().unwrap_or_default();
        if !errors.is_empty() {
            return Err(Datron1271Error::Errors(errors));
        }
        Ok(())
    }

    /// Triggers a Datron 1271 Special Calibration (`CHSE? ADC`, `CHSE? DAC`, or `CHSE? FREQ`)
    /// under `ENBCAL SPECIAL`.
    pub fn run_special_chse(
        &mut self,
        target: Datron1271SpecialTarget,
    ) -> Result<Datron1271CalStepResult, Datron1271Error> {
        let cmd = format!("CHSE? {}", target.token());
        let tmo = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            self.io_timeout.max(Duration::from_secs(600))
        };
        let raw = self.link.query(&cmd, tmo)?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        let passed = code == 0 && errors.is_empty();
        if !passed {
            if !errors.is_empty() {
                return Err(Datron1271Error::Errors(errors));
            }
            return Err(Datron1271Error::Parse(format!(
                "Datron 1271 `{cmd}` returned non-zero status `{}`",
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

    /// Executes the OEM Datron 1271 **Special Internal** calibration procedure with proper scope
    /// transitions:
    /// 1. `ENBCAL SPECIAL[,<pass>]` -> optional `LINEF 50|60` -> optional `CLRMEM SELF` ->
    ///    `CHSE? ADC` / `CHSE? DAC` / `CHSE? FREQ` -> `EXITCAL`
    /// 2. Optional `ENBCAL EXTNL[,<pass>]` -> `SRCE_CAL?` -> `EXITCAL`
    /// 3. Optional `ENBCAL SELF[,<pass>]` -> `*CAL?` -> `EXITCAL ["<date>"]`
    /// 4. Optional `SELFCORR ON`
    pub fn run_special_internal_cal_with_options(
        &mut self,
        opts: &Datron1271SpecialInternalOptions,
    ) -> Result<Datron1271CalStepResult, Datron1271Error> {
        let pass = opts.passnumber.trim();
        let stamp_opt = opts
            .date_stamp
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let mut last_step: Option<Datron1271CalStepResult> = None;

        // Phase 1: ENBCAL SPECIAL (LINEF / CLRMEM SELF / CHSE? ADC|DAC|FREQ) -> EXITCAL
        let needs_special = opts.line_freq_hz.is_some()
            || opts.clear_selfcal_memory
            || opts.chse_adc
            || opts.chse_dac
            || opts.chse_freq;
        if needs_special {
            self.enable_calibration(Datron1271CalScope::Special, pass)?;
            let phase1 = (|| -> Result<(), Datron1271Error> {
                if let Some(hz) = opts.line_freq_hz {
                    self.set_line_frequency(hz)?;
                }
                if opts.clear_selfcal_memory {
                    self.clear_selfcal_memory()?;
                }
                if opts.chse_adc {
                    last_step = Some(self.run_special_chse(Datron1271SpecialTarget::Adc)?);
                }
                if opts.chse_dac {
                    last_step = Some(self.run_special_chse(Datron1271SpecialTarget::Dac)?);
                }
                if opts.chse_freq {
                    last_step = Some(self.run_special_chse(Datron1271SpecialTarget::Freq)?);
                }
                Ok(())
            })();
            let exit1 = self.exit_calibration(None);
            phase1?;
            exit1?;
        }

        // Phase 2: Optional ENBCAL EXTNL -> SRCE_CAL? -> EXITCAL
        if opts.run_source_cal {
            self.enable_calibration(Datron1271CalScope::External, pass)?;
            let phase2 = self.run_source_cal();
            let exit2 = self.exit_calibration(None);
            last_step = Some(phase2?);
            exit2?;
        }

        // Phase 3: Optional ENBCAL SELF -> *CAL? -> EXITCAL ["<date>"]
        if opts.run_selfcal {
            self.enable_calibration(Datron1271CalScope::SelfCal, pass)?;
            let phase3 = self.run_selfcal();
            let exit3 = self.exit_calibration(if phase3.is_ok() { stamp_opt } else { None });
            last_step = Some(phase3?);
            exit3?;
        }

        if opts.enable_selfcorr_after {
            self.set_selfcorr(true)?;
        }

        Ok(last_step.unwrap_or_else(|| Datron1271CalStepResult {
            passed: true,
            code: 0,
            raw_reply: "0".to_string(),
            errors: Vec::new(),
            timestamp: Utc::now(),
        }))
    }

    /// Executes the Datron 1271 **Special Internal** calibration procedure with default `CHSE? ADC`
    /// and `*CAL?`.
    pub fn run_special_internal_cal(
        &mut self,
        passnumber: &str,
        clear_selfcal_memory: bool,
        run_source_cal: bool,
        enable_selfcorr_after: bool,
        date_stamp: Option<&str>,
    ) -> Result<Datron1271CalStepResult, Datron1271Error> {
        self.run_special_internal_cal_with_options(&Datron1271SpecialInternalOptions {
            passnumber: passnumber.to_string(),
            clear_selfcal_memory,
            chse_adc: true,
            chse_dac: false,
            chse_freq: false,
            line_freq_hz: None,
            run_source_cal,
            run_selfcal: true,
            enable_selfcorr_after,
            date_stamp: date_stamp.map(str::to_string),
        })
    }
}

#[cfg(test)]
mod special_cal_tests {
    use super::*;
    use pandora_transport::{EndpointConfig, TransportHub, WriteGateMode};

    #[test]
    fn datron1271_special_internal_cal_transitions_scopes_cleanly() {
        let hub = TransportHub::new();
        let sess = hub
            .open_session(
                "Datron 1271",
                EndpointConfig::Simulated {
                    profile: "datron1271".to_string(),
                    pad: 16,
                },
                WriteGateMode::MeterDatron1281CalUnlocked,
            )
            .expect("open sim 1271");
        let mut drv = Datron1271Driver::new(sess);
        let res = drv
            .run_special_internal_cal_with_options(&Datron1271SpecialInternalOptions {
                passnumber: "1271".to_string(),
                clear_selfcal_memory: true,
                chse_adc: true,
                chse_dac: false,
                chse_freq: false,
                line_freq_hz: Some(50),
                run_source_cal: true,
                run_selfcal: true,
                enable_selfcorr_after: true,
                date_stamp: Some("010227".to_string()),
            })
            .expect("special internal cal");
        assert!(res.passed);
        assert_eq!(drv.query_line_frequency().expect("LINEF?"), 50);
    }
}
