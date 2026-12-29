use crate::{Meter3458ALiveState, MeterOcompMode};
use chrono::Utc;
use pandora_transport::{GpibSession, TransportError};
use std::time::Duration;
use thiserror::Error;

mod cal_constants;
mod capabilities;
mod commands;
mod operations;
mod protocol;
mod service;
#[cfg(test)]
mod tests;

pub use cal_constants::*;
pub use capabilities::*;
pub use commands::*;
pub use operations::*;
pub use protocol::*;
pub use service::*;

/// Offline reference text for this family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "HP / Agilent / Keysight 3458A",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum MeterError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected HP/Agilent/Keysight 3458A)")]
    UnexpectedIdentity(String),
    #[error("3458A HPL error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("3458A input overload (±1.0E+38) persisted across retries")]
    Overload,
    #[error("Range {0} A exceeds HP 3458A 1.05 A direct input limit (use external shunt)")]
    CurrentExceedsDirectLimit(f64),
    #[error("HP 3458A input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("HP 3458A mode/range readback mismatch: expected {expected}, got `{actual}`")]
    ConfigurationMismatch { expected: String, actual: String },
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

pub struct Hp3458ADriver {
    session: Box<dyn GpibSession>,
    live_state: Meter3458ALiveState,
    bus_prepared: bool,
    io_timeout: Duration,
    ocomp_mode: MeterOcompMode,
    ocomp_delay_secs: f64,
    ocomp_active_now: bool,
    ac_aperture_secs: f64,
    acal_security_code: Option<String>,
}

impl Hp3458ADriver {
    pub fn mark_state_unknown(&mut self, err: impl Into<String>) {
        self.live_state.state_certainty =
            crate::HardwareStateCertainty::Unknown { reason: err.into() };
        self.live_state.latest_reading = None;
    }

