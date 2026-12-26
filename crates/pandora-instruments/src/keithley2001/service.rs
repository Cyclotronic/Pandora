//! Keithley Model 2001 self-test, adjustment lock inspection, non-destructive
//! adjustment constants backup, AC self-adjustment, and B-firmware-gated
//! Keithley Model 1801 Nanovolt Preamp adjustment routines.
//!
//! Terminology follows BIPM / GUM conventions: *Adjustment* denotes altering
//! internal constants or EEPROM data, whereas *Calibration* denotes verification
//! and measurement against a known reference.

use super::{Keithley2001Driver, Keithley2001Error, KEITHLEY2001_CAL_AC_SELF_TIMEOUT_SECS};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Result of running `*TST?` and draining the SCPI error queue on a Keithley 2001.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2001SelfTestResult {
    pub model: String,
    pub serial: String,
    pub tst_code: i32,
    pub elapsed_secs: f64,
    pub faults: Vec<(i32, String)>,
    pub passed: bool,
}

/// Snapshot of Keithley 2001 adjustment lock state and stored adjustment/due dates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2001AdjustmentStatus {
    pub adjustment_unlocked: bool,
    pub adjustment_date: String,
    pub adjustment_due_date: String,
    #[serde(default)]
    pub cal_count: Option<u32>,
    pub preamp_1801_firmware_supported: bool,
    pub preamp_1801_present: bool,
}

/// Keithley Model 1801 Nanovolt Preamp adjustment steps performed with a B-firmware
/// Keithley Model 2001 host DMM.
///
/// The host Keithley 2001 must be fully verified/adjusted first, and the Model 1801
/// preamp requires a 15-minute thermal warmup (`23 °C ± 1 °C`) with a low-thermal short
/// (e.g. Keithley 8610) before zero/gain adjustment.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley1801AdjustmentStep {
    /// Low-thermal short zero adjustment for the 1801 preamp (`:CAL:PROT:PRE:ZERO`).
    ZeroShort,
    /// Full-scale DC voltage gain adjustment on the `20 µV` range (`±18..20 µV` nominal).
    Gain20uV(f64),
    /// Full-scale DC voltage gain adjustment on the `200 µV` range (`±180..200 µV` nominal).
    Gain200uV(f64),
    /// Full-scale DC voltage gain adjustment on the `2 mV` range (`±1.8..2.0 mV` nominal).
    Gain2mV(f64),
    /// Commit updated adjustment constants to non-volatile memory (`:CAL:PROT:SAVE`).
    SaveConstants,
    /// Lock out protected adjustment commands (`:CAL:PROT:LOCK`).
    LockAdjustment,
}

impl Keithley1801AdjustmentStep {
    /// Builds the SCPI adjustment command for this Keithley 1801 preamp step.
    pub fn scpi_command(self) -> Result<String, Keithley2001Error> {
        let check_range = |v: f64,
                           min_v: f64,
                           max_v: f64,
                           lbl: &str|
         -> Result<String, Keithley2001Error> {
            if !v.is_finite() || v.abs() < min_v || v.abs() > max_v {
                return Err(Keithley2001Error::InvalidParameter(format!(
                    "Keithley 1801 {lbl} adjustment reference {v:E} V outside expected window [{min_v:E}, {max_v:E}] V"
                )));
            }
            Ok(format!("{v:.9E}"))
        };
        match self {
            Self::ZeroShort => Ok(":CAL:PROT:PRE:ZERO".to_string()),
            Self::Gain20uV(v) => Ok(format!(
                ":CAL:PROT:PRE:V20U {}",
                check_range(v, 10e-6, 21e-6, "20 µV")?
            )),
            Self::Gain200uV(v) => Ok(format!(
                ":CAL:PROT:PRE:V200U {}",
                check_range(v, 100e-6, 210e-6, "200 µV")?
            )),
            Self::Gain2mV(v) => Ok(format!(
                ":CAL:PROT:PRE:V2M {}",
                check_range(v, 1.0e-3, 2.1e-3, "2 mV")?
            )),
            Self::SaveConstants => Ok(":CAL:PROT:SAVE".to_string()),
            Self::LockAdjustment => Ok(":CAL:PROT:LOCK".to_string()),
        }
    }

    /// Human-readable operator guidance for this adjustment step.
    pub const fn operator_prompt(self) -> &'static str {
        match self {
            Self::ZeroShort => {
                "Connect low-thermal short (e.g. Keithley 8610) to 1801 preamp input and allow thermal settling."
            }
            Self::Gain20uV(_) => {
                "Apply precision 20 µV DC reference (e.g. via calibrated low-voltage divider) to 1801 preamp input."
            }
            Self::Gain200uV(_) => {
                "Apply precision 200 µV DC reference to 1801 preamp input."
            }
            Self::Gain2mV(_) => {
                "Apply precision 2 mV DC reference to 1801 preamp input."
            }
            Self::SaveConstants => "Commit updated 1801 preamp adjustment constants to non-volatile memory.",
            Self::LockAdjustment => "Lock protected adjustment subsystem.",
        }
    }
}

