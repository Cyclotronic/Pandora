//! Siglent SDM3065X measurement configuration, triggered reading acquisition,
//! error-queue draining, self-test, and front-panel display control.

use super::{
    build_autozero_cmd, build_configure_cmd, build_dcv_impedance_cmd, build_display_cmd,
    build_nplc_cmd, build_trigger_source_cmd, covering_sdm3065x_range, parse_error_reply,
    parse_idn_reply, parse_reading_reply, snap_sdm3065x_nplc, validate_input_limits,
    SiglentSdm3065xAutozero, SiglentSdm3065xDriver, SiglentSdm3065xError, SiglentSdm3065xFunction,
    SiglentSdm3065xLiveState, SiglentSdm3065xTriggerSource,
};
use crate::HardwareStateCertainty;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Complete measurement configuration applied by [`SiglentSdm3065xDriver::configure_measurement`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiglentSdm3065xMeasureConfig {
    pub function: SiglentSdm3065xFunction,
    /// `Some(range)` locks the covering fixed range; `None` enables autorange.
    pub range: Option<f64>,
    /// Integration period in Power Line Cycles (snapped to `0.005|0.05|0.5|1|10|100`).
    pub nplc: f64,
    pub autozero: SiglentSdm3065xAutozero,
    /// Enables `>10 GΩ` input impedance on 200 mV and 2 V DCV ranges.
    pub high_z_10g: bool,
}

impl Default for SiglentSdm3065xMeasureConfig {
    fn default() -> Self {
        Self {
            function: SiglentSdm3065xFunction::DcVolts,
            range: Some(20.0),
            nplc: 10.0,
            autozero: SiglentSdm3065xAutozero::On,
            high_z_10g: false,
        }
    }
}

/// One validated reading returned by the Siglent SDM3065X.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiglentSdm3065xReading {
    pub value: f64,
    pub function: SiglentSdm3065xFunction,
    pub range: f64,
    pub unit: String,
    pub timestamp_utc: DateTime<Utc>,
}

/// Outcome of `*TST?` on the Siglent SDM3065X.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiglentSdm3065xSelfTestResult {
    pub passed: bool,
    pub code: i32,
    pub raw_reply: String,
    pub errors: Vec<(i32, String)>,
}

impl SiglentSdm3065xDriver {
    /// Identifies the connected instrument via `*IDN?`, clears stale status, and updates live state.
    pub fn identify(&mut self) -> Result<SiglentSdm3065xLiveState, SiglentSdm3065xError> {
        let idn_raw = self.query_line("*IDN?")?;
        let identity = parse_idn_reply(&idn_raw)?;
        let _ = self.write_cmd("*CLS");
        self.live_state.identity = identity;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(self.live_state.clone())
    }

    /// Queries and drains up to 16 entries from the SCPI error queue (`SYST:ERR?`).
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, SiglentSdm3065xError> {
        let mut errors = Vec::new();
        for _ in 0..16 {
            let reply = self.query_line("SYST:ERR?")?;
            let (code, msg) = parse_error_reply(&reply)?;
            if code == 0 {
                break;
            }
            errors.push((code, msg));
        }
        self.live_state.last_error = errors.last().cloned();
        Ok(errors)
    }

    /// Runs the built-in self-test (`*TST?`) with `*CLS` pre-clear and an extended 60s timeout.
    pub fn run_self_test(&mut self) -> Result<SiglentSdm3065xSelfTestResult, SiglentSdm3065xError> {
        let _ = self.write_cmd("*CLS");
        let _ = self.drain_errors();
        let raw = self.query_line_with_timeout("*TST?", Duration::from_secs(60))?;
        let code = raw.trim().parse::<i32>().unwrap_or(-1);
        let errors = self.drain_errors().unwrap_or_default();
        Ok(SiglentSdm3065xSelfTestResult {
            passed: code == 0 && errors.is_empty(),
            code,
            raw_reply: raw,
            errors,
        })
    }

    /// Queries SCPI calibration security status (`CAL:SEC:STAT?`).
    pub fn query_cal_secured(&mut self) -> Result<bool, SiglentSdm3065xError> {
        let raw = self.query_line("CAL:SEC:STAT?")?;
        let up = raw.trim().to_ascii_uppercase();
        Ok(up == "1" || up == "ON")
    }

