//! Standalone IEEE-488.2 driver, capabilities, option decoder, and printed transfer-stability
//! specifications for the Datron / Wavetek Model 4950 Multifunction Transfer Standard.
//!
//! Strictly implements documented Datron / Wavetek 4950 IEEE-488.2 remote programming syntax,
//! range tables, input protection ceilings, and metrology modes:
//! - Standard transfer-standard functions: `DCV` (`100 mV`–`1000 V`), `ACV` (`1 mV`–`1000 V`,
//!   `10 Hz`–`1 MHz`), `OHMS` (2W/4W, `1 Ω`–`100 MΩ`), `TRUE_OHMS` (offset-compensated up to
//!   `10 kΩ`), `LOI_OHMS`, `HV_OHMS`, `DCI` (`100 µA`–`1 A` internal, `10 A` with Model 4953
//!   external shunt), and `ACI` (`100 µA`–`1 A` internal, `10 A` with Model 4953 external shunt)
//! - High-resolution ACV mode (`FAST_OFF`, `RESL6` 6½-digit resolution, selectable AC/DC coupling
//!   `ACCP`/`DCCP`, selectable analog bandwidth filter `FILT100`/`FILT40`/`FILT10`/`FILT1`)
//! - Remote Front / Rear input terminal switching (`INPUT FRONT`, `INPUT REAR`, `INPUT OFF`)
//! - Internal/External guard (`INT_GRD` / `EXT_GRD`), resolution `RESL4`..`RESL8` (4½–8½ digits),
//!   analog filter (`FILT_ON` / `FILT_OFF`), Selfcal correction (`SELFCORR ON/OFF`), and
//!   companion Model 4953 10 A external current shunt gating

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

/// Offline reference text for the Datron / Wavetek 4950 Multifunction Transfer Standard,
/// embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Datron 4950",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

#[derive(Debug, Error)]
pub enum Datron4950Error {
    #[error("Transport error: {0}")]
    Transport(#[from] TransportError),
    #[error("Datron 4950 parse error: {0}")]
    Parse(String),
    #[error("Unexpected instrument identity `{0}` (expected Datron / Wavetek 4950)")]
    UnexpectedIdentity(String),
    #[error("Datron 4950 error(s): {0:?}")]
    Errors(Vec<(i32, String)>),
    #[error("Datron 4950 input overload")]
    Overload,
    #[error("Datron 4950 input protection limit exceeded: {0}")]
    InputLimitExceeded(String),
    #[error("Datron 4950 hardware option required: {0}")]
    OptionRequired(String),
    #[error("Invalid Datron 4950 parameter: {0}")]
    InvalidParameter(String),
    #[error("Operation cancelled by user or coordinator")]
    Cancelled,
}

/// Real-time telemetry snapshot of a Datron / Wavetek 4950 Multifunction Transfer Standard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Datron4950LiveState {
    #[serde(default)]
    pub state_certainty: HardwareStateCertainty,
    pub updated_at: DateTime<Utc>,
    pub identity: Datron4950Identity,
    pub options: Datron4950Options,
    pub input_terminal: Datron4950InputTerminal,
    pub active_function: Datron4950Function,
    pub meter_range: f64,
    pub autorange: bool,
    pub resolution: Datron4950Resolution,
    pub acv_hires: bool,
    pub acv_coupling: Datron4950Coupling,
    pub acv_filter: Datron4950AcFilterBand,
    pub dc_filter_on: bool,
    pub fast_mode: bool,
    pub four_wire: bool,
    pub true_ohms: bool,
    pub shunt_4953_enabled: bool,
    pub guard_mode: Datron4950GuardMode,
    pub selfcorr_enabled: bool,
    pub latest_reading: Option<f64>,
    pub last_error: Option<(i32, String)>,
}

impl Datron4950LiveState {
    /// Constructs an unverified `Datron4950LiveState` carrying an explicit `Unknown` reason.
    pub fn unknown(reason: impl Into<String>) -> Self {
        Self {
            state_certainty: HardwareStateCertainty::Unknown {
                reason: reason.into(),
            },
            updated_at: Utc::now(),
            identity: Datron4950Identity::default(),
            options: Datron4950Options::default(),
            input_terminal: Datron4950InputTerminal::Front,
            active_function: Datron4950Function::DcVolts,
            meter_range: 1000.0,
            autorange: false,
            resolution: Datron4950Resolution::Res8_5,
            acv_hires: true,
            acv_coupling: Datron4950Coupling::AcCoupled,
            acv_filter: Datron4950AcFilterBand::Band40Hz,
            dc_filter_on: true,
            fast_mode: false,
            four_wire: true,
            true_ohms: true,
            shunt_4953_enabled: false,
            guard_mode: Datron4950GuardMode::Internal,
            selfcorr_enabled: true,
            latest_reading: None,
            last_error: None,
        }
    }
}

/// Standalone IEEE-488.2 driver for the Datron / Wavetek Model 4950 Multifunction Transfer Standard.
pub struct Datron4950Driver {
    link: Box<dyn GpibSession>,
    live_state: Datron4950LiveState,
    io_timeout: Duration,
}

impl Datron4950Driver {
    pub fn new(link: Box<dyn GpibSession>) -> Self {
        Self {
            link,
            live_state: Datron4950LiveState::unknown("Init"),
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

    pub fn live_state(&self) -> &Datron4950LiveState {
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

    /// Parks the Datron 4950 onto its fixed `1000 V` DCV range so the front end is protected
    /// between runs or after a fault.
    pub fn park_safe_1000v(&mut self) -> Result<(), Datron4950Error> {
        let t = self.io_timeout.max(Duration::from_secs(10));
        self.link.write("DCV 1000,RESL6,FAST_OFF,FILT_OFF", t)?;
        self.live_state.active_function = Datron4950Function::DcVolts;
        self.live_state.meter_range = 1000.0;
        self.live_state.autorange = false;
        self.live_state.resolution = Datron4950Resolution::Res6_5;
        self.live_state.fast_mode = false;
        self.live_state.dc_filter_on = false;
        self.live_state.updated_at = Utc::now();
        Ok(())
    }

    /// Clears IEEE-488.2 status registers (`*CLS`) and drains up to 16 queued errors via `ERR?`.
    pub fn clear_and_drain_errors(&mut self) -> Result<Vec<(i32, String)>, Datron4950Error> {
        let t = self.io_timeout;
        self.link.write("*CLS", t)?;
        self.drain_errors()
    }

    /// Drains up to 16 pending errors from the Datron 4950 error queue (`ERR?`).
    pub fn drain_errors(&mut self) -> Result<Vec<(i32, String)>, Datron4950Error> {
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
