//! Standalone IEEE-488.2 / SCPI-1994.0 driver, published accuracy specifications,
//! zero-point nulling, thermal EMF reversal support, and BIPM/GUM-compliant adjustment
//! procedures for the HP / Agilent / Keysight 34420A 7½-Digit NanoVolt / Micro-Ohm Meter.
//!
//! Key protocol and hardware invariants enforced by this module:
//! - Channel 1 (`FRON1`): DCV `1 mV` .. `100 V` (`±150 V` peak ceiling), plus 2W/4W Ohms,
//!   Low-Power 4W Ohms, and Voltage-Limited / Dry-Circuit 4W Ohms (`20/100/500 mV` clamp).
//! - Channel 2 (`FRON2`): DCV `10 mV` .. `10 V` (`±12 V` peak ceiling); `1 mV` and `100 V`
//!   are explicitly rejected on Channel 2.
//! - Overflow sentinel `±9.9E37` is detected and surfaced as `Hp34420aError::Overload`.
//! - BIPM / GUM terminology: "Calibration" = verification/measurement; "Adjustment" =
//!   modifying internal constants (gated behind `WriteGateMode::ArmedForSession` and
//!   `CAL:SEC:STAT OFF,<code>`).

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

/// Offline reference text for the HP / Agilent / Keysight 34420A NanoVolt / Micro-Ohm Meter.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "HP / Agilent 34420A Nanovoltmeter",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Hp34420aError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("HP 34420A parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected HP/Agilent/Keysight 34420A)")]
    UnexpectedIdentity(String),
    #[error("HP 34420A SCPI error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("HP 34420A input overload (±9.9E37)")]
    Overload,
    #[error("HP 34420A input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Invalid HP 34420A parameter: {0}")]
    InvalidParameter(String),
    #[error("HP 34420A adjustment is secured/locked (unlock via CAL:SEC:STAT OFF,<code>)")]
    AdjustmentLocked,
    #[error("HP 34420A adjustment step failed (CAL? returned {code}): {errors:?}")]
    AdjustmentFailed {
        code: i32,
        errors: Vec<(i32, String)>,
    },
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of an HP / Agilent / Keysight 34420A.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hp34420aLiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Hp34420aIdentity,
    pub active_function: Hp34420aFunction,
    pub active_channel: Hp34420aChannel,
    pub meter_range: f64,
    pub autorange: bool,
    pub nplc: f64,
    pub autozero_enabled: bool,
    pub filter_enabled: bool,
    pub filter_type: Hp34420aFilterType,
    pub digital_filter_response: Hp34420aDigitalFilterResponse,
    pub ocomp_on: bool,
    pub voltage_limit: Hp34420aVoltageLimit,
    pub null_enabled: bool,
    pub null_offset_si: f64,
    pub latest_reading: Option<f64>,
    pub adjustment_secured: Option<bool>,
    pub adjustment_count: Option<u32>,
    pub adjustment_string: Option<String>,
    pub last_error: Option<(i32, String)>,
}

impl Hp34420aLiveState {
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Hp34420aIdentity::default(),
            active_function: Hp34420aFunction::DcVoltsCh1,
            active_channel: Hp34420aChannel::Ch1,
            meter_range: 100.0,
            autorange: false,
            nplc: 10.0,
            autozero_enabled: true,
            filter_enabled: true,
            filter_type: Hp34420aFilterType::Both,
            digital_filter_response: Hp34420aDigitalFilterResponse::Medium,
            ocomp_on: false,
            voltage_limit: Hp34420aVoltageLimit::Mv20,
            null_enabled: false,
            null_offset_si: 0.0,
            latest_reading: None,
            adjustment_secured: None,
            adjustment_count: None,
            adjustment_string: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 / SCPI driver for the HP / Agilent / Keysight 34420A.
pub struct Hp34420aDriver {
    link: Box<dyn GpibSession>,
    live_state: Hp34420aLiveState,
    io_timeout: Duration,
}

impl Hp34420aDriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Hp34420aLiveState::unknown("Driver initialized; not yet queried"),
            io_timeout: Duration::from_secs(10),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_millis(250));
        self
    }

    pub fn live_state(&self) -> &Hp34420aLiveState {
        &self.live_state
    }

    pub fn link_mut(&mut self) -> &mut dyn GpibSession {
        self.link.as_mut()
    }

    pub(crate) fn write_cmd(&mut self, cmd: &str) -> Result<(), Hp34420aError> {
        self.link.write(cmd, self.io_timeout)?;
        Ok(())
    }

    pub(crate) fn query_str(&mut self, cmd: &str) -> Result<String, Hp34420aError> {
        Ok(self.link.query(cmd, self.io_timeout)?)
    }
}