    /// Unsecures calibration NVM (`CAL:SEC:STAT OFF,<code>`).
    pub fn unsecure_cal(&mut self, code: &str) -> Result<(), SiglentSdm3065xError> {
        let c = code.trim();
        let cmd = if c.is_empty() {
            "CAL:SEC:STAT OFF,SDM3065X".to_string()
        } else {
            format!("CAL:SEC:STAT OFF,{c}")
        };
        self.write_cmd(&cmd)
    }

    /// Re-secures calibration NVM (`CAL:SEC:STAT ON,<code>`).
    pub fn secure_cal(&mut self, code: &str) -> Result<(), SiglentSdm3065xError> {
        let c = code.trim();
        let cmd = if c.is_empty() {
            "CAL:SEC:STAT ON,SDM3065X".to_string()
        } else {
            format!("CAL:SEC:STAT ON,{c}")
        };
        self.write_cmd(&cmd)
    }

    /// Writes the stored calibration audit string (`CAL:STR "<note>"`).
    pub fn set_cal_string(&mut self, note: &str) -> Result<(), SiglentSdm3065xError> {
        let clean: String = note
            .chars()
            .filter(|&c| c != '"' && c != '\n' && c != '\r')
            .take(40)
            .collect();
        self.write_cmd(&format!("CAL:STR \"{clean}\""))
    }

    /// Sets the certified reference value (`CAL:VAL <value>`) and executes calibration (`CAL?`).
    pub fn execute_cal_value(&mut self, value: f64) -> Result<i32, SiglentSdm3065xError> {
        self.write_cmd(&format!("CAL:VAL {value:.9E}"))?;
        let raw = self.query_line_with_timeout("CAL?", Duration::from_secs(60))?;
        Ok(raw.trim().parse::<i32>().unwrap_or(-1))
    }

    /// Configures function, fixed/auto range, NPLC, auto-zero, DCV input impedance, and immediate trigger.
    pub fn configure_measurement(
        &mut self,
        cfg: &SiglentSdm3065xMeasureConfig,
    ) -> Result<(), SiglentSdm3065xError> {
        let resolved_range = match cfg.range {
            Some(r) if cfg.function.supports_manual_range() => {
                validate_input_limits(cfg.function, r)?;
                Some(covering_sdm3065x_range(cfg.function, r))
            }
            _ => None,
        };

        self.write_cmd("ABOR")?;
        self.write_cmd(&build_configure_cmd(cfg.function, resolved_range))?;

        let snapped_nplc = snap_sdm3065x_nplc(cfg.nplc);
        if let Some(nplc_cmd) = build_nplc_cmd(cfg.function, snapped_nplc) {
            self.write_cmd(&nplc_cmd)?;
        }

        if cfg.function.supports_autozero() {
            self.write_cmd(&build_autozero_cmd(cfg.autozero))?;
        }

        if cfg.function == SiglentSdm3065xFunction::DcVolts {
            let allow_10g = match resolved_range {
                None => true,
                Some(r) => r <= 2.0 + 1e-6,
            };
            self.write_cmd(build_dcv_impedance_cmd(cfg.high_z_10g && allow_10g))?;
        }

        self.write_cmd(&build_trigger_source_cmd(
            SiglentSdm3065xTriggerSource::Immediate,
        ))?;
        self.write_cmd("SAMP:COUN 1")?;

        self.live_state.active_function = cfg.function;
        self.live_state.autorange = resolved_range.is_none();
        if let Some(r) = resolved_range {
            self.live_state.meter_range = r;
        }
        self.live_state.nplc = snapped_nplc;
        self.live_state.autozero = cfg.autozero;
        self.live_state.high_z_10g = cfg.high_z_10g;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Triggers and reads one measurement via `READ?`.
    pub fn read_single(&mut self) -> Result<SiglentSdm3065xReading, SiglentSdm3065xError> {
        let timeout = self
            .io_timeout
            .max(Duration::from_secs_f64((self.live_state.nplc * 0.05) + 5.0));
        let raw = self.query_line_with_timeout("READ?", timeout)?;
        let value = parse_reading_reply(&raw)?;
        let now = Utc::now();
        self.live_state.latest_reading = Some(value);
        self.live_state.updated_at = now;
        Ok(SiglentSdm3065xReading {
            value,
            function: self.live_state.active_function,
            range: self.live_state.meter_range,
            unit: self.live_state.active_function.unit_label().to_string(),
            timestamp_utc: now,
        })
    }

    /// Acquires `count` readings sequentially, invoking `on_sample` for each sample
    /// and checking `cancel_flag` before each trigger.
    pub fn read_burst_streaming<F>(
        &mut self,
        count: usize,
        cancel_flag: Option<&AtomicBool>,
        mut on_sample: F,
    ) -> Result<Vec<f64>, SiglentSdm3065xError>
    where
        F: FnMut(usize, f64),
    {
        let mut out = Vec::with_capacity(count);
        for idx in 0..count {
            if cancel_flag.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                let _ = self.write_cmd("ABOR");
                return Err(SiglentSdm3065xError::Cancelled);
            }
            let reading = self.read_single()?;
            on_sample(idx, reading.value);
            out.push(reading.value);
        }
        Ok(out)
    }

