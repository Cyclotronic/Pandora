//! Standalone IEEE-488.2 / SCPI driver and published accuracy specifications
//! for the Siglent SDM3065X (and SDM3065X-SC) 6½-Digit Digital Multimeter.
//!
//! Key protocol and hardware invariants enforced by this module:
//! - `*IDN?` returns `Siglent Technologies,SDM3065X,<serial>,<firmware>` (or `SDM3065X-SC`)
//! - Supported discrete integration rates (`NPLC`): `0.005`, `0.05`, `0.5`, `1`, `10`, `100`
//! - Auto-zero control via `ZERO:AUTO {ON|OFF|ONCE}`
//! - Overflow readings report `+9.9E+37` (detected and surfaced as `SiglentSdm3065xError::Overload`)
//! - Input ceilings: `±1000 V` DCV, `750 V rms` ACV, `10 A` fused DCI/ACI, `100 MΩ` Resistance
//! - Native LAN (VXI-11 / raw TCP port `5025`) and USBTMC / VISA SCPI transport compatibility.

use crate::{HardwareStateCertainty, TransportError};
use chrono::{DateTime, Utc};
use pandora_transport::GpibSession;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

mod capabilities;
mod operations;
mod protocol;
mod specs;
#[cfg(test)]
mod tests;

pub use capabilities::*;
pub use operations::*;
pub use protocol::*;
pub use specs::*;

/// Offline reference text for the Siglent SDM3065X family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Siglent SDM3065X",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum SiglentSdm3065xError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Siglent SDM3065X parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Siglent SDM3065X)")]
    UnexpectedIdentity(String),
    #[error("Siglent SDM3065X SCPI error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Siglent SDM3065X input overload (+9.9E+37)")]
    Overload,
    #[error("Siglent SDM3065X input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Invalid Siglent SDM3065X parameter: {0}")]
    InvalidParameter(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Siglent SDM3065X 6½-digit DMM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiglentSdm3065xLiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: SiglentSdm3065xIdentity,
    pub active_function: SiglentSdm3065xFunction,
    pub meter_range: f64,
    pub autorange: bool,
    pub nplc: f64,
    pub autozero: SiglentSdm3065xAutozero,
    pub high_z_10g: bool,
    pub display_enabled: bool,
    pub latest_reading: Option<f64>,
    pub last_error: Option<(i32, String)>,
}

impl SiglentSdm3065xLiveState {
    /// Constructs an unverified `SiglentSdm3065xLiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: SiglentSdm3065xIdentity::default(),
            active_function: SiglentSdm3065xFunction::DcVolts,
            meter_range: 20.0,
            autorange: true,
            nplc: 10.0,
            autozero: SiglentSdm3065xAutozero::On,
            high_z_10g: false,
            display_enabled: true,
            latest_reading: None,
            last_error: None,
        }
    }
}

/// Standalone SCPI driver for the Siglent SDM3065X / SDM3065X-SC multimeter.
pub struct SiglentSdm3065xDriver {
    session: Box<dyn GpibSession>,
    io_timeout: Duration,
    live_state: SiglentSdm3065xLiveState,
}

impl SiglentSdm3065xDriver {
    /// Creates a new driver wrapping an already-opened transport session.
    pub fn new(session: Box<dyn GpibSession>) -> Self {
        Self {
            session,
            io_timeout: Duration::from_secs(10),
            live_state: SiglentSdm3065xLiveState::unknown("Not yet identified"),
        }
    }

    pub fn with_io_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout;
        self
    }

    pub fn session(&self) -> &dyn GpibSession {
        self.session.as_ref()
    }

    pub fn session_mut(&mut self) -> &mut dyn GpibSession {
        self.session.as_mut()
    }

    pub fn into_session(self) -> Box<dyn GpibSession> {
        self.session
    }

    pub fn live_state(&self) -> &SiglentSdm3065xLiveState {
        &self.live_state
    }

    pub fn mark_state_unknown(&mut self, reason: impl Into<String>) {
        self.live_state.state_certainty = HardwareStateCertainty::Unknown {
            reason: reason.into(),
        };
        self.live_state.updated_at = Utc::now();
    }

    pub fn write_cmd(&mut self, cmd: &str) -> Result<(), SiglentSdm3065xError> {
        self.session.write(cmd, self.io_timeout)?;
        Ok(())
    }

    pub fn query_line(&mut self, cmd: &str) -> Result<String, SiglentSdm3065xError> {
        self.query_line_with_timeout(cmd, self.io_timeout)
    }

    pub fn query_line_with_timeout(
        &mut self,
        cmd: &str,
        timeout: Duration,
    ) -> Result<String, SiglentSdm3065xError> {
        let reply = self.session.query(cmd, timeout)?;
        Ok(reply.trim().to_string())
    }
}
