//! Standalone IEEE-488.2 driver, capabilities, option decoder, and printed specifications
//! for the Fluke 8508A 8½-Digit Reference Multimeter.
//!
//! Strictly implements documented Fluke 8508A IEEE-488.2 remote programming syntax, 2-series
//! range tables, input protection ceilings, and metrology modes:
//! - Standard reference-DMM functions: `DCV`, `ACV`, `OHMS` (2W/4W), `TRUE_OHMS`, `LOI_OHMS`,
//!   `HV_OHMS`, `DCI`, `ACI`, and `PRT` (Platinum Resistance Thermometer)
//! - High-resolution ACV mode (`FAST_OFF`, `RESL6` 6½-digit resolution, selectable AC/DC coupling
//!   `ACCP`/`DCCP`, selectable analog bandwidth filter `FILT100`/`FILT40`/`FILT10`/`FILT1`)
//! - Front / Rear / Ratio input routing (`INPUT FRONT`, `INPUT REAR`, `INPUT RATIO`, `INPUT OFF`;
//!   Rear and Ratio gated on Option 01)
//! - Internal/External guard (`INT_GRD` / `EXT_GRD`), resolution `RESL5`..`RESL8` (5½–8½ digits),
//!   and analog/digital filter (`FILT_ON` / `FILT_OFF`)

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

/// Offline reference text for the Fluke 8508A family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Fluke 8508A",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Fluke8508aError {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Fluke 8508A parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Fluke 8508A)")]
    UnexpectedIdentity(String),
    #[error("Fluke 8508A error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Fluke 8508A input overload")]
    Overload,
    #[error("Fluke 8508A input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Fluke 8508A hardware option required: {0}")]
    OptionRequired(String),
    #[error("Invalid Fluke 8508A parameter: {0}")]
    InvalidParameter(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Fluke 8508A Reference Multimeter.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke8508aLiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Fluke8508aIdentity,
    pub options: Fluke8508aOptions,
    pub input_terminal: Fluke8508aInputTerminal,
    pub active_function: Fluke8508aFunction,
    pub meter_range: f64,
    pub autorange: bool,
    pub resolution: Fluke8508aResolution,
    pub acv_hires: bool,
    pub acv_coupling: Fluke8508aCoupling,
    pub acv_filter: Fluke8508aAcFilterBand,
    pub dc_filter_on: bool,
    pub fast_mode: bool,
    pub four_wire: bool,
    pub true_ohms: bool,
    pub guard_mode: Fluke8508aGuardMode,
    pub latest_reading: Option<f64>,
    pub last_error: Option<(i32, String)>,
}

impl Fluke8508aLiveState {
    /// Constructs an unverified `Fluke8508aLiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Fluke8508aIdentity::default(),
            options: Fluke8508aOptions::default(),
            input_terminal: Fluke8508aInputTerminal::Front,
            active_function: Fluke8508aFunction::DcVolts,
            meter_range: 1000.0,
            autorange: false,
            resolution: Fluke8508aResolution::Res8_5,
            acv_hires: true,
            acv_coupling: Fluke8508aCoupling::AcCoupled,
            acv_filter: Fluke8508aAcFilterBand::Band40Hz,
            dc_filter_on: true,
            fast_mode: false,
            four_wire: true,
            true_ohms: true,
            guard_mode: Fluke8508aGuardMode::Internal,
            latest_reading: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 driver for the Fluke 8508A Reference Multimeter.
pub struct Fluke8508aDriver {
    link: Box<dyn GpibSession>,
    live_state: Fluke8508aLiveState,
    io_timeout: Duration,
}

impl Fluke8508aDriver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Fluke8508aLiveState::unknown("Init"),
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

    pub fn live_state(&self) -> &Fluke8508aLiveState {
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

    /// Parks the Fluke 8508A onto its fixed `1000 V` DCV range so the front end is protected
    /// between runs or after a fault.
    pub fn park_safe_1000v(&mut self) -> Result<(), Fluke8508aError> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("DCV 1000,RESL6,FAST_OFF,FILT_OFF", t)?;
        self.live_state.active_function = Fluke8508aFunction::DcVolts;
        self.live_state.meter_range = 1000.0;
        self.live_state.autorange = false;
        self.live_state.resolution = Fluke8508aResolution::Res6_5;
        self.live_state.fast_mode = false;
        self.live_state.dc_filter_on = false;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Clears IEEE-488.2 status registers (`*CLS`) and drains up to 16 queued errors via `ERR?`.
    pub fn clear_and_drain_errors(&mut self) -> Result<Vec<(i32, String)>, Fluke8508aError> {
        let t = self.io_timeout;
        self.link.write("*CLS", t)?;
        self.drain_errors()
    }

    /// Drains up to 16 pending errors from the Fluke 8508A error queue (`ERR?`).
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Fluke8508aError> {
        let t = self.io_timeout;
        let mut errs = Vec::new();
        for _ in 0..16 {
            let raw = self.link.query("ERR?", t)?;
            match parse_error_reply(&raw) {
                Some((0, _)) => break,
                Some(pair) => {
                    self.live_state.last_error = Some(pair.clone());
                    errs.push(pair);
                }
                None => break,
            }
        }
        Ok(errs)
    }
}