    pub fn reset_safe_after_fault(&mut self) -> Result<(), MeterError> {
        let t = self.io_timeout.max(Duration::from_secs(15));
        let _ = self.session.write(
            "INBUF OFF; END ALWAYS; DISP ON; TARM HOLD; TRIG HOLD; OCOMP OFF; DELAY -1; DCV 1000",
            t,
        );
        for _ in 0..32 {
            let Ok(msg) = self.session.query("ERRSTR?", t) else {
                break;
            };
            let cleaned = msg.trim().strip_prefix("ERRSTR ").unwrap_or(msg.trim());
            if cleaned.starts_with("0,") || cleaned == "0" {
                break;
            }
        }
        self.ocomp_active_now = false;
        self.live_state.active_function = "DCV".to_string();
        self.live_state.meter_range = 1000.0;
        self.live_state.ocomp_on = false;
        self.live_state.delay_secs = None;
        self.live_state.latest_reading = None;
        self.live_state.display_state = Some(crate::Hp3458ADisplayState::On);
        self.live_state.state_certainty = crate::HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session,
            live_state: Meter3458ALiveState {
                updated_at: Utc::now(),
                acv_mode: "SETACV SYNC".to_string(),
                lfilter_on: false,
                acband_hz: None,
                ocomp_on: false,
                delay_secs: None,
                state_certainty: crate::HardwareStateCertainty::Unknown {
                    reason: "Init".to_string(),
                },
                display_state: None,
                id_string: String::new(),
                active_function: "DCV".to_string(),
                meter_range: 10.0,
                nplc: 10.0,
                aperture_secs: None,
                target_reads: 0,
                current_read_index: 0,
                latest_reading: None,
                rolling_mean: None,
                rolling_stdev: None,
                spread_ppm: None,
                rolling_median: None,
                rolling_min: None,
                rolling_max: None,
                measured_sample_ms: None,
                internal_temp_c: None,
                last_acal_temp_c: None,
            },
            bus_prepared: false,
            io_timeout: Duration::from_secs(10),
            ocomp_mode: MeterOcompMode::On,
            ocomp_delay_secs: 0.2,
            ocomp_active_now: false,
            ac_aperture_secs: 0.01,
            acal_security_code: None,
        }
    }

    /// Configures an optional security code sent with `ACAL <type>,<code>` when the 3458A's
    /// autocal security is enabled (`03458-90014` `ACAL` / `SECURE`).
    pub fn set_acal_security_code(&mut self, code: Option<String>) {
        self.acal_security_code = code.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    }

    pub fn acal_security_code(&self) -> Option<&str> {
        self.acal_security_code.as_deref()
    }

    /// Configures the HP 3458A ACV/ACI aperture integration time in seconds (`5e-7 ..= 1.0` s,
    /// per HP 3458A User's Guide `03458-90014` `APER` command).
    pub fn set_ac_aperture_secs(&mut self, aper_secs: f64) {
        let clamped = if aper_secs.is_finite() {
            aper_secs.clamp(5.0e-7, 1.0)
        } else {
            0.01
        };
        self.ac_aperture_secs = clamped;
    }

    pub fn ac_aperture_secs(&self) -> f64 {
        self.ac_aperture_secs
    }

    pub fn set_ocomp_policy(&mut self, mode: MeterOcompMode, delay_secs: f64) {
        self.ocomp_mode = mode;
        self.ocomp_delay_secs = if delay_secs.is_finite() {
            delay_secs.clamp(0.0, 10.0)
        } else {
            0.2
        };
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(2));
        self.session.set_io_timeout(self.io_timeout);
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(2));
        self.session.set_io_timeout(self.io_timeout);
    }

    pub fn live_state(&self) -> &Meter3458ALiveState {
        &self.live_state
    }

    pub fn set_last_acal_temp_c(&mut self, temp_c: f64) {
        self.live_state.last_acal_temp_c = Some(temp_c);
    }

    pub fn session(&self) -> &dyn GpibSession {
        &*self.session
    }

    pub fn session_mut(&mut self) -> &mut (dyn GpibSession + 'static) {
        &mut *self.session
    }

    /// Leaves the HP 3458A with its VFD restored (`DISP ON`) and free-running (`TARM AUTO`) for
    /// normal front-panel observation when a session finishes cleanly; skipped if the link is
    /// desynchronized or unresponsive.
    pub fn release_to_free_run(&mut self) {
        if !self.session.is_desync_suspected() {
            let t = self.io_timeout.max(Duration::from_secs(15));
            if self.session.write("DISP ON", t).is_ok() {
                self.live_state.display_state = Some(crate::Hp3458ADisplayState::On);
                self.live_state.updated_at = Utc::now();
            }
            let _ = self.session.write("TARM AUTO", t);
        }
        self.bus_prepared = false;
    }

    /// Leaves the HP 3458A free-running (`TARM AUTO`) between unattended monitoring cycles without
    /// altering its front-panel VFD blanking state (`DISP OFF,' '`).
    pub fn release_to_free_run_keeping_display(&mut self) {
        if !self.session.is_desync_suspected() {
            let _ = self
                .session
                .write("TARM AUTO", self.io_timeout.max(Duration::from_secs(15)));
        }
        self.bus_prepared = false;
    }

    /// Restores free-running front-panel trigger arm (`TARM AUTO`) and issues IEEE-488 Go-To-Local
    /// (`GTL`) so the 3458A exits `REM` and unlocks local keypad control.
    pub fn disconnect_local(&mut self) -> Result<(), MeterError> {
        self.release_to_free_run();
        self.session.go_local()?;
        Ok(())
    }

    /// Hard Reset All sequence for HP / Agilent / Keysight 3458A (HPL, non-SCPI):
    /// `clear()` -> `RESET` (never `*RST`).
    pub fn emergency_reset_all(&mut self) -> Result<(), MeterError> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<MeterError> = None;
        if let Err(e) = self.session.clear() {
            first_err = Some(MeterError::Transport(e));
        }
        if let Err(e) = self.session.write("RESET", t) {
            if first_err.is_none() {
                first_err = Some(MeterError::Transport(e));
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }
}
