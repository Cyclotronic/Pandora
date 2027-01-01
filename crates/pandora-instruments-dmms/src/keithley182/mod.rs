//! Standalone IEEE-488.1 DDC driver, published accuracy specifications,
//! zero-point nulling (`Z0X`/`Z1X`), thermal EMF reversal support, and BIPM/GUM-compliant
//! adjustment procedures for the Keithley Model 182 / 182-M 6½-Digit Sensitive Digital Voltmeter.
//!
//! Key protocol and hardware invariants enforced by this module:
//! - Legacy Keithley IEEE-488.1 Device-Dependent Command (DDC) syntax terminated with `X`
//!   (not SCPI).
//! - Five DC Voltage ranges: `3 mV` (`R1`, 1 nV resolution), `30 mV` (`R2`, 10 nV),
//!   `300 mV` (`R3`, 100 nV), `3 V` (`R4`, 1 µV), and `30 V` (`R5`, 10 µV), all with
//!   `> 10 GΩ` input resistance.
//! - Input protection ceiling: `±40 V` peak HI-LO continuous on all ranges.
//! - Overload detection: both `ODCV` prefix and `±9.9E37` sentinel surface as
//!   `Keithley182Error::Overload`.
//! - BIPM / GUM terminology: "Calibration" = verification/measurement; "Adjustment" =
//!   modifying internal calibration constants (gated behind `WriteGateMode::CalibrationUnlocked`).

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

/// Offline reference text for the Keithley Model 182 / 182-M Sensitive Digital Voltmeter.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Keithley 182 / 182-M Nanovoltmeter",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Keithley182Error {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Keithley 182 parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument status `{0}` (expected Keithley Model 182 / 182-M)")]
    UnexpectedIdentity(String),
    #[error("Keithley 182 error status (U1X): {0:?}")]
    Errors(Vec<String>),
    #[error("Keithley 182 input overload (ODCV / ±9.9E37)")]
    Overload,
    #[error("Keithley 182 input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Invalid Keithley 182 parameter: {0}")]
    InvalidParameter(String),
    #[error("Keithley 182 adjustment step failed: {0}")]
    AdjustmentFailed(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Keithley Model 182 / 182-M Sensitive Digital Voltmeter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Keithley182LiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Keithley182Identity,
    pub meter_range_v: f64,
    pub autorange: bool,
    pub resolution: Keithley182Resolution,
    pub integration_rate: Keithley182IntegrationRate,
    pub analog_filter: bool,
    pub digital_filter: Keithley182DigitalFilter,
    pub rel_enabled: bool,
    pub rel_offset_v: f64,
    pub latest_reading_v: Option<f64>,
    pub cal_constants_raw: Option<String>,
    pub stored_message: Option<String>,
    pub last_errors: Vec<String>,
}

impl Keithley182LiveState {
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Keithley182Identity::default(),
            meter_range_v: 30.0,
            autorange: false,
            resolution: Keithley182Resolution::Digits6_5,
            integration_rate: Keithley182IntegrationRate::Slow100ms,
            analog_filter: false,
            digital_filter: Keithley182DigitalFilter::Medium,
            rel_enabled: false,
            rel_offset_v: 0.0,
            latest_reading_v: None,
            cal_constants_raw: None,
            stored_message: None,
            last_errors: Vec::new(),
        }
    }
}

/// Standalone IEEE-488.1 DDC driver for the Keithley Model 182 / 182-M.
pub struct Keithley182Driver {
    link: Box<dyn GpibSession>,
    live_state: Keithley182LiveState,
    io_timeout: Duration,
}

impl Keithley182Driver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Keithley182LiveState::unknown("Driver initialized; not yet queried"),
            io_timeout: Duration::from_secs(10),
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.io_timeout = timeout.max(Duration::from_millis(250));
        self
    }

    pub fn live_state(&self) -> &Keithley182LiveState {
        &self.live_state
    }

    pub fn link_mut(&mut self) -> &mut dyn GpibSession {
        self.link.as_mut()
    }

    pub(crate) fn write_cmd(&mut self, cmd: &str) -> Result<(), Keithley182Error> {
        self.link.write(cmd, self.io_timeout)?;
        Ok(())
    }

    pub(crate) fn query_str(&mut self, cmd: &str) -> Result<String, Keithley182Error> {
        Ok(self.link.query(cmd, self.io_timeout)?)
    }
}
