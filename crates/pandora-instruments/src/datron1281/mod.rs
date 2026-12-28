//! Standalone IEEE-488.2 driver, capabilities, option decoder, and printed specifications
//! for the Datron / Wavetek Model 1281 8½-Digit Standards Laboratory Digital Multimeter.
//!
//! Strictly implements documented Datron 1281 IEEE-488.2 remote programming syntax, range tables,
//! input protection ceilings, and advanced metrology modes:
//! - Standard reference-DMM functions: `DCV`, `ACV`, `OHMS` (2W/4W), `TRUE_OHMS`, `LOI_OHMS`,
//!   `HV_OHMS`, `DCI`, `ACI`
//! - High-resolution ACV mode (`FAST_OFF`, `RESL6` 6½-digit resolution, selectable AC/DC coupling
//!   `ACCP`/`DCCP`, selectable analog bandwidth filter `FILT100`/`FILT40`/`FILT10`/`FILT1`)
//! - Remote Front / Rear input & dual-channel Ratio switching (`INPUT FRONT`, `INPUT CH_A`,
//!   `INPUT CH_B`, `INPUT DIV_B` [A/B], `INPUT SUB_B` [A-B], `INPUT DEVTN` [(A-B)/B], `INPUT OFF`)
//! - Internal/External guard (`GUARD LCL` / `GUARD REM`), resolution `RESL4`..`RESL8` (4½–8½ digits),
//!   analog filter (`FILT_ON` / `FILT_OFF`), and Selfcal correction (`SELFCORR ON/OFF`, `*CAL?`)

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

/// Offline reference text for the Datron / Wavetek 1281 family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Datron 1281",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Datron1281Error {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Datron 1281 parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Datron / Wavetek 1281)")]
    UnexpectedIdentity(String),
    #[error("Datron 1281 error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Datron 1281 input overload")]
    Overload,
    #[error("Datron 1281 input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Datron 1281 hardware option required: {0}")]
    OptionRequired(String),
    #[error("Invalid Datron 1281 parameter: {0}")]
    InvalidParameter(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Datron / Wavetek 1281 DMM.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron1281LiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Datron1281Identity,
    pub options: Datron1281Options,
    pub input_terminal: Datron1281InputTerminal,
    pub active_function: Datron1281Function,
    pub meter_range: f64,
    pub autorange: bool,
    pub resolution: Datron1281Resolution,
    pub acv_hires: bool,
    pub acv_coupling: Datron1281Coupling,
    pub acv_filter: Datron1281AcFilterBand,
    pub dc_filter_on: bool,
    pub fast_mode: bool,
    pub four_wire: bool,
    pub true_ohms: bool,
    pub guard_mode: Datron1281GuardMode,
    pub selfcorr_enabled: bool,
    pub latest_reading: Option<f64>,
    pub last_error: Option<(i32, String)>,
}

impl Datron1281LiveState {
    /// Constructs an unverified `Datron1281LiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Datron1281Identity::default(),
            options: Datron1281Options::default(),
            input_terminal: Datron1281InputTerminal::Front,
            active_function: Datron1281Function::DcVolts,
            meter_range: 1000.0,
            autorange: false,
            resolution: Datron1281Resolution::Res8_5,
            acv_hires: true,
            acv_coupling: Datron1281Coupling::AcCoupled,
            acv_filter: Datron1281AcFilterBand::Band40Hz,
            dc_filter_on: true,
            fast_mode: false,
            four_wire: true,
            true_ohms: true,
            guard_mode: Datron1281GuardMode::Internal,
            selfcorr_enabled: true,
            latest_reading: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 driver for the Datron / Wavetek Model 1281 DMM.
pub struct Datron1281Driver {
    link: Box<dyn GpibSession>,
    live_state: Datron1281LiveState,
    io_timeout: Duration,
}

impl Datron1281Driver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Datron1281LiveState::unknown("Init"),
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

    pub fn live_state(&self) -> &Datron1281LiveState {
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

    /// Parks the Datron 1281 onto its fixed `1000 V` DCV range with external trigger
    /// hold (`TRG_SRCE EXT`) so the front end is protected between runs or after a fault.
    pub fn park_safe_1000v(&mut self) -> Result<(), Datron1281Error> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("DCV 1000,RESL6,FAST_OFF,FILT_OFF", t)?;
        self.live_state.active_function = Datron1281Function::DcVolts;
        self.live_state.meter_range = 1000.0;
        self.live_state.autorange = false;
        self.live_state.resolution = Datron1281Resolution::Res6_5;
        self.live_state.fast_mode = false;
        self.live_state.dc_filter_on = false;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Clears IEEE-488.2 status registers (`*CLS`) and drains queued errors via `EXQ?` / `DDQ?`.
    pub fn clear_and_drain_errors(&mut self) -> Result<Vec<(i32, String)>, Datron1281Error> {
        let t = self.io_timeout;
        self.link.write("*CLS", t)?;
        self.drain_errors()
    }

    /// Drains up to 16 pending errors from the Datron 1281 Execution (`EXQ?`) and
    /// Device-Dependent (`DDQ?`) error queues.
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Datron1281Error> {
        let t = self.io_timeout;
        let mut errs = Vec::new();
        for query in ["EXQ?", "DDQ?"] {
            for _ in 0..8 {
                let raw = self.link.query(query, t)?;
                match parse_error_reply(&raw) {
                    Some((0, _)) => break,
                    Some(pair) => {
                        self.live_state.last_error = Some(pair.clone());
                        errs.push(pair);
                    }
                    None => break,
                }
            }
        }
        Ok(errs)
    }
}
