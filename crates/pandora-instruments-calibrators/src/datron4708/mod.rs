//! Driver, state parsers, calibration backup manifest, and Section 8 autocalibration engine
//! for Datron / Wavetek 4708 and 4808 Autocal Multifunction Standards over IEEE-488 ("R2D2").
//!
//! Safety & protocol invariants:
//! - Never sends SCPI commands (`*IDN?`, `*RST`, `*OPC?`, `*CLS`), which trigger `STB` bit 7 (`0x80`)
//!   syntax errors and cause the instrument to ignore the command string.
//! - Uses `K0L0Q2=` (`CR+LF+EOI`, scientific notation + unit legend, SRQ disabled) and `V3=` / `V2=` / `X8=`
//!   for safe non-destructive identification.
//! - Enforces Datron's two-step High-Voltage engage sequence (`> 110 V` DC or `> 75 V` RMS AC, or `R8`):
//!   programs function, range, sense, and amplitude in `O0` standby first, checks `serial_poll()`,
//!   and then sends `O1=` as a separate bus transaction.
//! - Auto-detects whether `F4` Resistance (`10 Ω..100 MΩ`) maps to `R2..R9` or `R1..R8` while safely in `O0`.

use chrono::{DateTime, Utc};
use pandora_transport::{GpibSession, TransportError};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

mod capabilities;
mod commands;
mod operations;
mod protocol;
mod service;
#[cfg(test)]
mod tests;

pub use capabilities::*;
pub use commands::*;
pub use operations::*;
pub use protocol::*;
pub use service::*;

/// Offline reference text for this family, embedded at build time.
pub const REFERENCE_DOCS: crate::InstrumentReferenceDocs = crate::InstrumentReferenceDocs {
    family: "Datron / Wavetek 4708 / 4808",
    operation_md: include_str!("docs/operation.md"),
    communication_md: include_str!("docs/communication.md"),
    service_md: include_str!("docs/service.md"),
};

const DEFAULT_DATRON_TIMEOUT: Duration = Duration::from_secs(15);

/// Mandatory settle delay before engaging calibrator output (`O1=`) after switching range or function.
pub const POST_RANGE_SWITCH_PRE_OPERATE_DELAY: Duration = Duration::from_secs(4);

/// Supported Datron / Wavetek multifunction standard models.
/// Kept as a dedicated enum so existing exhaustive matches on `CalibratorModel` remain unbroken.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DatronModel {
    Datron4808,
    Datron4708,
    Datron4200A,
}

impl DatronModel {
    pub const ALL: [Self; 3] = [Self::Datron4808, Self::Datron4708, Self::Datron4200A];

    pub const fn is_datron(self) -> bool {
        true
    }

    pub const fn is_ac_only(self) -> bool {
        matches!(self, Self::Datron4200A)
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Datron4808 => "Datron 4808",
            Self::Datron4708 => "Datron 4708",
            Self::Datron4200A => "Datron 4200A",
        }
    }

    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Datron4808 => "4808",
            Self::Datron4708 => "4708",
            Self::Datron4200A => "4200A",
        }
    }

    /// Positively matches known Datron/Wavetek `4200A` (`890052`), `4708` (`890077`), and
    /// `4808` (`890088` / `890198`) `V3=` firmware identifiers, returning `None` when the
    /// firmware string does not establish the model.
    pub fn try_from_firmware_v3(v3_reply: &str) -> Option<Self> {
        let s = v3_reply.trim().to_ascii_uppercase();
        if s.contains("890052") || s.contains("4200") {
            Some(Self::Datron4200A)
        } else if s.contains("890077") || s.contains("4708") {
            Some(Self::Datron4708)
        } else if s.contains("890088") || s.contains("890198") || s.contains("4808") {
            Some(Self::Datron4808)
        } else {
            None
        }
    }

    /// Detects `Datron4808` (`890088` / `890198`), `Datron4708` (`890077`), or `Datron4200A`
    /// (`890052`) from the `V3=` firmware string.
    /// Call [`Self::try_from_firmware_v3`] whenever positive model confirmation is required.
    pub fn from_firmware_v3(v3_reply: &str) -> Self {
        Self::try_from_firmware_v3(v3_reply).unwrap_or(Self::Datron4808)
    }

    /// Standard full-bench option complement for the model.
    pub fn default_options(self) -> Vec<DatronOption> {
        match self {
            Self::Datron4808 => vec![
                DatronOption::Opt10Dcv,
                DatronOption::Opt20Acv,
                DatronOption::Opt30Hv1000V,
                DatronOption::Opt40Current,
                DatronOption::Opt50Resistance,
            ],
            Self::Datron4708 => vec![
                DatronOption::Opt10Dcv,
                DatronOption::Opt20Acv,
                DatronOption::Opt30Hv1000V,
                DatronOption::Opt40Current,
                DatronOption::Opt50Resistance,
            ],
            Self::Datron4200A => vec![
                DatronOption::Opt20Acv,
                DatronOption::Opt30Hv1000V,
                DatronOption::Opt40Current,
            ],
        }
    }
}