    /// Turns the front-panel LCD display on or off (`DISP ON|OFF`).
    pub fn set_display_enabled(&mut self, enabled: bool) -> Result<(), SiglentSdm3065xError> {
        self.write_cmd(build_display_cmd(enabled))?;
        self.live_state.display_enabled = enabled;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Acquires and enables Siglent SDM3065X per-function hardware NULL subtraction
    /// (Programming Guide §§6.2–6.7): disables prior NULL (`<func>:NULL:STAT OFF`), acquires
    /// one raw zero reading (`READ?`), programs `<func>:NULL:VAL <offset>` and
    /// `<func>:NULL:STAT ON`, and returns the verified `<func>:NULL:VAL?` offset.
    pub fn enable_zero_null(&mut self) -> Result<f64, SiglentSdm3065xError> {
        let func = self.live_state.active_function;
        if !func.supports_null() {
            return Err(SiglentSdm3065xError::InvalidParameter(format!(
                "Siglent SDM3065X hardware NULL is not supported for {}",
                func.unit_label()
            )));
        }
        let prefix = func.scpi_conf_token();
        self.write_cmd(&format!("{prefix}:NULL:STAT OFF"))?;
        let raw_rdg = self.read_single()?;
        self.write_cmd(&format!("{prefix}:NULL:VAL {:.9E}", raw_rdg.value))?;
        self.write_cmd(&format!("{prefix}:NULL:STAT ON"))?;
        let stored_raw = self.query_line_with_timeout(
            &format!("{prefix}:NULL:VAL?"),
            self.io_timeout.max(Duration::from_secs(5)),
        )?;
        let stored = parse_reading_reply(&stored_raw)?;
        self.live_state.updated_at = Utc::now();
        Ok(stored)
    }

    /// Disables Siglent SDM3065X per-function hardware NULL subtraction
    /// (`<func>:NULL:STAT OFF`, Programming Guide §§6.2–6.7).
    pub fn disable_zero_null(&mut self) -> Result<(), SiglentSdm3065xError> {
        let func = self.live_state.active_function;
        if !func.supports_null() {
            return Ok(());
        }
        let prefix = func.scpi_conf_token();
        self.write_cmd(&format!("{prefix}:NULL:STAT OFF"))?;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Aborts any active measurement and clears status registers.
    pub fn abort_and_clear(&mut self) -> Result<(), SiglentSdm3065xError> {
        self.write_cmd("ABOR")?;
        self.write_cmd("*CLS")?;
        Ok(())
    }

    /// Restores the front-panel display and returns the multimeter to local control (`SYST:LOC`).
    pub fn release_to_local(&mut self) -> Result<(), SiglentSdm3065xError> {
        let _ = self.write_cmd("DISP ON");
        self.live_state.display_enabled = true;
        let _ = self.write_cmd("SYST:LOC");
        self.live_state.state_certainty = HardwareStateCertainty::LocalControlUnknown;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }
}
