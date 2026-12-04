//! GPIB transport layer: Host VISA (default) + Prologix Ethernet/USB + VXI-11 LAN + Simulator,
//! with shared-gateway multiplexing, safety gate, and live bus monitor.

pub mod gate;
pub mod hub;
pub mod journal;
pub mod prologix;
pub mod sim;
pub mod visa;
pub mod vxi11;

pub use gate::*;
pub use hub::*;
pub use journal::*;
pub use prologix::*;
pub use sim::*;
pub use visa::*;
pub use vxi11::*;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use thiserror::Error;

/// Per-instrument connection endpoint. Defaults to Host VISA (`GPIB0::<addr>::INSTR`),
/// with selectable direct gateway backends when bypassing VISA or reaching remote adapters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "backend", rename_all = "snake_case")]
pub enum EndpointConfig {
    /// Host VISA library (`visa64.dll` on Windows, `libvisa` on Linux/macOS) — the default backend.
    /// Accepts any VISA resource string (`GPIB0::4::INSTR`, `TCPIP0::...::gpib0,4::INSTR`, etc.).
    Visa { resource: String },
    /// Prologix GPIB-ETHERNET gateway over TCP (default port `1234`).
    /// Multiplexed over a single TCP socket when shared by both instruments; enforces `++auto 0`.
    PrologixEthernet {
        host: String,
        port: u16,
        pad: u8,
        sad: Option<u8>,
    },
    /// Prologix GPIB-USB (or AR488 Prologix-compatible) adapter over a local serial/COM port.
    /// Multiplexed over a single serial handle when shared; enforces `++auto 0`.
    PrologixUsb {
        port_name: String,
        baud_rate: u32,
        pad: u8,
        sad: Option<u8>,
    },
    /// Direct VXI-11 LAN/GPIB gateway (e.g. Keysight E5810A/B, HP E2050A) via `gpib0,<pad>`.
    Vxi11Lan {
        host: String,
        interface: String,
        pad: u8,
    },
    /// Deterministic in-process virtual bench (`Sim5720A` + `Sim3458A`) for offline testing.
    Simulated { profile: String, pad: u8 },
}

impl EndpointConfig {
    /// Default calibrator endpoint assuming Host VISA on `GPIB0` factory primary address 4 (`REM_ADDR = 4`).
    pub fn default_calibrator_visa() -> Self {
        Self::Visa {
            resource: "GPIB0::4::INSTR".to_string(),
        }
    }

    /// Default HP 3458A endpoint assuming Host VISA on `GPIB0` factory primary address 22 (`ADDRESS 22`).
    pub fn default_meter_3458a_visa() -> Self {
        Self::Visa {
            resource: "GPIB0::22::INSTR".to_string(),
        }
    }
}

/// Discovered VISA or gateway instrument entry for the GUI Connection Picker.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveredResource {
    pub endpoint: EndpointConfig,
    pub label: String,
    pub idn_preview: Option<String>,
}

/// Direction / kind of a live GPIB bus transaction for UI display and `.jsonl` journaling.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BusDirection {
    Tx,
    Rx,
    Spoll,
    Clear,
    Local,
    AddrSwitch,
    GateRefused,
    Error,
}

/// Single immutable bus event streamed to the live GPIB monitor pane and session journal.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BusEvent {
    pub seq: u64,
    pub timestamp: DateTime<Utc>,
    pub backend: String,
    pub target: String,
    pub direction: BusDirection,
    pub payload: String,
    pub eoi: bool,
    pub stb: Option<u8>,
    pub elapsed_us: u64,
}

/// Write-protection posture enforced by the session gate before bytes leave the host.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WriteGateMode {
    /// Query-only allowlist (safe inspection, metadata, `CAL_CLST?` backups, status).
    ReadOnly,
    /// Allows output sourcing (`OUT`, `OPER`, `STBY`, `EXTSENSE`) up to voltage/current lock limits,
    /// but blocks all NVM/calibration writes (`CAL_STORE`, `CAL_RNG STORE`, `FORMAT`, `SETCCO`).
    VerificationOutput { allow_hv_above_100v: bool },
    /// Unlocked for a specific calibration or restore workflow after pre-backup verification.
    CalibrationUnlocked {
        allow_hv_above_100v: bool,
        allow_wizard_cco: bool,
    },
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("VISA runtime not available or failed to open: {0}")]
    VisaUnavailable(String),
    #[error("write gate refused command `{cmd}` in mode {mode:?}: {reason}")]
    GateRefused {
        cmd: String,
        mode: WriteGateMode,
        reason: String,
    },
    #[error("session desynchronized after prior timeout; call clear() before reading")]
    DesyncSuspected,
    #[error("timeout after {0:?} (link marked desync_suspected until resync/clear)")]
    Timeout(Duration),
    #[error("I/O or gateway error: {0}")]
    Io(String),
}

/// Trait implemented by Host VISA, Prologix Ethernet/USB, VXI-11 LAN, and Simulated links.
pub trait GpibSession: Send {
    fn target_name(&self) -> &str;
    fn endpoint(&self) -> &EndpointConfig;
    fn gate_mode(&self) -> WriteGateMode;
    fn set_gate_mode(&mut self, mode: WriteGateMode);
    fn is_desync_suspected(&self) -> bool;
    fn write(&mut self, cmd: &str, timeout: Duration) -> Result<(), TransportError>;
    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError>;
    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        Ok(self.read_to_eoi(timeout)?.into_bytes())
    }
    fn query(&mut self, cmd: &str, timeout: Duration) -> Result<String, TransportError> {
        self.write(cmd, timeout)?;
        self.read_to_eoi(timeout)
    }
    fn read_stb(&mut self) -> Result<u8, TransportError>;
    fn clear(&mut self) -> Result<(), TransportError>;
    /// Issues IEEE-488 Go-To-Local (`GTL`) so the physical front panel unlocks from `REM`.
    fn go_local(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
}
