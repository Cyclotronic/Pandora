//! GPIB transport layer: Host VISA (default) + Prologix Ethernet/USB + VXI-11 LAN + Simulator,
//! with shared-gateway multiplexing, safety gate, and live bus monitor.

pub mod gate;
pub mod hub;
pub mod journal;
pub mod pipe_log;
pub mod prologix;
pub mod rom_tables;
pub mod rotating_log;
pub mod sim;
pub mod visa;
pub mod vxi11;

pub use gate::*;
pub use hub::*;
pub use journal::*;
pub use pipe_log::*;
pub use prologix::*;
pub use rotating_log::*;
pub use sim::*;
pub use visa::*;
pub use vxi11::*;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;
use thiserror::Error;

/// Strips Windows verbatim path prefixes (`\\?\UNC\server\share\...` -> `\\server\share\...`
/// and `\\?\C:\...` -> `C:\...`) without turning UNC paths into relative `UNC\...` segments.
pub fn clean_windows_verbatim_path(path: &std::path::Path) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(unc_rest) = s
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| s.strip_prefix(r"\\?\unc\"))
    {
        return PathBuf::from(format!(r"\\{unc_rest}"));
    }
    if let Some(drive_rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(drive_rest);
    }
    path.to_path_buf()
}

/// Returns the parent directory of the current executable when it exists and is writable,
/// falling back to the current directory or temp dir.
pub fn exe_base_dir() -> PathBuf {
    let cur_exe = clean_windows_verbatim_path(&std::env::current_exe().unwrap_or_default());
    let s = cur_exe.to_string_lossy().replace('\\', "/");
    if s.contains("target/debug/deps") {
        return clean_windows_verbatim_path(
            &std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir()),
        );
    }
    if let Some(parent) = cur_exe.parent() {
        let p_str = parent.to_string_lossy().to_lowercase().replace('\\', "/");
        if !p_str.ends_with("/usr/bin")
            && !p_str.ends_with("/bin")
            && !p_str.contains("program files")
        {
            return parent.to_path_buf();
        }
    }
    clean_windows_verbatim_path(&std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir()))
}