/// Real-time telemetry snapshot of a Datron 4708 / 4808 for UI monitoring.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatronLiveState {
    pub updated_at: DateTime<Utc>,
    pub model: DatronModel,
    pub firmware_v3: String,
    pub cal_message_x8: String,
    pub operate: bool,
    pub high_voltage_active: bool,
    pub function: DatronFunction,
    pub range_code: u8,
    pub autorange: bool,
    pub output_value: f64,
    pub output_unit: String,
    pub frequency_hz: Option<f64>,
    pub remote_sense: bool,
    pub remote_guard: bool,
    pub cal_enabled_w1: bool,
    pub stb: DatronStbDecoded,
}

/// Driver errors surfaced by `Datron4708Driver`.
#[derive(Debug)]
pub enum DatronError {
    Transport(TransportError),
    SyntaxOrOptionRejected {
        context: String,
        stb: u8,
    },
    HardwareFaultOrOverload {
        context: String,
        stb: DatronStbDecoded,
    },
    CalSwitchLocked(String),
    InvalidParameter(String),
    Protocol(String),
}

impl fmt::Display for DatronError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "Datron GPIB transport error: {e}"),
            Self::SyntaxOrOptionRejected { context, stb } => write!(
                f,
                "Datron rejected command ({context}): STB=0x{stb:02X} (bit 7 syntax/option error)"
            ),
            Self::HardwareFaultOrOverload { context, stb } => write!(
                f,
                "Datron hardware fault/overload ({context}): STB=0x{:02X} (err_code={:?})",
                stb.raw, stb.error_code
            ),
            Self::CalSwitchLocked(msg) => write!(f, "Datron calibration locked: {msg}"),
            Self::InvalidParameter(msg) => write!(f, "Datron invalid parameter: {msg}"),
            Self::Protocol(msg) => write!(f, "Datron protocol/readback error: {msg}"),
        }
    }
}

impl std::error::Error for DatronError {}

impl From<TransportError> for DatronError {
    fn from(value: TransportError) -> Self {
        Self::Transport(value)
    }
}

/// High-assurance IEEE-488 driver for Datron / Wavetek 4708 and 4808 standards.
pub struct Datron4708Driver<'a, S: GpibSession + ?Sized = dyn GpibSession> {
    session: &'a mut S,
    timeout: Duration,
    detected_model: Option<DatronModel>,
    resistance_base: Option<DatronResistanceRangeBase>,
    /// Set when `O1=` has been sent and no verified `O0=` has followed; `Drop` then parks the
    /// output with `O0=`.
    output_engaged: bool,
    /// Diagnostic flag set when the most recent `program_and_verify_output` applied the 4 s
    /// post-range-switch pre-operate settle window.
    last_range_switch_delay_applied: bool,
}

impl<'a, S: GpibSession + ?Sized> Datron4708Driver<'a, S> {
    pub fn new(session: &'a mut S) -> Self {
        Self {
            session,
            timeout: DEFAULT_DATRON_TIMEOUT,
            detected_model: None,
            resistance_base: None,
            output_engaged: false,
            last_range_switch_delay_applied: false,
        }
    }

