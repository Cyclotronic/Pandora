//! Keithley Model 2002 self-test, calibration lock inspection, non-destructive
//! calibration data backup, AC self-calibration, and comprehensive calibration
//! command builders verified against Calibration Manual `2002-905-01` Table 2-1.

use super::{Keithley2002Driver, Keithley2002Error, KEITHLEY2002_CAL_AC_SELF_TIMEOUT_SECS};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Result of running `*TST?` and draining the SCPI error queue on a Keithley 2002.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2002SelfTestResult {
    pub model: String,
    pub serial: String,
    pub tst_code: i32,
    pub elapsed_secs: f64,
    pub faults: Vec<(i32, String)>,
    pub passed: bool,
}

/// Snapshot of Keithley 2002 calibration lock states and stored calibration dates.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2002CalStatus {
    pub comprehensive_unlocked: bool,
    pub low_level_unlocked: bool,
    pub cal_date: String,
    pub cal_due_date: String,
    #[serde(default)]
    pub cal_count: Option<u32>,
}

/// Comprehensive and AC self-calibration steps defined in `2002-905-01` Table 2-1.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keithley2002CalStep {
    /// `:CAL:PROT:DC:ZERO` (low-thermal short on HI/LO/SENSE).
    Zero,
    /// `:CAL:PROT:DC:V2 <volts>` (+2.0 V nominal, 0.95..2.05 V accepted).
    V2(f64),
    /// `:CAL:PROT:DC:V20 <volts>` (+20.0 V nominal, 9.5..20.5 V accepted).
    V20(f64),
    /// `:CAL:PROT:DC:OHM1M <ohms>` (1 MΩ standard).
    Ohm1M(f64),
    /// `:CAL:PROT:DC:OHM200K <ohms>` (200 kΩ standard).
    Ohm200k(f64),
    /// `:CAL:PROT:DC:OHM20K <ohms>` (20 kΩ standard).
    Ohm20k(f64),
    /// `:CAL:PROT:DC:OHM2K <ohms>` (2 kΩ standard).
    Ohm2k(f64),
    /// `:CAL:PROT:DC:OHM200 <ohms>` (200 Ω standard).
    Ohm200(f64),
    /// `:CAL:PROT:DC:OHM20 <ohms>` (20 Ω standard).
    Ohm20(f64),
    /// `:CAL:PROT:DC:A200U <amps>` (200 µA DC standard).
    A200u(f64),
    /// `:CAL:PROT:DC:A2M <amps>` (2 mA DC standard).
    A2m(f64),
    /// `:CAL:PROT:DC:A20M <amps>` (20 mA DC standard).
    A20m(f64),
    /// `:CAL:PROT:DC:A200M <amps>` (200 mA DC standard).
    A200m(f64),
    /// `:CAL:PROT:DC:A2 <amps>` (2 A DC standard).
    A2(f64),
    /// `:CAL:PROT:DC:OPEN` (open-circuit inputs, all leads disconnected).
    Open,
    /// `:CAL:UNPR:ACC` (AC self-calibration, does not require CAL switch unlocked).
    AcSelfCal,
}

impl Keithley2002CalStep {
    /// Returns the exact SCPI calibration command from `2002-905-01` Table 2-1, enforcing the
    /// Calibration Manual Table 3-2 (p. 3-6) and p. 3-11 acceptance windows on every step.
    pub fn scpi_command(self) -> Result<String, Keithley2002Error> {
        let fmt_val = |v: f64,
                       min_v: f64,
                       max_v: f64,
                       label: &str|
         -> Result<String, Keithley2002Error> {
            if !v.is_finite() || !(min_v..=max_v).contains(&v) {
                return Err(Keithley2002Error::InvalidParameter(format!(
                    "Calibration value for {label} ({v:E}) out of documented window [{min_v:E}, {max_v:E}]"
                )));
            }
            Ok(format!("{v:.9E}"))
        };
        match self {
            Self::Zero => Ok(":CAL:PROT:DC:ZERO".to_string()),
            Self::V2(v) => Ok(format!(":CAL:PROT:DC:V2 {}", fmt_val(v, 0.95, 2.05, "V2")?)),
            Self::V20(v) => Ok(format!(
                ":CAL:PROT:DC:V20 {}",
                fmt_val(v, 9.5, 20.5, "V20")?
            )),
            Self::Ohm1M(v) => Ok(format!(
                ":CAL:PROT:DC:OHM1M {}",
                fmt_val(v, 0.95e6, 1.05e6, "OHM1M")?
            )),
            Self::Ohm200k(v) => Ok(format!(
                ":CAL:PROT:DC:OHM200K {}",
                fmt_val(v, 95.0e3, 205.0e3, "OHM200K")?
            )),
            Self::Ohm20k(v) => Ok(format!(
                ":CAL:PROT:DC:OHM20K {}",
                fmt_val(v, 9.5e3, 20.5e3, "OHM20K")?
            )),
            Self::Ohm2k(v) => Ok(format!(
                ":CAL:PROT:DC:OHM2K {}",
                fmt_val(v, 950.0, 2050.0, "OHM2K")?
            )),
            Self::Ohm200(v) => Ok(format!(
                ":CAL:PROT:DC:OHM200 {}",
                fmt_val(v, 95.0, 205.0, "OHM200")?
            )),
            Self::Ohm20(v) => Ok(format!(
                ":CAL:PROT:DC:OHM20 {}",
                fmt_val(v, 9.5, 20.5, "OHM20")?
            )),
            Self::A200u(v) => Ok(format!(
                ":CAL:PROT:DC:A200U {}",
                fmt_val(v, 95.0e-6, 205.0e-6, "A200U")?
            )),
            Self::A2m(v) => Ok(format!(
                ":CAL:PROT:DC:A2M {}",
                fmt_val(v, 0.95e-3, 2.05e-3, "A2M")?
            )),
            Self::A20m(v) => Ok(format!(
                ":CAL:PROT:DC:A20M {}",
                fmt_val(v, 9.5e-3, 20.5e-3, "A20M")?
            )),
            Self::A200m(v) => Ok(format!(
                ":CAL:PROT:DC:A200M {}",
                fmt_val(v, 95.0e-3, 205.0e-3, "A200M")?
            )),
            Self::A2(v) => Ok(format!(":CAL:PROT:DC:A2 {}", fmt_val(v, 0.95, 2.05, "A2")?)),
            Self::Open => Ok(":CAL:PROT:DC:OPEN".to_string()),
            Self::AcSelfCal => Ok(":CAL:UNPR:ACC".to_string()),
        }
    }

