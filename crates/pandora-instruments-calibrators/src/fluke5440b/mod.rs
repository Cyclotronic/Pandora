//! Clean-room IEEE-488.1 driver, status parser, and published DCV specifications
//! for the Fluke 5440A / 5440B Direct Voltage Calibrator.
//!
//! Safety & protocol invariants:
//! - Uses IEEE-488.1 device-dependent messages (`SOUT`, `OPER`, `STBY`, `RESET`,
//!   `ISNS`/`ESNS`, `IGRD`/`EGRD`, `DIVY`/`DIVN`, `BSTO`, `GSTS`, `GERR`, `GOUT`,
//!   `GVRS`, `GDNG`, `GSPB`) and never sends SCPI `*IDN?` / `ID?` queries.
//! - Uses `STBY` followed by `SOUT 0` as the unconditional safe standby and `Drop` state.
//! - Formats `SOUT` using fixed-point decimal notation (up to 8 significant digits)
//!   rather than scientific notation to preserve full DAC resolution.
//! - Handles the 5440A/B >±22 V trip-to-standby safety interlock by issuing `OPER`
//!   after `SOUT <volts>` when operating above ±22 V (subject to Pandora's >42 V HV gate).
//! - Applies inter-command pacing on live hardware transports so the 127-byte IEEE-488
//!   input buffer and background state machine are never overrun.
//! - Strictly blocks `CALI`, `CALE`, `CSTD`, `CNUL`, `CSKP`, and self-test commands
//!   outside calibration-unlocked transport modes.

use chrono::{DateTime, Utc};
use pandora_transport::{GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

mod operations;
mod protocol;
mod specs;
#[cfg(test)]
mod tests;

pub use protocol::*;
pub use specs::*;

/// Offline reference text for the Fluke 5440A/B Direct Voltage Calibrator, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Fluke 5440A/B Direct Voltage Calibrator",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

const DEFAULT_5440B_TIMEOUT: Duration = Duration::from_secs(32);
const LIVE_INTER_CMD_PACING: Duration = Duration::from_millis(180);

/// Real-time telemetry snapshot of a Fluke 5440A/B Direct Voltage Calibrator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5440bLiveState {
    pub updated_at: DateTime<Utc>,
    pub firmware_version: String,
    pub output_volts: f64,
    pub operate: bool,
    pub divider_enabled: bool,
    pub internal_sense: bool,
    pub internal_guard: bool,
    pub rear_output: bool,
    pub error_code: u32,
    pub doing_state: u32,
}

/// Driver errors surfaced by [`Fluke5440bDriver`].
#[derive(Debug)]
pub enum Fluke5440bError {
    Transport(TransportError),
    VoltageOutOfRange(f64),
    InvalidParameter(String),
    InstrumentError { context: String, code: u32 },
    Protocol(String),
}

impl fmt::Display for Fluke5440bError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "Fluke 5440A/B GPIB transport error: {e}"),
            Self::VoltageOutOfRange(v) => write!(
                f,
                "Fluke 5440A/B voltage {v} V is out of supported DCV range (±1100 V normal, ±2.2 V divider)"
            ),
            Self::InvalidParameter(msg) => write!(f, "Fluke 5440A/B invalid parameter: {msg}"),
            Self::InstrumentError { context, code } => {
                write!(f, "Fluke 5440A/B reported error code {code} during {context}")
            }
            Self::Protocol(msg) => write!(f, "Fluke 5440A/B protocol error: {msg}"),
        }
    }
}

impl std::error::Error for Fluke5440bError {}

impl From<TransportError> for Fluke5440bError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

/// IEEE-488.1 driver for the Fluke 5440A/B Direct Voltage Calibrator with automatic `STBY` + `SOUT 0` on drop.
pub struct Fluke5440bDriver<'a, S: GpibSession + ?Sized = dyn GpibSession> {
    session: &'a mut S,
    timeout: Duration,
    inter_cmd_delay: Duration,
    output_engaged: bool,
}

impl<'a, S: GpibSession + ?Sized> Fluke5440bDriver<'a, S> {
    pub fn new(session: &'a mut S) -> Self {
        let is_sim = matches!(
            session.endpoint(),
            pandora_transport::EndpointConfig::Simulated { .. }
        );
        Self {
            session,
            timeout: DEFAULT_5440B_TIMEOUT,
            inter_cmd_delay: if is_sim {
                Duration::ZERO
            } else {
                LIVE_INTER_CMD_PACING
            },
            output_engaged: false,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn with_inter_cmd_delay(mut self, delay: Duration) -> Self {
        self.inter_cmd_delay = delay;
        self
    }

    pub fn session_mut(&mut self) -> &mut S {
        self.session
    }

    pub(crate) fn pace(&self) {
        if !self.inter_cmd_delay.is_zero() {
            std::thread::sleep(self.inter_cmd_delay);
        }
    }
}

impl<S: GpibSession + ?Sized> Drop for Fluke5440bDriver<'_, S> {
    fn drop(&mut self) {
        if self.output_engaged {
            let _ = self.session.write("STBY", self.timeout);
            let _ = self.session.write("SOUT 0", self.timeout);
            self.output_engaged = false;
        }
    }
}