/// Resolves a path relative to `exe_base_dir()` or returns the absolute path.
/// Intentionally avoids `std::fs::canonicalize` so mapped Windows network drives (`H:\...`)
/// stay drive-letter paths rather than expanding to `\\?\UNC\<server>\<share>\...`.
pub fn resolve_app_path(rel_or_abs: &std::path::Path) -> PathBuf {
    let cleaned_input = clean_windows_verbatim_path(rel_or_abs);
    if cleaned_input.is_absolute() {
        if let Some(parent) = cleaned_input.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        return cleaned_input;
    }
    let base = exe_base_dir();
    let joined = base.join(&cleaned_input);
    let mut normalized = PathBuf::new();
    for comp in joined.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                let _ = normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    if let Some(parent) = normalized.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    normalized
}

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

    /// Default Datron 4708 / 4808 endpoint assuming Host VISA on `GPIB0` factory primary address 16.
    pub fn default_datron_visa() -> Self {
        Self::Visa {
            resource: "GPIB0::16::INSTR".to_string(),
        }
    }

    /// Default HP 3458A endpoint assuming Host VISA on `GPIB0` factory primary address 22 (`ADDRESS 22`).
    pub fn default_meter_3458a_visa() -> Self {
        Self::Visa {
            resource: "GPIB0::22::INSTR".to_string(),
        }
    }

    /// Returns structured `(gateway_or_host, bus_or_interface, pad)` strings for UI tables and error messages.
    pub fn address_columns(&self) -> (String, String, String) {
        match self {
            Self::Visa { resource } => {
                let r = resource.trim();
                let parts: Vec<&str> = r.split("::").collect();
                if r.to_ascii_uppercase().starts_with("TCPIP") && parts.len() >= 3 {
                    let host = parts[1].to_string();
                    let sub = parts[2];
                    if let Some((bus, pad)) = sub.split_once(',') {
                        (host, bus.to_string(), pad.to_string())
                    } else {
                        (host, sub.to_string(), "—".to_string())
                    }
                } else if parts.len() >= 2 {
                    (
                        "Host VISA".to_string(),
                        parts[0].to_string(),
                        parts[1].to_string(),
                    )
                } else {
                    ("Host VISA".to_string(), r.to_string(), "—".to_string())
                }
            }
            Self::PrologixEthernet {
                host,
                port,
                pad,
                sad,
            } => {
                let p = match sad {
                    Some(s) => format!("{pad},{s}"),
                    None => pad.to_string(),
                };
                (format!("{host}:{port}"), "gpib0".to_string(), p)
            }
            Self::PrologixUsb {
                port_name,
                baud_rate,
                pad,
                sad,
            } => {
                let p = match sad {
                    Some(s) => format!("{pad},{s}"),
                    None => pad.to_string(),
                };
                (port_name.clone(), format!("USB {baud_rate}"), p)
            }
            Self::Vxi11Lan {
                host,
                interface,
                pad,
            } => (host.clone(), interface.clone(), pad.to_string()),
            Self::Simulated { profile, pad } => {
                ("SimBench".to_string(), profile.clone(), pad.to_string())
            }
        }
    }

    /// Human-readable one-line summary for operator status and timeout diagnostics,
    /// e.g. `"VXI-11 192.0.2.10 (gpib0, PAD 22)"`.
    pub fn bus_summary(&self) -> String {
        match self {
            Self::Visa { resource } => format!("VISA {}", resource.trim()),
            Self::PrologixEthernet {
                host,
                port,
                pad,
                sad,
            } => match sad {
                Some(s) => format!("Prologix {host}:{port} (PAD {pad}, SAD {s})"),
                None => format!("Prologix {host}:{port} (PAD {pad})"),
            },
            Self::PrologixUsb {
                port_name,
                pad,
                sad,
                ..
            } => match sad {
                Some(s) => format!("Prologix USB {port_name} (PAD {pad}, SAD {s})"),
                None => format!("Prologix USB {port_name} (PAD {pad})"),
            },
            Self::Vxi11Lan {
                host,
                interface,
                pad,
            } => format!("VXI-11 {host} ({interface}, PAD {pad})"),
            Self::Simulated { profile, pad } => format!("Simulated {profile} (PAD {pad})"),
        }
    }

    /// Encodes both human-readable instrument identity and `[gateway|bus|pad]` into `target_name`
    /// while preserving `"3458"` substring detection for LF EOI framing on 3458A links.
    pub fn format_bus_target(&self, display_label: &str, is_3458a: bool) -> String {
        let (gw, bus, pad) = self.address_columns();
        let prefix = if is_3458a && !display_label.to_ascii_uppercase().contains("3458") {
            format!("3458A {display_label}")
        } else {
            display_label.to_string()
        };
        format!("{prefix} [{gw}|{bus}|{pad}]")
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

impl BusEvent {
    /// Extracts `(instrument_label, gateway_host, bus_interface, pad)` for the GPIB Bus Monitor table.
    pub fn display_address_columns(&self) -> (String, String, String, String) {
        if let Some((head, tail)) = self.target.rsplit_once(" [") {
            if let Some(inner) = tail.strip_suffix(']') {
                let mut parts = inner.splitn(3, '|');
                if let (Some(gw), Some(bus), Some(pad)) = (parts.next(), parts.next(), parts.next())
                {
                    return (
                        head.trim().to_string(),
                        gw.to_string(),
                        bus.to_string(),
                        pad.to_string(),
                    );
                }
            }
        }
        // Fallback for legacy target strings such as `VXI11_gpib0_22` or `GPIB0::22::INSTR`
        if let Some(rest) = self.target.strip_prefix("VXI11_") {
            if let Some((intf, pad)) = rest.rsplit_once('_') {
                return (
                    self.target.clone(),
                    "VXI-11".to_string(),
                    intf.to_string(),
                    pad.to_string(),
                );
            }
        }
        (
            self.target.clone(),
            self.backend.clone(),
            "—".to_string(),
            "—".to_string(),
        )
    }
}

/// Write-protection posture enforced by the session gate before bytes leave the host.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum WriteGateMode {
    /// Query-only allowlist (safe inspection, metadata, `CAL_CLST?` backups, status).
    ReadOnly,
    /// Allows output sourcing (`OUT`, `OPER`, `STBY`, `EXTSENSE`) up to HP 3458A input limits,
    /// blocking all NVM/calibration writes (`CAL_STORE`, `CAL_RNG STORE`, `FORMAT`, `SETCCO`).
    VerificationOutput { allow_hv_above_100v: bool },
    /// Extended Calibration verification output routed to dedicated external standards
    /// (`Fluke 5790A` AC standard up to 1000 V AC, `Fluke 752A` divider, or external shunts),
    /// while still blocking all NVM/calibration writes.
    ExtendedStandardOutput { allow_hv_above_100v: bool },
    /// Unlocked for a specific 5700A/5720A/5730A adjustment or restore workflow after pre-backup.
    CalibrationUnlocked {
        allow_hv_above_100v: bool,
        allow_wizard_cco: bool,
    },
    /// Unlocked exclusively for HP/Agilent/Keysight 3458A external artifact adjustment
    /// (`CAL 0[,<code>]`, `CAL <10V>[,<code>]`, `CAL <10k>[,<code>]`, `CALSTR`).
    Meter3458AArtifactCalUnlocked,
    /// Unlocked exclusively for password-authorized HP 3458A `U132` CalRAM restore
    /// (`MREAD`, `MWRITE`, `JSR`) via the staged Settings-RAM + Level-7 NMI procedure.
    Meter3458ACalRamWriteUnlocked,
    /// Interactive operator bus console (`6. I/O Stream Log`): permits arbitrary SCPI / IEEE-488
    /// commands to any instrument on the bus while still blocking destructive EEPROM format/store
    /// commands and enforcing high-voltage / 3458A input ceilings.
    InteractiveConsole { allow_hv_above_100v: bool },
    /// SMU characterization & VI-Tracer sweep mode (Keithley 2400, HP 4142B, Keithley 2602/2635A,
    /// Keysight U2722A): permits SMU sourcing, compliance, sensing, and sweep commands while
    /// blocking calibration/NVM writes and enforcing `> 100 V` high-voltage unlock.
    SmuCharacterization { allow_hv_above_100v: bool },
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("VISA runtime not available or failed to open: {0}")]
    VisaUnavailable(String),
    #[error("command guard refused `{cmd}` in mode {mode:?}: {reason}")]
    GateRefused {
        cmd: String,
        mode: WriteGateMode,
        reason: String,
    },
    #[error("session desynchronized after prior timeout; call clear() before reading")]
    DesyncSuspected,
    #[error("timeout after {0:?} (link marked desync_suspected until resync/clear)")]
    Timeout(Duration),
    #[error("VXI-11 RPC procedure unavailable (accept_stat={0})")]
    RpcProcUnavailable(u32),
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

#[cfg(test)]
mod path_tests {
    use super::clean_windows_verbatim_path;
    use std::path::Path;

    #[test]
    fn clean_verbatim_preserves_unc_root_and_drive_letters() {
        assert_eq!(
            clean_windows_verbatim_path(Path::new(r"\\?\C:\cal5700\reports\test.log")),
            Path::new(r"C:\cal5700\reports\test.log")
        );
        assert_eq!(
            clean_windows_verbatim_path(Path::new(
                r"\\?\UNC\fileserver\share\cal5700\diagnostics\bundle.log"
            )),
            Path::new(r"\\fileserver\share\cal5700\diagnostics\bundle.log")
        );
    }
}
