//! Standalone IEEE-488.2 / SCPI-1991.0 driver, capabilities, and options library
//! for the Keithley Model 2002 8½-Digit High Performance Multimeter.
//!
//! Strictly implements verified command syntax, range tables, option parsing, and safety
//! boundaries from the official Keithley Model 2002 documentation set:
//! - Model 2002 Multimeter User's Manual (`2002-900-01`)
//! - Model 2002 Multimeter Calibration Manual (`2002-905-01`)
//! - Model 2002 Multimeter Specifications (`SPEC-2002` Rev. I)
//! - Model 2002 Multimeter Repair Manual (`2002-902-01B`)
//!
//! Key protocol invariants enforced by this module:
//! - `*IDN?` returns `KEITHLEY INSTRUMENTS INC., MODEL 2002, <serial>, <main_fw>/<disp_fw>`
//! - `*OPT?` returns `<memory_opt>, <scanner_opt>` (e.g. `0, 0`, `MEM1, 0`, `MEM2, 2001-SCAN`)
//! - `:SYSTem:AZERo:STATe` / `:TYPE` requires idle trigger state (`:INIT:CONT OFF; :ABOR`)
//! - Overflow readings report `+9.9E37` (detected and surfaced as `Keithley2002Error::Overload`)
//! - Input ceilings: `±1100 V` peak DCV, `750 V rms` ACV, `2.0 A` fused DCI/ACI

use crate::{HardwareStateCertainty, TransportError};
use chrono::{DateTime, Utc};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

mod capabilities;
mod operations;
mod protocol;
mod service;
mod specs;
#[cfg(test)]
mod tests;

pub use capabilities::*;
pub use operations::*;
pub use protocol::*;
pub use service::*;
pub use specs::*;

/// Offline reference text for the Keithley Model 2002 family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Keithley 2002",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Keithley2002Error {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Keithley 2002 parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Keithley Model 2002)")]
    UnexpectedIdentity(String),
    #[error("Keithley 2002 SCPI error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Keithley 2002 input overload (+9.9E37)")]
    Overload,
    #[error("Keithley 2002 input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Keithley 2002 hardware option required: {0}")]
    OptionRequired(String),
    #[error("Invalid Keithley 2002 parameter: {0}")]
    InvalidParameter(String),
    #[error(
        "Keithley 2002 calibration is locked (press recessed front-panel CAL switch to unlock)"
    )]
    CalibrationLocked,
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Keithley Model 2002 DMM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2002LiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Keithley2002Identity,
    pub options: Keithley2002Options,
    /// `Some(true)` = Front panel inputs (`:SYST:FRSW?` == 1), `Some(false)` = Rear inputs (`0`).
    pub front_inputs: Option<bool>,
    pub line_freq_hz: Option<f64>,
    pub active_function: Keithley2002Function,
    pub meter_range: f64,
    pub autorange: bool,
    pub nplc: f64,
    pub digits: u8,
    pub autozero_enabled: bool,
    pub autozero_type: Keithley2002AutozeroType,
    pub line_sync: bool,
    pub ocomp_on: bool,
    pub filter_enabled: bool,
    pub filter_type: Keithley2002FilterType,
    pub filter_count: u16,
    pub display_enabled: bool,
    pub latest_reading: Option<f64>,
    pub cal_unlocked: Option<bool>,
    pub low_level_cal_unlocked: Option<bool>,
    pub last_error: Option<(i32, String)>,
}