    pub const fn requires_cal_unlock(self) -> bool {
        !matches!(self, Self::AcSelfCal)
    }
}

impl Keithley2002Driver {
    /// Runs the IEEE-488.2 built-in self-test (`*TST?`) and drains the error queue.
    pub fn run_self_test(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Keithley2002SelfTestResult, Keithley2002Error> {
        let start = Instant::now();
        let is_sim = self.is_simulated_endpoint();
        let model = self.live_state.identity.model.clone();
        let serial = self.live_state.identity.serial.clone();

        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("*CLS", t)?;
        let _ = self.drain_errors();

        if cancel.load(Ordering::Relaxed) {
            return Err(Keithley2002Error::Cancelled);
        }

        let tst_timeout = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(60)
        };
        let reply = self.link.query("*TST?", tst_timeout)?;
        let tst_code = reply.trim().parse::<i32>().map_err(|e| {
            Keithley2002Error::Parse(format!("Unreadable *TST? reply ({reply:?}): {e}"))
        })?;
        let faults = self.drain_errors()?;
        let passed = tst_code == 0 && faults.is_empty();

        Ok(Keithley2002SelfTestResult {
            model: if model.is_empty() {
                "MODEL 2002".to_string()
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

    /// Queries calibration lock switch status and stored calibration/due dates (read-only;
    /// does not require the recessed CAL switch to be unlocked).
    pub fn query_cal_status(&mut self) -> Result<Keithley2002CalStatus, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        let comp = self
            .link
            .query(":CAL:PROT:SWIT?", t)?
            .trim()
            .parse::<i32>()
            .map(|v| v != 0)
            .unwrap_or(false);
        let llev = self
            .link
            .query(":CAL:PROT:LLEV:SWIT?", t)?
            .trim()
            .parse::<i32>()
            .map(|v| v != 0)
            .unwrap_or(false);
        let cal_date = self
            .link
            .query(":CAL:PROT:DATE?", t)
            .unwrap_or_default()
            .trim()
            .to_string();
        let cal_due_date = self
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

        self.live_state.cal_unlocked = Some(comp);
        self.live_state.low_level_cal_unlocked = Some(llev);

        Ok(Keithley2002CalStatus {
            comprehensive_unlocked: comp,
            low_level_unlocked: llev,
            cal_date,
            cal_due_date,
            cal_count,
        })
    }

    /// Downloads the non-volatile calibration constants table (`:CAL:PROT:DATA?`) for
    /// pre-calibration backup. Read-only and works even when calibration is locked.
    pub fn read_cal_data(&mut self) -> Result<String, Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(15));
        let raw = self.link.query(":CAL:PROT:DATA?", t)?;
        Ok(raw.trim().to_string())
    }

    /// Runs the unprotected AC self-calibration routine (`:CAL:UNPR:ACC`; ~6 min on hardware).
    /// Does not require the front-panel CAL switch to be unlocked.
    pub fn run_ac_self_cal(
        &mut self,
        cancel: &AtomicBool,
    ) -> Result<Vec<(i32, String)>, Keithley2002Error> {
        if cancel.load(Ordering::Relaxed) {
            return Err(Keithley2002Error::Cancelled);
        }
        let is_sim = self.is_simulated_endpoint();
        let t = if is_sim {
            Duration::from_secs(5)
        } else {
            Duration::from_secs(KEITHLEY2002_CAL_AC_SELF_TIMEOUT_SECS)
        };
        self.link.write("*CLS", Duration::from_secs(4))?;
        self.link.write(":CAL:UNPR:ACC", t)?;
        let _ = self.link.query("*OPC?", t)?;
        self.drain_errors()
    }

    /// Locks out comprehensive calibration over the bus (`:CAL:PROT:LOCK`).
    pub fn lock_calibration(&mut self) -> Result<(), Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(5));
        self.link.write(":CAL:PROT:LOCK", t)?;
        self.live_state.cal_unlocked = Some(false);
        Ok(())
    }
}
