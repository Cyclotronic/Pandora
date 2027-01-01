//! BIPM / GUM-compliant Adjustment (modifying internal calibration constants) and
//! Self-Test service procedures for the Keithley Model 182 / 182-M.
//!
//! All state-mutating adjustment commands (`V<val>X`, `C1X`, `L1X`) are strictly gated
//! by `pandora_transport::WriteGateMode::CalibrationUnlocked`.

use super::{
    build_nvram_store_command, Keithley182AdjustmentStep, Keithley182Driver, Keithley182Error,
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Snapshot of stored Keithley 182 adjustment constants and metadata (`U11X`, `U14X`, `U2X`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley182AdjustmentStatus {
    pub firmware: String,
    pub stored_message: String,
    pub cal_constants_raw: String,
    pub queried_at: DateTime<Utc>,
}

/// Result of a Keithley 182 error/self-test status verification.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley182SelfTestResult {
    pub passed: bool,
    pub errors: Vec<String>,
    pub timestamp: DateTime<Utc>,
}

impl Keithley182Driver {
    /// Queries stored adjustment constants (`U11X`), stored calibration message (`U14X`),
    /// and firmware revision (`U2X`). Safe in `WriteGateMode::ReadOnly`.
    pub fn query_adjustment_status(
        &mut self,
    ) -> Result<Keithley182AdjustmentStatus, Keithley182Error> {
        let firmware = self.query_str("U2X")?.trim().to_string();
        let stored_message = self.query_str("U14X")?.trim().to_string();
        let cal_constants_raw = self.query_str("U11X")?.trim().to_string();
        let now = Utc::now();

        self.live_state.identity.firmware = firmware.clone();
        self.live_state.stored_message = Some(stored_message.clone());
        self.live_state.cal_constants_raw = Some(cal_constants_raw.clone());
        self.live_state.updated_at = now;

        Ok(Keithley182AdjustmentStatus {
            firmware,
            stored_message,
            cal_constants_raw,
            queried_at: now,
        })
    }

    /// Executes a single BIPM/GUM adjustment step (`V<val>X` / `C1...X` / `L1X`) and checks
    /// the `U1X` error status word. Requires `WriteGateMode::CalibrationUnlocked`.
    pub fn execute_adjustment_step(
        &mut self,
        step: &Keithley182AdjustmentStep,
    ) -> Result<(), Keithley182Error> {
        self.write_cmd(&step.ddc_command)?;
        let errs = self.check_errors()?;
        if !errs.is_empty() {
            return Err(Keithley182Error::AdjustmentFailed(format!(
                "Step {} ({}) reported U1X errors: {:?}",
                step.step_index, step.title, errs
            )));
        }
        Ok(())
    }

    /// Commits pending adjustment constants to Keithley 182 NVRAM (`L1X`) and verifies `U1X`.
    /// Requires `WriteGateMode::CalibrationUnlocked`.
    pub fn store_adjustment_constants(&mut self) -> Result<(), Keithley182Error> {
        self.write_cmd(build_nvram_store_command())?;
        let errs = self.check_errors()?;
        if !errs.is_empty() {
            return Err(Keithley182Error::AdjustmentFailed(format!(
                "NVRAM store (L1X) reported U1X errors: {:?}",
                errs
            )));
        }
        Ok(())
    }

    /// Runs a non-destructive status/error check (`U1X`) to confirm instrument health.
    pub fn run_self_test(&mut self) -> Result<Keithley182SelfTestResult, Keithley182Error> {
        let errors = self.check_errors()?;
        Ok(Keithley182SelfTestResult {
            passed: errors.is_empty(),
            errors,
            timestamp: Utc::now(),
        })
    }
}
