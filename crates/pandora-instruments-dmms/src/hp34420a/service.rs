//! Service diagnostics and BIPM/GUM-compliant Adjustment procedures for the
//! HP / Agilent / Keysight 34420A NanoVolt / Micro-Ohm Meter.
//!
//! Terminology policy (BIPM VIM / GUM):
//! - "Calibration" = verification / measurement against a reference standard (read-only).
//! - "Adjustment"  = modifying internal zero/gain constants or non-volatile calibration RAM.
//!   All adjustment operations require explicit `WriteGateMode::ArmedForSession` authorization.

use super::{
    build_adjustment_security_command, build_adjustment_string_command, parse_bool_reply,
    Hp34420aAdjustmentStep, Hp34420aAdjustmentTier, Hp34420aDriver, Hp34420aError,
    Hp34420aMeasureConfig,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};

/// Result of an HP / Agilent 34420A `*TST?` power-on self-test.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hp34420aSelfTestResult {
    pub passed: bool,
    pub raw_code: i32,
    pub errors: Vec<(i32, String)>,
}

/// Snapshot of HP / Agilent 34420A adjustment security, count, and metadata string.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Hp34420aAdjustmentStatus {
    /// `true` when adjustment security is locked (`CAL:SEC:STAT?` == 1).
    pub secured: bool,
    /// Cumulative non-volatile adjustment counter (`CAL:COUN?`).
    pub adjustment_count: u32,
    /// Stored adjustment identification string (`CAL:STR?`).
    pub adjustment_string: String,
}

impl Hp34420aDriver {
    /// Runs the internal hardware self-test (`*TST?`) with `*CLS` pre-clear and 60s timeout,
    /// then drains `SYST:ERR?`.
    pub fn self_test(&mut self) -> Result<Hp34420aSelfTestResult, Hp34420aError> {
        let _ = self.link.write("*CLS", self.io_timeout);
        let _ = self.drain_errors();
        let tmo = self.io_timeout.max(std::time::Duration::from_secs(60));
        let raw = self.link.query("*TST?", tmo)?;
        let code = raw
            .trim()
            .parse::<i32>()
            .map_err(|e| Hp34420aError::Parse(format!("Unreadable *TST? reply ({raw:?}): {e}")))?;
        let errors = self.drain_errors()?;
        Ok(Hp34420aSelfTestResult {
            passed: code == 0 && errors.is_empty(),
            raw_code: code,
            errors,
        })
    }

    /// Reads the current adjustment security state, count, and stored string (read-only).
    pub fn read_adjustment_status(&mut self) -> Result<Hp34420aAdjustmentStatus, Hp34420aError> {
        let sec_raw = self.query_str("CAL:SEC:STAT?")?;
        let secured = parse_bool_reply(&sec_raw)?;
        let count_raw = self.query_str("CAL:COUN?")?;
        let adjustment_count = count_raw.trim().parse::<u32>().unwrap_or(0);
        let str_raw = self.query_str("CAL:STR?")?;
        let adjustment_string = str_raw.trim().trim_matches('"').to_string();

        self.live_state.adjustment_secured = Some(secured);
        self.live_state.adjustment_count = Some(adjustment_count);
        self.live_state.adjustment_string = Some(adjustment_string.clone());
        self.live_state.updated_at = Utc::now();

        Ok(Hp34420aAdjustmentStatus {
            secured,
            adjustment_count,
            adjustment_string,
        })
    }

    /// Unlocks internal adjustment security (`CAL:SEC:STAT OFF,<code>`).
    /// Blocked by the transport write gate unless `WriteGateMode::ArmedForSession` is active.
    pub fn unlock_adjustment(&mut self, security_code: &str) -> Result<(), Hp34420aError> {
        let cmd = build_adjustment_security_command(false, security_code)?;
        self.write_cmd(&cmd)?;
        self.live_state.adjustment_secured = Some(false);
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Re-locks internal adjustment security (`CAL:SEC:STAT ON,<code>`).
    pub fn lock_adjustment(&mut self, security_code: &str) -> Result<(), Hp34420aError> {
        let cmd = build_adjustment_security_command(true, security_code)?;
        self.write_cmd(&cmd)?;
        self.live_state.adjustment_secured = Some(true);
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Writes the stored adjustment metadata string (`CAL:STR "<text>"`).
    pub fn set_adjustment_string(&mut self, text: &str) -> Result<(), Hp34420aError> {
        let cmd = build_adjustment_string_command(text);
        self.write_cmd(&cmd)?;
        self.live_state.adjustment_string = Some(text.chars().take(40).collect());
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Executes one BIPM/GUM adjustment step (standard or low-level PCAL).
    ///
    /// Configures the meter for the step's function & range, selects `CAL:OUTP ZERO|GAIN`
    /// when applicable, sends `CAL:VAL <reference_value_si>`, and queries `:CAL?` (`+0` = pass).
    /// Requires `WriteGateMode::CalibrationUnlocked` and unlocked adjustment security.
    pub fn execute_adjustment_step(
        &mut self,
        step: &Hp34420aAdjustmentStep,
    ) -> Result<(), Hp34420aError> {
        if self.live_state.adjustment_secured == Some(true) {
            return Err(Hp34420aError::AdjustmentLocked);
        }
        let cfg = Hp34420aMeasureConfig {
            function: step.function,
            range: step.range,
            autorange: false,
            nplc: 100.0,
            autozero: true,
            filter_enabled: true,
            null_enabled: false,
            null_offset_si: None,
            ..Hp34420aMeasureConfig::default()
        };
        self.configure(&cfg)?;

        if step.tier == Hp34420aAdjustmentTier::LowLevelPcalAdjustment {
            let outp = if step.is_zero_step { "ZERO" } else { "GAIN" };
            self.write_cmd(&format!("CAL:OUTP {outp}"))?;
        }
        self.write_cmd(&format!("CAL:VAL {:.9E}", step.reference_value_si))?;
        let reply = self.query_str(":CAL?")?;
        let code = reply
            .trim()
            .parse::<i32>()
            .map_err(|e| Hp34420aError::Parse(format!("Unreadable CAL? reply ({reply:?}): {e}")))?;
        if code != 0 {
            let errs = self.drain_errors().unwrap_or_default();
            return Err(Hp34420aError::AdjustmentFailed { code, errors: errs });
        }
        self.check_no_errors()
    }
}
