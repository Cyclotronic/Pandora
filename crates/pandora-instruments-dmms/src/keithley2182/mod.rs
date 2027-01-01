//! Standalone IEEE-488.2 / SCPI driver, published accuracy specifications,
//! zero-point nulling, thermal EMF reversal support, and BIPM/GUM-compliant
//! adjustment procedures for the Keithley Model 2182 and Model 2182A
//! 7½-Digit Dual-Channel Nanovoltmeters.
//!
//! Key protocol and hardware invariants enforced by this module:
//! - Channel 1 (`CH1`): DCV `10 mV`, `100 mV`, `1 V`, `10 V`, `100 V` (`±120 V` peak ceiling;
//!   `> 10 GΩ` input resistance on `10 mV..10 V`, `10 MΩ` on `100 V`).
//! - Channel 2 (`CH2`): DCV `100 mV`, `1 V`, `10 V` (`±12 V` peak ceiling); `10 mV` and
//!   `100 V` are explicitly rejected on Channel 2.
//! - Model 2182A variant detection (`*IDN?` containing `2182A`) unlocks 2182A-specific
//!   lower noise floor (`15 nV p-p` vs `35 nV p-p` on `10 mV` at 5 PLC), tighter 100 mV
//!   accuracy specs, and Delta mode (`:SENS:VOLT:CHAN1:MEAS:DELT`).
//! - Overflow sentinel `±9.9E37` is detected and surfaced as `Keithley2182Error::Overload`.
//! - BIPM / GUM terminology: "Calibration" = verification/measurement; "Adjustment" =
//!   modifying internal constants (gated behind `WriteGateMode::CalibrationUnlocked`).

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

/// Offline reference text for the Keithley Model 2182 / 2182A Nanovoltmeters.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Keithley 2182 / 2182A Nanovoltmeter",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Keithley2182Error {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Keithley 2182/2182A parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Keithley Model 2182 or 2182A)")]
    UnexpectedIdentity(String),
    #[error("Keithley 2182/2182A SCPI error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Keithley 2182/2182A input overload (±9.9E37)")]
    Overload,
    #[error("Keithley 2182/2182A input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Invalid Keithley 2182/2182A parameter: {0}")]
    InvalidParameter(String),
    #[error("Feature `{0}` requires Keithley Model 2182A (detected Model 2182)")]
    Requires2182A(String),
    #[error(
        "Keithley 2182/2182A adjustment is locked (enable CAL switch / unlock via :CAL:PROT:CODE)"
    )]
    AdjustmentLocked,
    #[error("Keithley 2182/2182A adjustment step failed: {0}")]
    AdjustmentFailed(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Keithley Model 2182 or Model 2182A Nanovoltmeter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley2182LiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Keithley2182Identity,
    pub active_function: Keithley2182Function,
    pub active_channel: Keithley2182Channel,
    pub meter_range: f64,
    pub autorange: bool,
    pub nplc: f64,
    pub resolution_digits: u8,
    pub autozero_enabled: bool,
    pub front_autozero_enabled: bool,
    pub line_sync_enabled: bool,
    pub analog_filter_enabled: bool,
    pub digital_filter_enabled: bool,
    pub digital_filter_count: u8,
    pub digital_filter_mode: Keithley2182FilterMode,
    pub rel_enabled: bool,
    pub rel_offset_si: f64,
    pub latest_reading: Option<f64>,
    pub adjustment_unlocked: Option<bool>,
    pub adjustment_count: Option<u32>,
    pub adjustment_date: Option<String>,
    pub adjustment_due_date: Option<String>,
    pub last_error: Option<(i32, String)>,
}

impl Keithley2182LiveState {
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Keithley2182Identity::default(),
            active_function: Keithley2182Function::DcVoltsCh1,
            active_channel: Keithley2182Channel::Ch1,
            meter_range: 100.0,
            autorange: false,
            nplc: 5.0,
            resolution_digits: 8,
            autozero_enabled: true,
            front_autozero_enabled: true,
            line_sync_enabled: true,
            analog_filter_enabled: false,
            digital_filter_enabled: false,
            digital_filter_count: 10,
            digital_filter_mode: Keithley2182FilterMode::Moving,
            rel_enabled: false,
            rel_offset_si: 0.0,
            latest_reading: None,
            adjustment_unlocked: None,
            adjustment_count: None,
            adjustment_date: None,
            adjustment_due_date: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 / SCPI driver for the Keithley Model 2182 / 2182A Nanovoltmeters.
pub struct Keithley2182Driver {
    link: Box<dyn GpibSession>,
    live_state: Keithley2182LiveState,
    io_timeout: Duration,
}

impl Keithley2182Driver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Keithley2182LiveState::unknown("Driver initialized; not yet queried"),
            io_timeout: Duration::from_secs(10),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_millis(250));
        self
    }

    pub fn live_state(&self) -> &Keithley2182LiveState {
        &self.live_state
    }

    pub fn link_mut(&mut self) -> &mut dyn GpibSession {
        self.link.as_mut()
    }

    pub(crate) fn write_cmd(&mut self, cmd: &str) -> Result<(), Keithley2182Error> {
        self.link.write(cmd, self.io_timeout)?;
        Ok(())
    }

    pub(crate) fn query_str(&mut self, cmd: &str) -> Result<String, Keithley2182Error> {
        Ok(self.link.query(cmd, self.io_timeout)?)
    }
}