impl Keithley2002LiveState {
    /// Constructs an unverified `Keithley2002LiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Keithley2002Identity::default(),
            options: Keithley2002Options::default(),
            front_inputs: None,
            line_freq_hz: None,
            active_function: Keithley2002Function::DcVolts,
            meter_range: 1000.0,
            autorange: false,
            nplc: 1.0,
            digits: 8,
            autozero_enabled: true,
            autozero_type: Keithley2002AutozeroType::Normal,
            line_sync: false,
            ocomp_on: false,
            filter_enabled: false,
            filter_type: Keithley2002FilterType::Repeat,
            filter_count: 10,
            display_enabled: true,
            latest_reading: None,
            cal_unlocked: None,
            low_level_cal_unlocked: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 / SCPI driver for the Keithley Model 2002 DMM.
pub struct Keithley2002Driver {
    link: Box<dyn GpibSession>,
    live_state: Keithley2002LiveState,
    io_timeout: Duration,
}

impl Keithley2002Driver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Keithley2002LiveState::unknown("Init"),
            io_timeout: Duration::from_secs(10),
        }
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_secs(2));
        self
    }

    pub fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_secs(2));
    }

    pub fn live_state(&self) -> &Keithley2002LiveState {
        &self.live_state
    }

    pub fn session(&self) -> &dyn GpibSession {
        &*self.link
    }

    pub fn session_mut(&mut self) -> &mut (dyn GpibSession + 'static) {
        &mut *self.link
    }

    pub(crate) fn is_simulated_endpoint(&self) -> bool {
        matches!(
            self.link.endpoint(),
            pandora_transport::EndpointConfig::Simulated { .. }
        )
    }

    pub fn mark_state_unknown(&mut self, reason: impl Into<String>) {
        self.live_state.state_certainty = HardwareStateCertainty::Unknown {
            reason: reason.into(),
        };
        self.live_state.latest_reading = None;
        self.live_state.updated_at = Utc::now();
    }

    /// Parks the Keithley 2002 onto its fixed `1000 V` DCV range with continuous initiation
    /// disabled (`:INIT:CONT OFF; :ABOR`) and display enabled to protect the front end between
    /// automated sequences or after a fault.
    pub fn park_safe_1000v(&mut self) -> Result<(), Keithley2002Error> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write(
            ":INIT:CONT OFF; :ABOR; :DISP:ENAB ON; :SENS:FUNC 'VOLT:DC'; :SENS:VOLT:DC:RANG:AUTO OFF; :SENS:VOLT:DC:RANG 1000",
            t,
        )?;
        self.live_state.active_function = Keithley2002Function::DcVolts;
        self.live_state.meter_range = 1000.0;
        self.live_state.autorange = false;
        self.live_state.ocomp_on = false;
        self.live_state.display_enabled = true;
        self.live_state.latest_reading = None;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Recovers the instrument after a bus or measurement fault: issues device clear,
    /// parks safely on `1000 V` DCV, and drains the 10-entry SCPI error queue.
    pub fn reset_safe_after_fault(&mut self) -> Result<(), Keithley2002Error> {
        let _ = self.link.clear();
        if !self.is_simulated_endpoint() {
            std::thread::sleep(Duration::from_millis(30));
        }
        self.park_safe_1000v()?;
        let _ = self.drain_errors();
        Ok(())
    }

    /// Hard Reset All sequence for Keithley 2002 (IEEE-488.2 / SCPI):
    /// `clear()` -> `*RST` -> `*CLS` -> park safely on `1000 V` DCV.
    pub fn emergency_reset_all(&mut self) -> Result<(), Keithley2002Error> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<Keithley2002Error> = None;
        if let Err(e) = self.link.clear() {
            first_err = Some(Keithley2002Error::Transport(e));
        }
        if let Err(e) = self.link.write("*RST", t) {
            if first_err.is_none() {
                first_err = Some(Keithley2002Error::Transport(e));
            }
        }
        if let Err(e) = self.link.write("*CLS", t) {
            if first_err.is_none() {
                first_err = Some(Keithley2002Error::Transport(e));
            }
        }
        if let Err(e) = self.park_safe_1000v() {
            if first_err.is_none() {
                first_err = Some(e);
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Restores the front-panel VFD display (`:DISP:ENAB ON`) and free-running continuous
    /// triggering (`:INIT:CONT ON`) when a remote session finishes cleanly.
    pub fn release_to_free_run(&mut self) {
        if !self.link.is_desync_suspected() {
            let t = self.io_timeout.max(Duration::from_secs(5));
            if self.link.write(":DISP:ENAB ON; :INIT:CONT ON", t).is_ok() {
                self.live_state.display_enabled = true;
                self.live_state.updated_at = Utc::now();
            }
        }
    }

    /// Restores free-running front-panel display/triggering and issues IEEE-488 Go-To-Local (`GTL`).
    pub fn disconnect_local(&mut self) -> Result<(), Keithley2002Error> {
        self.release_to_free_run();
        self.link.go_local()?;
        self.live_state.state_certainty = HardwareStateCertainty::LocalControlUnknown;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }
}
