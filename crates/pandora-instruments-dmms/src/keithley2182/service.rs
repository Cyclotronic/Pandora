//! Service diagnostics and BIPM/GUM-compliant Adjustment procedures for the
//! Keithley Model 2182 and Model 2182A Dual-Channel Nanovoltmeters.
//!
//! Terminology policy (BIPM VIM / GUM):
//! - "Calibration" = verification / measurement against a reference standard (read-only).
//! - "Adjustment"  = modifying internal zero/gain constants or non-volatile calibration RAM.
//!   All mutating adjustment operations are strictly gated behind
//!   `WriteGateMode::CalibrationUnlocked`.

use super::{
    build_adjustment_code_command, build_adjustment_date_command, parse_bool_reply,
    Keithley2182AdjustmentStep, Keithley2182Driver, Keithley2182Error,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};

/// Result of a Keithley 2182/2182A `*TST?` power-on self-test.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Keithley2182SelfTestResult {
    pub passed: bool,
    pub raw_code: i32,
    pub errors: Vec<(i32, String)>,
}

/// Snapshot of Keithley 2182/2182A adjustment lock status, count, and stored dates.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Keithley2182AdjustmentStatus {
    /// `true` when the protected calibration/adjustment lock is unlocked (`:CAL:PROT:SWIT?` == 1).
    pub unlocked: bool,
    /// Cumulative non-volatile adjustment counter (`:CAL:PROT:COUNT?`).
    pub adjustment_count: u32,
    /// Last adjustment date (`:CAL:PROT:DATE?`).
    pub adjustment_date: String,
    /// Next adjustment due date (`:CAL:PROT:NDUE?`).
    pub adjustment_due_date: String,
}

impl Keithley2182Driver {
    /// Runs the internal hardware self-test (`*TST?`) with `*CLS` pre-clear and 60s timeout,
    /// then drains `:SYST:ERR?`.
    pub fn self_test(&mut self) -> Result<Keithley2182SelfTestResult, Keithley2182Error> {
        let _ = self.link.write("*CLS", self.io_timeout);
        let _ = self.drain_errors();
        let tmo = self.io_timeout.max(std::time::Duration::from_secs(60));
        let raw = self.link.query("*TST?", tmo)?;
        let code = raw.trim().parse::<i32>().map_err(|e| {
            Keithley2182Error::Parse(format!("Unreadable *TST? reply ({raw:?}): {e}"))
        })?;
        let errors = self.drain_errors()?;
        Ok(Keithley2182SelfTestResult {
            passed: code == 0 && errors.is_empty(),
            raw_code: code,
            errors,
        })
    }

    /// Reads protected adjustment status, count, and dates (read-only).
    pub fn read_adjustment_status(
        &mut self,
    ) -> Result<Keithley2182AdjustmentStatus, Keithley2182Error> {
        let swit_raw = self.query_str(":CAL:PROT:SWIT?")?;
        let unlocked = parse_bool_reply(&swit_raw).unwrap_or(false);
        let count_raw = self.query_str(":CAL:PROT:COUNT?").unwrap_or_default();
        let adjustment_count = count_raw.trim().parse::<u32>().unwrap_or(0);
        let adjustment_date = self
            .query_str(":CAL:PROT:DATE?")
            .unwrap_or_default()
            .trim()
            .to_string();
        let adjustment_due_date = self
            .query_str(":CAL:PROT:NDUE?")
            .unwrap_or_default()
            .trim()
            .to_string();

        self.live_state.adjustment_unlocked = Some(unlocked);
        self.live_state.adjustment_count = Some(adjustment_count);
        self.live_state.adjustment_date = Some(adjustment_date.clone());
        self.live_state.adjustment_due_date = Some(adjustment_due_date.clone());
        self.live_state.updated_at = Utc::now();

        Ok(Keithley2182AdjustmentStatus {
            unlocked,
            adjustment_count,
            adjustment_date,
            adjustment_due_date,
        })
    }

    /// Downloads the non-volatile adjustment constants table (`:CAL:PROT:DATA?`) for
    /// mandatory pre-adjustment backup. Read-only and works even when adjustment is locked.
    pub fn read_adjustment_data(&mut self) -> Result<String, Keithley2182Error> {
        let raw = self.query_str(":CAL:PROT:DATA?")?;
        Ok(raw.trim().to_string())
    }

    /// Unlocks and initiates protected adjustment (`:CAL:PROT:CODE '<code>'` + `:CAL:PROT:INIT`).
    /// Strictly blocked outside `WriteGateMode::CalibrationUnlocked`.
    pub fn begin_adjustment(&mut self, security_code: &str) -> Result<(), Keithley2182Error> {
        let code_cmd = build_adjustment_code_command(security_code)?;
        self.write_cmd(":INIT:CONT OFF")?;
        self.write_cmd(":ABOR")?;
        self.write_cmd(&code_cmd)?;
        self.write_cmd(":CAL:PROT:INIT")?;
        self.live_state.adjustment_unlocked = Some(true);
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Executes a single BIPM/GUM adjustment step (`:CAL:PROT:DC:STEP1..4` or
    /// `:CAL:PROT:PCAL:STEP0..2`), waits for `*OPC?`, and checks `:SYST:ERR?`.
    /// Requires `WriteGateMode::CalibrationUnlocked` and active adjustment session.
    pub fn execute_adjustment_step(
        &mut self,
        step: &Keithley2182AdjustmentStep,
    ) -> Result<(), Keithley2182Error> {
        if self.live_state.adjustment_unlocked == Some(false) {
            return Err(Keithley2182Error::AdjustmentLocked);
        }
        self.write_cmd(&step.scpi_command)?;
        let _ = self.query_str("*OPC?")?;
        let errs = self.drain_errors()?;
        if !errs.is_empty() {
            return Err(Keithley2182Error::AdjustmentFailed(format!(
                "Step {} ({}) reported SCPI errors: {errs:?}",
                step.step_index, step.title
            )));
        }
        Ok(())
    }

    /// Writes adjustment date and next due date, saves to NVRAM (`:CAL:PROT:SAVE`), and
    /// locks protected adjustment (`:CAL:PROT:LOCK`).
    pub fn finalize_and_save_adjustment(
        &mut self,
        cal_ymd: (u16, u8, u8),
        due_ymd: (u16, u8, u8),
    ) -> Result<(), Keithley2182Error> {
        let date_cmd = build_adjustment_date_command(false, cal_ymd.0, cal_ymd.1, cal_ymd.2)?;
        let ndue_cmd = build_adjustment_date_command(true, due_ymd.0, due_ymd.1, due_ymd.2)?;
        self.write_cmd(&date_cmd)?;
        self.write_cmd(&ndue_cmd)?;
        self.write_cmd(":CAL:PROT:SAVE")?;
        self.write_cmd(":CAL:PROT:LOCK")?;
        self.live_state.adjustment_unlocked = Some(false);
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }

    /// Locks out protected adjustment (`:CAL:PROT:LOCK`) without saving pending constants.
    pub fn lock_adjustment(&mut self) -> Result<(), Keithley2182Error> {
        self.write_cmd(":CAL:PROT:LOCK")?;
        self.live_state.adjustment_unlocked = Some(false);
        self.live_state.updated_at = Utc::now();
        self.check_no_errors()
    }
}
