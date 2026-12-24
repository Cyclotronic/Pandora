//! Standalone IEEE-488.2 / SCPI-1991.0 driver, specifications, and Keithley 1801
//! Nanovolt Preamp support for the Keithley Model 2001 7½-Digit High Performance Multimeter.
//!
//! Key protocol and hardware invariants enforced by this module:
//! - `*IDN?` returns `KEITHLEY INSTRUMENTS INC., MODEL 2001, <serial>, <main_fw>/<disp_fw>`
//! - Keithley Model 1801 Nanovolt Preamp functionality and adjustment commands are strictly
//!   gated on B-series main firmware (`main_fw` starting with `'B'`); A-series firmware
//!   meters (`A08`, `A10`, etc.) do not support the 1801 preamp and are explicitly rejected.
//! - `:SYSTem:AZERo:STATe` / `:TYPE` requires idle trigger state (`:INIT:CONT OFF; :ABOR`)
//! - Overflow readings report `+9.9E37` (detected and surfaced as `Keithley2001Error::Overload`)
//! - Input ceilings: `±1100 V` peak DCV, `750 V rms` ACV, `2.0 A` fused DCI/ACI
//!   (`±2.1 mV` DCV / `500 µV` ACV when Model 1801 preamp is active).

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

/// Offline reference text for the Keithley Model 2001 (+ Model 1801 Preamp) family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Keithley 2001 (+ 1801 Preamp)",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Keithley2001Error {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Keithley 2001 parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Keithley Model 2001)")]
    UnexpectedIdentity(String),
    #[error("Keithley 2001 SCPI error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Keithley 2001 input overload (+9.9E37)")]
    Overload,
    #[error("Keithley 2001 input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error(
        "Keithley 1801 Nanovolt Preamp requires Keithley 2001 B-series firmware (detected firmware: `{firmware}`)"
    )]
    PreampUnsupportedFirmware { firmware: String },
    #[error("Invalid Keithley 2001 parameter: {0}")]
    InvalidParameter(String),
    #[error(
        "Keithley 2001 adjustment is locked (press recessed front-panel CAL switch to unlock)"
    )]
    AdjustmentLocked,
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Keithley Model 2001 DMM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2001LiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Keithley2001Identity,
    pub options: Keithley2001Options,
    /// `true` iff main firmware begins with `'B'` (unlocking Model 1801 Nanovolt Preamp controls).
    pub preamp_1801_firmware_supported: bool,
    /// `true` when the Model 1801 Nanovolt Preamp path is actively enabled.
    pub preamp_1801_enabled: bool,
    pub preamp_1801_filter: Keithley1801FilterSpeed,
    /// `Some(true)` = Front panel inputs (`:SYST:FRSW?` == 1), `Some(false)` = Rear inputs (`0`).
    pub front_inputs: Option<bool>,
    pub line_freq_hz: Option<f64>,
    pub active_function: Keithley2001Function,
    pub meter_range: f64,
    pub autorange: bool,
    pub nplc: f64,
    pub digits: u8,
    pub autozero_enabled: bool,
    pub autozero_type: Keithley2001AutozeroType,
    pub line_sync: bool,
    pub ocomp_on: bool,
    pub filter_enabled: bool,
    pub filter_type: Keithley2001FilterType,
    pub filter_count: u16,
    pub display_enabled: bool,
    pub latest_reading: Option<f64>,
    pub cal_unlocked: Option<bool>,
    pub last_error: Option<(i32, String)>,
}

impl Keithley2001LiveState {
    /// Constructs an unverified `Keithley2001LiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Keithley2001Identity::default(),
            options: Keithley2001Options::default(),
            preamp_1801_firmware_supported: false,
            preamp_1801_enabled: false,
            preamp_1801_filter: Keithley1801FilterSpeed::Slow,
            front_inputs: None,
            line_freq_hz: None,
            active_function: Keithley2001Function::DcVolts,
            meter_range: 1000.0,
            autorange: false,
            nplc: 1.0,
            digits: 8,
            autozero_enabled: true,
            autozero_type: Keithley2001AutozeroType::Normal,
            line_sync: false,
            ocomp_on: false,
            filter_enabled: false,
            filter_type: Keithley2001FilterType::Repeat,
            filter_count: 10,
            display_enabled: true,
            latest_reading: None,
            cal_unlocked: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 / SCPI driver for the Keithley Model 2001 DMM.
pub struct Keithley2001Driver {
    link: Box<dyn GpibSession>,
    live_state: Keithley2001LiveState,
    io_timeout: Duration,
}

impl Keithley2001Driver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Keithley2001LiveState::unknown("Init"),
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

    pub fn live_state(&self) -> &Keithley2001LiveState {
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

    /// Parks the Keithley 2001 onto its fixed `1000 V` DCV range with continuous initiation
    /// disabled (`:INIT:CONT OFF; :ABOR`) and display enabled to protect the front end.
    pub fn park_safe_1000v(&mut self) -> Result<(), Keithley2001Error> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write(
            ":INIT:CONT OFF; :ABOR; :DISP:ENAB ON; :SENS:FUNC 'VOLT:DC'; :SENS:VOLT:DC:RANG:AUTO OFF; :SENS:VOLT:DC:RANG 1000",
            t,
        )?;
        self.live_state.active_function = Keithley2001Function::DcVolts;
        self.live_state.meter_range = 1000.0;
        self.live_state.autorange = false;
        self.live_state.ocomp_on = false;
        self.live_state.preamp_1801_enabled = false;
        self.live_state.display_enabled = true;
        self.live_state.latest_reading = None;
        self.live_state.state_certainty = HardwareStateCertainty::Verified;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Recovers the instrument after a bus or measurement fault.
    pub fn reset_safe_after_fault(&mut self) -> Result<(), Keithley2001Error> {
        let _ = self.link.clear();
        if !self.is_simulated_endpoint() {
            std::thread::sleep(Duration::from_millis(30));
        }
        self.park_safe_1000v()?;
        let _ = self.drain_errors();
        Ok(())
    }

    /// Restores the front-panel VFD display (`:DISP:ENAB ON`) and free-running triggering.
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
    pub fn disconnect_local(&mut self) -> Result<(), Keithley2001Error> {
        self.release_to_free_run();
        self.link.go_local()?;
        self.live_state.state_certainty = HardwareStateCertainty::LocalControlUnknown;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }
}