    pub fn with_timeout(session: &'a mut S, timeout: Duration) -> Self {
        Self {
            session,
            timeout: timeout.max(DEFAULT_DATRON_TIMEOUT),
            detected_model: None,
            resistance_base: None,
            output_engaged: false,
            last_range_switch_delay_applied: false,
        }
    }

    pub fn last_range_switch_delay_applied(&self) -> bool {
        self.last_range_switch_delay_applied
    }

    pub fn set_timeout(&mut self, timeout: Duration) {
        self.timeout = timeout.max(Duration::from_secs(2));
    }

    pub fn session_mut(&mut self) -> &mut S {
        self.session
    }

    pub fn cached_resistance_base(&self) -> Option<DatronResistanceRangeBase> {
        self.resistance_base
    }

    fn is_simulated(&self) -> bool {
        matches!(
            self.session.endpoint(),
            pandora_transport::EndpointConfig::Simulated { .. }
        )
    }

    /// Places the Datron standard into `O0=` (Output OFF / Standby) and verifies `O0` via `V2=`.
    /// If `V2=` shows that IEEE-488 DCL/Clear or a power cycle reset the unit away from
    /// `K0=/L0=/Q2=` framing (e.g. back to `Q0` SRQ-enabled power-on default), automatically
    /// re-asserts `K0=`, `L0=`, `Q2=` so subsequent Serial Polls never latch spurious `STB=0x60`.
    pub fn standby(&mut self) -> Result<DatronStatusWord, DatronError> {
        self.write_single_r2d2("O0=")?;
        let mut status = self.query_status_v2()?;
        if status.operate {
            return Err(DatronError::Protocol(format!(
                "Datron failed to enter O0 standby (V2={})",
                status.raw
            )));
        }
        if status.srq_mask_q != 2 || status.terminator_k != 0 || status.notation_l != 0 {
            self.init_framing_single_tokens()?;
            status = self.query_status_v2()?;
        }
        self.output_engaged = false;
        Ok(status)
    }

    /// Resets the Datron 4708 / 4808 to safe post-run idle state (`0 V DC`, local sense `S0=`,
    /// local guard `G0=`, output OFF `O0=`) using single unchained IEEE-488 R2D2 writes.
    pub fn restore_safe_idle_state(&mut self) -> Result<DatronStatusWord, DatronError> {
        let _ = self.write_single_r2d2("O0=");
        let _ = self.write_single_r2d2("S0=");
        let _ = self.write_single_r2d2("F0R5=");
        let _ = self.write_single_r2d2("G0=");
        let _ = self.write_single_r2d2("M+0.0=");
        self.standby()
    }

    /// Hard Reset All sequence for Datron / Wavetek 4708 / 4808 (R2D2, non-SCPI):
    /// `O0=` (Standby) -> `clear()` -> `O0=` (documented native R2D2 safe standby; never `*RST`).
    pub fn emergency_reset_all(&mut self) -> Result<(), DatronError> {
        let t = Duration::from_secs(5);
        let mut first_err: Option<DatronError> = None;
        if let Err(e) = self.session.write("O0=", t) {
            first_err = Some(DatronError::Transport(e));
        }
        if let Err(e) = self.session.clear() {
            if first_err.is_none() {
                first_err = Some(DatronError::Transport(e));
            }
        }
        // Re-assert `O0=` after DCL/SDC so output relays are guaranteed open without ever sending SCPI `*RST`.
        if let Err(e) = self.session.write("O0=", t) {
            if first_err.is_none() {
                first_err = Some(DatronError::Transport(e));
            }
        }
        // DCL resets 4708/4808 framing to power-on `Q0`; best-effort restore `K0=/L0=/Q2=`.
        let _ = self.init_framing_single_tokens();
        if let Some(err) = first_err {
            return Err(err);
        }
        self.output_engaged = false;
        Ok(())
    }
}

impl<S: GpibSession + ?Sized> Drop for Datron4708Driver<'_, S> {
    /// Parks the output with the documented native `O0=` standby if `O1=` was sent during this
    /// driver's lifetime and no verified standby followed (abort, error or early scope exit).
    fn drop(&mut self) {
        if self.output_engaged {
            let _ = self.write_single_r2d2("O0=");
        }
    }
}
