//! Clean-room IEEE-488.1 driver, status parser, published specifications,
//! 2-Wire Enhancement helper, and SPCAL EAROM adjustment workflow for the
//! Fluke 5450A Resistance Calibrator.
//!
//! Safety & protocol invariants:
//! - Uses IEEE-488.1 (`STAT;`, `VALUE;`, `OUTPUT <ohms>;`, `SHORT;`, `OPEN;`, `CLEAR;`)
//!   and never sends SCPI `*IDN?` / `ID?` queries.
//! - Uses `OPEN;` as the unconditional safe standby and `Drop` state.
//! - Always queries `VALUE;` after selecting a cardinal resistance so metrology
//!   calculations use the actual EAROM-characterized resistance rather than nominal.
//! - Strictly guards `ENTRY`, `ENTRY MODE`, `ENTER`, `DELETE`, and `PERSONALITY`
//!   behind calibration-unlocked write-gate modes and verifies `STAT;` calibration
//!   switch state before performing 2-Wire Enhancement or SPCAL EAROM updates.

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

pub use operations::*;
pub use protocol::*;
pub use specs::*;

/// Offline reference text for the Fluke 5450A Resistance Calibrator, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Fluke 5450A Resistance Calibrator",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

const DEFAULT_5450A_TIMEOUT: Duration = Duration::from_secs(10);

/// Real-time telemetry snapshot of a Fluke 5450A Resistance Calibrator.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Fluke5450aLiveState {
    pub updated_at: DateTime<Utc>,
    pub personality: String,
    pub mode: Fluke5450aMode,
    pub output_state: Fluke5450aOutputState,
    pub characterized_ohms: Option<f64>,
    pub display_value: String,
    pub multiplier: Fluke5450aMultiplier,
    pub error_units: Fluke5450aErrorUnits,
    pub cal_switch: Fluke5450aCalSwitchState,
    pub ext_guard: bool,
    pub two_wire_comp: bool,
    pub error_flag: bool,
}

/// Driver errors surfaced by [`Fluke5450aDriver`].
#[derive(Debug)]
pub enum Fluke5450aError {
    Transport(TransportError),
    InvalidCardinalPoint(f64),
    InvalidParameter(String),
    CalSwitchStateMismatch {
        expected: &'static str,
        actual: Fluke5450aCalSwitchState,
    },
    InstrumentErrorFlag {
        context: String,
        status: Fluke5450aStatus,
    },
    Protocol(String),
}

impl fmt::Display for Fluke5450aError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "Fluke 5450A GPIB transport error: {e}"),
            Self::InvalidCardinalPoint(ohms) => write!(
                f,
                "Fluke 5450A does not support resistance {ohms} Ω (supported: SHORT and 17 cardinal points 1 Ω .. 100 MΩ)"
            ),
            Self::InvalidParameter(msg) => write!(f, "Fluke 5450A invalid parameter: {msg}"),
            Self::CalSwitchStateMismatch { expected, actual } => write!(
                f,
                "Fluke 5450A rear-panel calibration switch mismatch: expected {expected}, hardware reports {actual:?}"
            ),
            Self::InstrumentErrorFlag { context, status } => write!(
                f,
                "Fluke 5450A reported error flag (01) during {context} (mode={:?}, display='{}')",
                status.mode, status.display_value
            ),
            Self::Protocol(msg) => write!(f, "Fluke 5450A protocol error: {msg}"),
        }
    }
}

impl std::error::Error for Fluke5450aError {}

impl From<TransportError> for Fluke5450aError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

/// IEEE-488.1 driver for the Fluke 5450A Resistance Calibrator with automatic `OPEN;` on drop.
pub struct Fluke5450aDriver<'a, S: GpibSession + ?Sized = dyn GpibSession> {
    session: &'a mut S,
    timeout: Duration,
    /// Tracks whether a non-OPEN output (SHORT or cardinal resistor) was engaged.
    output_engaged: bool,
}

impl<'a, S: GpibSession + ?Sized> Fluke5450aDriver<'a, S> {
    pub fn new(session: &'a mut S) -> Self {
        Self {
            session,
            timeout: DEFAULT_5450A_TIMEOUT,
            output_engaged: false,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn session_mut(&mut self) -> &mut S {
        self.session
    }
}

impl<S: GpibSession + ?Sized> Drop for Fluke5450aDriver<'_, S> {
    fn drop(&mut self) {
        if self.output_engaged {
            let _ = self.session.write("OPEN;", self.timeout);
            self.output_engaged = false;
        }
    }
}