impl Keithley2001Driver {
    /// Runs the IEEE-488.2 built-in self-test (`*TST?`) and drains the error queue.
    pub fn run_self_test(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Keithley2001SelfTestResult, Keithley2001Error> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let model = self.live_state.identity.model.clone();
        let serial = self.live_state.identity.serial.clone();

        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS", t)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Keithley2001Error::Cancelled);
        }

        let tst_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(60)
        };
        let reply = self.link.query("*TST?", tst_timeout)?;
        let tst_code = reply.trim().parse::<i32>().map_err(|e| {
            Keithley2001Error::Parse(format!("Unreadable *TST? reply ({reply:?}): {e}"))
        })?;
        let faults = self.drain_errors()?;
        let passed = tst_code == 0 && faults.is_empty();

        Ok(Keithley2001SelfTestResult {
            model: if model.is_empty() {
                "MODEL 2001".to_string()
            } else {
                model
            },
            serial,
            tst_code,
            elapsed_secs: start.elapsed().as_secs_f64(),
            faults,
            passed,
        })
    }

    /// Queries adjustment lock switch status and stored adjustment/due dates (read-only).
    pub fn query_adjustment_status(
        &mut self,
    ) -> Result<Keithley2001AdjustmentStatus, Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        let unlocked = self
            .link
            .query(":CAL:PROT:SWIT?", t)?
            .trim()
            .parse::<i32>()
            .map(|v| v != 0)
            .unwrap_or(false);
        let adjustment_date = self
            .link
            .query(":CAL:PROT:DATE?", t)
            .unwrap_or_default()
            .trim()
            .to_string();
        let adjustment_due_date = self
            .link
            .query(":CAL:PROT:NDUE?", t)
            .unwrap_or_default()
            .trim()
            .to_string();
        let cal_count = self
            .link
            .query(":CAL:PROT:COUN?", t)
            .ok()
            .and_then(|s| s.trim().parse::<u32>().ok());

        self.live_state.cal_unlocked = Some(unlocked);

        Ok(Keithley2001AdjustmentStatus {
            adjustment_unlocked: unlocked,
            adjustment_date,
            adjustment_due_date,
            cal_count,
            preamp_1801_firmware_supported: self.live_state.identity.supports_1801_preamp(),
            preamp_1801_present: self.live_state.options.has_1801_preamp(),
        })
    }

    /// Downloads the non-volatile adjustment constants table (`:CAL:PROT:DATA?`) for
    /// mandatory pre-adjustment backup. Read-only and works even when adjustment is locked.
    pub fn read_adjustment_data(&mut self) -> Result<String, Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(15));
        let raw = self.link.query(":CAL:PROT:DATA?", t)?;
        Ok(raw.trim().to_string())
    }

    /// Runs the unprotected AC self-adjustment routine (`:CAL:UNPR:ACC`).
    pub fn run_ac_self_adjustment(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Vec<(i32, String)>, Keithley2001Error> {
        if cancel.load(Ordering::Relaxed) {
            return Err(Keithley2001Error::Cancelled);
        }
        let is_sim = self.is_simulated_endpoint();
        let t = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(KEITHLEY2001_CAL_AC_SELF_TIMEOUT_SECS)
        };
        self.link.write("*CLS", Duration::from_secs(4))?;
        self.link.write(":CAL:UNPR:ACC", t)?;
        let _ = self.link.query("*OPC?", t)?;
        self.drain_errors()
    }

    /// Executes a single Keithley 1801 Nanovolt Preamp adjustment step.
    ///
    /// Enforces:
    /// 1. B-series main firmware on the host Keithley 2001 (`A`-firmware meters are rejected).
    /// 2. Protected adjustment switch unlocked (`:CAL:PROT:SWIT?` == `1`) unless locking.
    /// 3. Transport `WriteGateMode::CalibrationAdjustment` (enforced by `pandora-transport`).
    pub fn execute_1801_adjustment_step(
        &mut self,
        step: Keithley1801AdjustmentStep,
    ) -> Result<Vec<(i32, String)>, Keithley2001Error> {
        self.ensure_1801_firmware_supported()?;

        if !matches!(step, Keithley1801AdjustmentStep::LockAdjustment) {
            let status = self.query_adjustment_status()?;
            if !status.adjustment_unlocked {
                return Err(Keithley2001Error::AdjustmentLocked);
            }
        }

        let cmd = step.scpi_command()?;
        let t = if self.is_simulated_endpoint() {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(60)
        };
        self.link.write(&cmd, t)?;
        let _ = self.link.query("*OPC?", t)?;
        if matches!(step, Keithley1801AdjustmentStep::LockAdjustment) {
            self.live_state.cal_unlocked = Some(false);
        }
        self.drain_errors()
    }

    /// Locks out protected adjustment over the bus (`:CAL:PROT:LOCK`).
    pub fn lock_adjustment(&mut self) -> Result<(), Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(":CAL:PROT:LOCK", t)?;
        self.live_state.cal_unlocked = Some(false);
        Ok(())
    }
}
