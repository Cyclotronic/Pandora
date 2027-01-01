//! GPIB & Network LXI transport layer: Host VISA (default) + Prologix Ethernet/USB +
//! VXI-11 LAN + Native LXI Raw TCP / Direct VXI-11 + Simulator, with shared-gateway multiplexing,
//! safety gate, and live bus monitor.

pub mod e5810a;
pub mod gate;
pub mod gateway_http;
pub mod hub;
pub mod journal;
pub mod lxi;
pub mod pipe_log;
pub mod prologix;
pub mod rotating_log;
pub mod sicl_lan;
pub mod sim;
pub mod visa;
pub mod vxi11;

pub use e5810a::*;
pub use gate::*;
pub use gateway_http::*;
pub use hub::*;
pub use journal::*;
pub use lxi::*;
pub use pipe_log::*;
pub use prologix::*;
pub use rotating_log::*;
pub use sicl_lan::*;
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

/// Default TCP port for `EndpointConfig::LxiRaw` (`5025`).
pub const fn default_lxi_raw_port() -> u16 {
    DEFAULT_LXI_RAW_PORT
}

/// Default VXI-11 device name for `EndpointConfig::LxiVxi11` (`"inst0"`).
pub fn default_lxi_vxi11_device() -> String {
    "inst0".to_string()
}

/// Per-instrument connection endpoint. Defaults to Host VISA (`GPIB0::<addr>::INSTR`),
/// with selectable direct gateway and native Network LXI backends.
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
    /// Direct VXI-11 LAN/GPIB gateway (e.g. Keysight E5810A/B, HP E2050A) via `gpib0,<pad>[,<sad>]`.
    Vxi11Lan {
        host: String,
        interface: String,
        pad: u8,
        #[serde(default)]
        sad: Option<u8>,
    },
    /// Native Network LXI Raw TCP SCPI socket (default port `5025`).
    LxiRaw {
        host: String,
        #[serde(default = "default_lxi_raw_port")]
        port: u16,
        #[serde(default)]
        terminator: LxiTerminator,
    },
    /// Native direct LXI VXI-11 instrument connection (default device `"inst0"`).
    LxiVxi11 {
        host: String,
        #[serde(default = "default_lxi_vxi11_device")]
        device: String,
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

    /// Returns the TCP `(host, port)` of a LAN-backed endpoint suitable for a fast
    /// reachability probe when an in-flight read times out.
    pub fn tcp_probe_target(&self) -> Option<(String, u16)> {
        match self {
            Self::PrologixEthernet { host, port, .. } => Some((host.clone(), *port)),
            Self::Vxi11Lan { host, .. } => Some((host.clone(), 111)),
            Self::LxiRaw { host, port, .. } => Some((host.clone(), *port)),
            Self::LxiVxi11 { host, .. } => Some((host.clone(), 111)),
            _ => None,
        }
    }

    /// Returns `true` if this endpoint communicates over a TCP/IP network link.
    pub fn is_network_endpoint(&self) -> bool {
        match self {
            Self::PrologixEthernet { .. }
            | Self::Vxi11Lan { .. }
            | Self::LxiRaw { .. }
            | Self::LxiVxi11 { .. } => true,
            Self::Visa { resource } => resource.trim().to_ascii_uppercase().starts_with("TCPIP"),
            Self::PrologixUsb { .. } | Self::Simulated { .. } => false,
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
                sad,
            } => {
                let p = match sad {
                    Some(s) => format!("{pad},{s}"),
                    None => pad.to_string(),
                };
                (host.clone(), interface.clone(), p)
            }
            Self::LxiRaw {
                host,
                port,
                terminator,
            } => (
                format!("{host}:{port}"),
                "lxi-raw".to_string(),
                terminator.short_label().to_string(),
            ),
            Self::LxiVxi11 { host, device } => (host.clone(), device.clone(), "LXI".to_string()),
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
                sad,
            } => match sad {
                Some(s) => format!("VXI-11 {host} ({interface}, PAD {pad}, SAD {s})"),
                None => format!("VXI-11 {host} ({interface}, PAD {pad})"),
            },
            Self::LxiRaw {
                host,
                port,
                terminator,
            } => format!("LXI Raw {host}:{port} ({})", terminator.short_label()),
            Self::LxiVxi11 { host, device } => format!("LXI VXI-11 {host} ({device})"),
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

    /// Canonicalizes this endpoint to a unique physical instrument address key for duplicate
    /// detection across all hardware transport backends.
    ///
    /// Returns `None` for independent `EndpointConfig::Simulated` endpoints or blank/unconfigured
    /// resource/host strings so different virtual instruments or unconfigured optional slots do
    /// not raise false duplicate conflicts.
    pub fn physical_endpoint_key(&self) -> Option<PhysicalEndpointKey> {
        let norm_host = |raw: &str| -> Option<String> {
            let trimmed = raw.trim().to_ascii_lowercase();
            if trimmed.is_empty() {
                return None;
            }
            // Strip `:port` only for non-IPv6 `host:port` strings (single colon).
            let host_only = if trimmed.matches(':').count() == 1 {
                trimmed
                    .rsplit_once(':')
                    .map(|(lhs, _)| lhs)
                    .unwrap_or(trimmed.as_str())
            } else {
                trimmed.as_str()
            };
            let normalized =
                if host_only == "localhost" || host_only == "[::1]" || host_only == "::1" {
                    "127.0.0.1".to_string()
                } else {
                    host_only.trim_matches(|c| c == '[' || c == ']').to_string()
                };
            if normalized.is_empty() {
                None
            } else {
                Some(normalized)
            }
        };

        match self {
            Self::Simulated { .. } => None,
            Self::PrologixEthernet {
                host,
                port,
                pad,
                sad,
            } => Some(PhysicalEndpointKey::PrologixEthernet {
                host: norm_host(host)?,
                port: *port,
                pad: *pad,
                sad: *sad,
            }),
            Self::PrologixUsb {
                port_name,
                pad,
                sad,
                ..
            } => {
                let port = port_name.trim().to_ascii_lowercase();
                if port.is_empty() {
                    return None;
                }
                Some(PhysicalEndpointKey::PrologixUsb {
                    port_name: port,
                    pad: *pad,
                    sad: *sad,
                })
            }
            Self::Vxi11Lan {
                host,
                interface,
                pad,
                sad,
            } => {
                let intf = interface.trim().to_ascii_lowercase();
                let interface = if intf.is_empty() {
                    "gpib0".to_string()
                } else {
                    intf
                };
                let norm_sad = sad.map(|s| crate::vxi11::normalize_gpib_sad(s).unwrap_or(s));
                Some(PhysicalEndpointKey::Vxi11Lan {
                    host: norm_host(host)?,
                    interface,
                    pad: *pad,
                    sad: norm_sad,
                })
            }
            Self::LxiRaw { host, port, .. } => Some(PhysicalEndpointKey::LxiRaw {
                host: norm_host(host)?,
                port: *port,
            }),
            Self::LxiVxi11 { host, device } => {
                let dev = device.trim().to_ascii_lowercase();
                let device = if dev.is_empty() {
                    "inst0".to_string()
                } else {
                    dev
                };
                Some(PhysicalEndpointKey::LxiVxi11 {
                    host: norm_host(host)?,
                    device,
                })
            }
            Self::Visa { resource } => {
                let trimmed = resource.trim();
                if trimmed.is_empty() {
                    return None;
                }
                let parts: Vec<String> = trimmed
                    .split("::")
                    .map(|p| p.trim().to_ascii_lowercase())
                    .filter(|p| !p.is_empty())
                    .collect();
                if parts.is_empty() {
                    return None;
                }
                let head = parts[0].as_str();
                if head.starts_with("gpib") && parts.len() >= 2 {
                    if let Ok(pad) = parts[1].parse::<u8>() {
                        let sad = parts.get(2).and_then(|s| s.parse::<u8>().ok());
                        return Some(PhysicalEndpointKey::LocalGpib {
                            board: head.to_string(),
                            pad,
                            sad,
                        });
                    }
                } else if head.starts_with("tcpip") && parts.len() >= 3 {
                    if let Some(host) = norm_host(&parts[1]) {
                        let third = parts[2].as_str();
                        if third.contains(',') {
                            let segs: Vec<&str> = third.split(',').collect();
                            if segs.len() >= 2 {
                                if let Ok(pad) = segs[1].trim().parse::<u8>() {
                                    let intf = segs[0].trim();
                                    let interface = if intf.is_empty() {
                                        "gpib0".to_string()
                                    } else {
                                        intf.to_string()
                                    };
                                    let sad = segs
                                        .get(2)
                                        .and_then(|s| s.trim().parse::<u8>().ok())
                                        .map(|s| crate::vxi11::normalize_gpib_sad(s).unwrap_or(s));
                                    return Some(PhysicalEndpointKey::Vxi11Lan {
                                        host,
                                        interface,
                                        pad,
                                        sad,
                                    });
                                }
                            }
                        } else if parts.get(3).is_some_and(|p| p == "socket") {
                            if let Ok(port) = third.parse::<u16>() {
                                return Some(PhysicalEndpointKey::LxiRaw { host, port });
                            }
                        } else if parts.get(3).map_or(true, |p| p == "instr") {
                            let device = if third.is_empty() {
                                "inst0".to_string()
                            } else {
                                third.to_string()
                            };
                            return Some(PhysicalEndpointKey::LxiVxi11 { host, device });
                        }
                    }
                }
                Some(PhysicalEndpointKey::VisaResource(parts.join("::")))
            }
        }
    }
}

/// Canonical physical endpoint identity used to detect duplicate instrument assignments
/// across Host VISA, Prologix Ethernet/USB, VXI-11 LAN, and LXI backends.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PhysicalEndpointKey {
    LocalGpib {
        board: String,
        pad: u8,
        sad: Option<u8>,
    },
    PrologixEthernet {
        host: String,
        port: u16,
        pad: u8,
        sad: Option<u8>,
    },
    PrologixUsb {
        port_name: String,
        pad: u8,
        sad: Option<u8>,
    },
    Vxi11Lan {
        host: String,
        interface: String,
        pad: u8,
        sad: Option<u8>,
    },
    LxiRaw {
        host: String,
        port: u16,
    },
    LxiVxi11 {
        host: String,
        device: String,
    },
    VisaResource(String),
}

/// Plain-English description of two instrument roles assigned to the same physical endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointConflict {
    pub first_role: String,
    pub second_role: String,
    pub address: String,
    pub message: String,
}

/// Detects duplicate physical endpoint assignments across a collection of `(role_label, endpoint)`
/// pairs. Independent `Simulated` endpoints and different GPIB PADs/SADs on a shared Prologix or
/// VXI-11 gateway are allowed.
pub fn detect_duplicate_endpoints<'a, I>(endpoints: I) -> Vec<EndpointConflict>
where
    I: IntoIterator<Item = (&'a str, &'a EndpointConfig)>,
{
    let mut seen: std::collections::HashMap<PhysicalEndpointKey, (String, String)> =
        std::collections::HashMap::new();
    let mut conflicts = Vec::new();
    for (role, ep) in endpoints {
        let Some(key) = ep.physical_endpoint_key() else {
            continue;
        };
        let summary = ep.bus_summary();
        if let Some((first_role, first_addr)) = seen.get(&key) {
            let address = if first_addr == &summary {
                summary
            } else {
                format!("{first_addr} / {summary}")
            };
            let message = format!(
                "Duplicate instrument connection endpoint: {first_role} and {role} are both assigned to {address}. Assign each physical instrument a distinct address before connecting or starting a run."
            );
            conflicts.push(EndpointConflict {
                first_role: first_role.clone(),
                second_role: role.to_string(),
                address,
                message,
            });
        } else {
            seen.insert(key, (role.to_string(), summary));
        }
    }
    conflicts
}

/// Validates that all provided `(role_label, endpoint)` pairs resolve to distinct physical
/// endpoints, returning a plain-English error naming every conflicting pair if duplicates exist.
pub fn validate_unique_endpoints<'a, I>(endpoints: I) -> Result<(), String>
where
    I: IntoIterator<Item = (&'a str, &'a EndpointConfig)>,
{
    let conflicts = detect_duplicate_endpoints(endpoints);
    if conflicts.is_empty() {
        Ok(())
    } else {
        Err(conflicts
            .into_iter()
            .map(|c| c.message)
            .collect::<Vec<_>>()
            .join("\n"))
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
    /// Allows verification, measurement, SMU, and thermal output sourcing (`OUT`, `OPER`, `STBY`,
    /// `EXTSENSE`, SCPI/TSP/DDC SMU & DMM measurement/source commands) up to downstream input
    /// limits, enforcing the ±42 V high-voltage interlock. NVM / calibration-write service
    /// commands are handled exclusively by separate service gate modes.
    VerificationOutput {
        #[serde(alias = "allow_hv_above_100v")]
        allow_hv_above_42v: bool,
    },
    /// Extended Calibration verification output routed to dedicated external standards
    /// (`Fluke 5790A` AC standard up to 1000 V AC, `Fluke 752A` divider, or external shunts),
    /// enforcing the ±42 V high-voltage interlock.
    ExtendedStandardOutput {
        #[serde(alias = "allow_hv_above_100v")]
        allow_hv_above_42v: bool,
    },
    /// Unlocked for a specific 5700A/5720A/5730A adjustment workflow after pre-backup.
    CalibrationUnlocked {
        #[serde(alias = "allow_hv_above_100v")]
        allow_hv_above_42v: bool,
    },
    /// Unlocked exclusively for HP/Agilent/Keysight 3458A external artifact adjustment
    /// (`CAL 0[,<code>]`, `CAL <10V>[,<code>]`, `CAL <10k>[,<code>]`, `CALSTR`).
    Meter3458AArtifactCalUnlocked,
    /// Unlocked exclusively for Datron / Wavetek 1281 Service Manual Selfcal & External
    /// Standard calibration (`ENBCAL SELF/EXT/OFF`, `*CAL?`, `ZERO?`, `CAL <value>`).
    MeterDatron1281CalUnlocked,
    /// Unlocked exclusively for password-authorized HP 3458A `U132` CalRAM restore
    /// (`MREAD`, `MWRITE`, `JSR`) via the staged Settings-RAM + Level-7 NMI procedure.
    Meter3458ACalRamWriteUnlocked,
    /// Interactive operator I/O debug console (`GPIB Command & Query Console`): intentionally
    /// ungated so operators can transmit arbitrary manual SCPI / IEEE-488 / vendor debug commands
    /// verbatim without command, unit-prefix, HV, or NVM gates. Automated workflows remain gated.
    InteractiveConsole {
        #[serde(alias = "allow_hv_above_100v")]
        allow_hv_above_42v: bool,
    },
    /// Independent low-voltage resistance bridge measurement mode (e.g. MIL 6010B DCC Bridge).
    /// Bridge sessions are independent of calibrator HV / reference DMM interlocks; permits only
    /// bridge measurement and configuration commands (`Q`, `S`, `L`, `R`, `K`, `U`, `I`, `T`,
    /// `A`, `B`, `M`, `J`, `Y`, `Z`, `X`, `H`, `E`, `W`, `V`, `O`).
    BridgeMeasurement,
}

impl std::fmt::Display for WriteGateMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReadOnly => write!(f, "Read-Only"),
            Self::VerificationOutput { .. } => write!(f, "Verification"),
            Self::ExtendedStandardOutput { .. } => write!(f, "Extended Verification"),
            Self::CalibrationUnlocked { .. } => write!(f, "Calibration/Adjustment"),
            Self::Meter3458AArtifactCalUnlocked => write!(f, "3458A Artifact Calibration"),
            Self::MeterDatron1281CalUnlocked => write!(f, "1281 Calibration"),
            Self::Meter3458ACalRamWriteUnlocked => write!(f, "3458A CalRAM Write"),
            Self::InteractiveConsole { .. } => write!(f, "Interactive Console"),
            Self::BridgeMeasurement => write!(f, "Bridge Measurement"),
        }
    }
}

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("VISA runtime not available or failed to open: {0}")]
    VisaUnavailable(String),
    #[error("command guard refused `{cmd}` in {mode} mode: {reason}")]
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
    #[error("VXI-11 {op} failed: {code}")]
    Vxi11 { op: String, code: Vxi11ErrorCode },
    #[error("SICL/LAN {op} failed (error code {code})")]
    SiclLan { op: String, code: i32 },
    #[error("I/O or gateway error: {0}")]
    Io(String),
}

/// Returns `true` when an error message describes an OS-level network / TCP / socket / LAN
/// transport failure (connection reset/refused/aborted, broken pipe, unreachable host/network,
/// unexpected EOF, Winsock `os error 100xx`, POSIX `ECONNRESET`/`ETIMEDOUT`/etc.).
pub fn is_network_os_error_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    const NEEDLES: &[&str] = &[
        "os error 10050", // WSAENETDOWN
        "os error 10051", // WSAENETUNREACH
        "os error 10052", // WSAENETRESET
        "os error 10053", // WSAECONNABORTED
        "os error 10054", // WSAECONNRESET
        "os error 10057", // WSAENOTCONN
        "os error 10060", // WSAETIMEDOUT
        "os error 10061", // WSAECONNREFUSED
        "os error 10064", // WSAEHOSTDOWN
        "os error 10065", // WSAEHOSTUNREACH
        "os error 11001", // WSAHOST_NOT_FOUND
        "connection reset",
        "connection refused",
        "connection aborted",
        "broken pipe",
        "network is unreachable",
        "network unreachable",
        "host is unreachable",
        "host unreachable",
        "no route to host",
        "network is down",
        "software caused connection abort",
        "forcibly closed by the remote host",
        "unexpected end of file",
        "unexpected eof",
        "failed to fill whole buffer",
        "socket is not connected",
        "transport endpoint is not connected",
        "tcp connect",
        "econnreset",
        "econnrefused",
        "econnaborted",
        "enetunreach",
        "ehostunreach",
        "enetdown",
        "epipe",
    ];
    NEEDLES.iter().any(|n| lower.contains(n))
}

/// Returns `true` when an error message describes a socket or GPIB read timeout.
pub fn is_timeout_error_message(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("socket timeout")
        || lower.contains("read_to_eoi")
        || lower.contains("timed out")
        || lower.contains("timeout after")
}

impl TransportError {
    /// Returns `true` when this transport error indicates an OS-level network link loss.
    pub fn is_network_os_error(&self) -> bool {
        match self {
            Self::Io(s) => is_network_os_error_message(s),
            Self::RpcProcUnavailable(_) | Self::SiclLan { .. } => true,
            Self::Vxi11 { op, .. } => is_network_os_error_message(op),
            _ => false,
        }
    }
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
    /// Reads the IEEE-488.1 Status Byte (Serial Poll) using an explicit I/O timeout matching
    /// the caller's read/write timeout budget rather than a short fixed connect timeout.
    fn read_stb_with_timeout(&mut self, _timeout: Duration) -> Result<u8, TransportError> {
        self.read_stb()
    }
    fn clear(&mut self) -> Result<(), TransportError>;
    /// Issues IEEE-488 Go-To-Local (`GTL`) so the physical front panel unlocks from `REM`.
    fn go_local(&mut self) -> Result<(), TransportError> {
        Ok(())
    }
    /// Attaches or clears an optional dynamic downstream [`ProtectionEnvelope`] enforced on
    /// outgoing Fluke `OUT` and Datron R2D2 commands.
    fn set_protection_envelope(&mut self, _envelope: Option<ProtectionEnvelope>) {}
}

#[cfg(test)]
mod path_tests {
    use super::{clean_windows_verbatim_path, EndpointConfig, LxiTerminator};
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

    #[test]
    fn lxi_endpoint_serde_defaults_are_backward_compatible() {
        let raw_min = r#"{"backend":"lxi_raw","host":"192.0.2.10"}"#;
        let ep_raw: EndpointConfig = serde_json::from_str(raw_min).unwrap();
        assert_eq!(
            ep_raw,
            EndpointConfig::LxiRaw {
                host: "192.0.2.10".to_string(),
                port: 5025,
                terminator: LxiTerminator::Lf,
            }
        );

        let vxi_min = r#"{"backend":"lxi_vxi11","host":"192.0.2.11"}"#;
        let ep_vxi: EndpointConfig = serde_json::from_str(vxi_min).unwrap();
        assert_eq!(
            ep_vxi,
            EndpointConfig::LxiVxi11 {
                host: "192.0.2.11".to_string(),
                device: "inst0".to_string(),
            }
        );
    }

    #[test]
    fn duplicate_endpoint_detection_visa_normalization_and_sad() {
        use super::{detect_duplicate_endpoints, validate_unique_endpoints};

        let a = EndpointConfig::Visa {
            resource: "GPIB1::22::INSTR".to_string(),
        };
        let b = EndpointConfig::Visa {
            resource: "  gpib1 :: 22 :: instr  ".to_string(),
        };
        let c = EndpointConfig::Visa {
            resource: "GPIB1::22".to_string(),
        };
        let d = EndpointConfig::Visa {
            resource: "GPIB1::22::96::INSTR".to_string(),
        };
        let e = EndpointConfig::Visa {
            resource: "GPIB1::22::97::INSTR".to_string(),
        };

        let conflicts = detect_duplicate_endpoints([("Calibrator", &a), ("Reference Meter", &b)]);
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].first_role, "Calibrator");
        assert_eq!(conflicts[0].second_role, "Reference Meter");
        assert!(conflicts[0].message.contains("Calibrator"));
        assert!(conflicts[0].message.contains("Reference Meter"));

        assert!(validate_unique_endpoints([("Calibrator", &a), ("Reference Meter", &c)]).is_err());
        assert!(validate_unique_endpoints([("Slot 1", &d), ("Slot 2", &e)]).is_ok());

        let usb1 = EndpointConfig::Visa {
            resource: "USB0::0x0957::0x0607::MY00000001::INSTR".to_string(),
        };
        let usb2 = EndpointConfig::Visa {
            resource: " usb0::0x0957::0x0607::my00000001::instr ".to_string(),
        };
        assert!(validate_unique_endpoints([("SMU 1", &usb1), ("SMU 2", &usb2)]).is_err());
    }

    #[test]
    fn duplicate_endpoint_detection_prologix_ethernet_and_usb() {
        use super::validate_unique_endpoints;

        let eth_a = EndpointConfig::PrologixEthernet {
            host: "192.0.2.10".to_string(),
            port: 1234,
            pad: 22,
            sad: None,
        };
        let eth_b = EndpointConfig::PrologixEthernet {
            host: " 192.0.2.10 ".to_string(),
            port: 1234,
            pad: 22,
            sad: None,
        };
        let eth_diff_pad = EndpointConfig::PrologixEthernet {
            host: "192.0.2.10".to_string(),
            port: 1234,
            pad: 4,
            sad: None,
        };
        let eth_diff_sad = EndpointConfig::PrologixEthernet {
            host: "192.0.2.10".to_string(),
            port: 1234,
            pad: 22,
            sad: Some(96),
        };
        assert!(validate_unique_endpoints([("Cal", &eth_a), ("DMM", &eth_b)]).is_err());
        assert!(validate_unique_endpoints([("Cal", &eth_a), ("DMM", &eth_diff_pad)]).is_ok());
        assert!(validate_unique_endpoints([("Cal", &eth_a), ("DMM", &eth_diff_sad)]).is_ok());

        let usb_a = EndpointConfig::PrologixUsb {
            port_name: "COM4".to_string(),
            baud_rate: 115_200,
            pad: 22,
            sad: None,
        };
        let usb_b = EndpointConfig::PrologixUsb {
            port_name: " com4 ".to_string(),
            baud_rate: 9_600,
            pad: 22,
            sad: None,
        };
        let usb_diff_pad = EndpointConfig::PrologixUsb {
            port_name: "COM4".to_string(),
            baud_rate: 115_200,
            pad: 16,
            sad: None,
        };
        assert!(validate_unique_endpoints([("Cal", &usb_a), ("DMM", &usb_b)]).is_err());
        assert!(validate_unique_endpoints([("Cal", &usb_a), ("DMM", &usb_diff_pad)]).is_ok());
    }

    #[test]
    fn duplicate_endpoint_detection_vxi11_lxi_and_simulated() {
        use super::validate_unique_endpoints;

        let vxi_a = EndpointConfig::Vxi11Lan {
            host: "192.0.2.12".to_string(),
            interface: "gpib0".to_string(),
            pad: 22,
            sad: None,
        };
        let vxi_b = EndpointConfig::Vxi11Lan {
            host: "192.0.2.12".to_string(),
            interface: "GPIB0".to_string(),
            pad: 22,
            sad: None,
        };
        let vxi_diff_pad = EndpointConfig::Vxi11Lan {
            host: "192.0.2.12".to_string(),
            interface: "gpib0".to_string(),
            pad: 20,
            sad: None,
        };
        let vxi_sad_0 = EndpointConfig::Vxi11Lan {
            host: "192.0.2.12".to_string(),
            interface: "gpib0".to_string(),
            pad: 22,
            sad: Some(0),
        };
        let vxi_sad_96 = EndpointConfig::Vxi11Lan {
            host: "192.0.2.12".to_string(),
            interface: "gpib0".to_string(),
            pad: 22,
            sad: Some(96),
        };
        let visa_vxi = EndpointConfig::Visa {
            resource: "TCPIP0::192.0.2.12::gpib0,22::INSTR".to_string(),
        };
        assert!(validate_unique_endpoints([("Slot 1", &vxi_a), ("Slot 2", &vxi_b)]).is_err());
        assert!(validate_unique_endpoints([("Cal", &vxi_a), ("DMM", &vxi_diff_pad)]).is_ok());
        assert!(validate_unique_endpoints([("Cal", &vxi_a), ("DMM", &vxi_sad_0)]).is_ok());
        assert!(
            validate_unique_endpoints([("Slot 1", &vxi_sad_0), ("Slot 2", &vxi_sad_96)]).is_err()
        );
        assert!(validate_unique_endpoints([("Slot 1", &vxi_a), ("Slot 2", &visa_vxi)]).is_err());

        let vxi_legacy: EndpointConfig = serde_json::from_str(
            r#"{"backend":"vxi11_lan","host":"192.0.2.12","interface":"gpib0","pad":22}"#,
        )
        .unwrap();
        assert_eq!(vxi_legacy, vxi_a);

        let lxi_raw_a = EndpointConfig::LxiRaw {
            host: "192.0.2.20".to_string(),
            port: 5025,
            terminator: LxiTerminator::Lf,
        };
        let lxi_raw_b = EndpointConfig::LxiRaw {
            host: "192.0.2.20".to_string(),
            port: 5025,
            terminator: LxiTerminator::CrLf,
        };
        let lxi_raw_other_port = EndpointConfig::LxiRaw {
            host: "192.0.2.20".to_string(),
            port: 5026,
            terminator: LxiTerminator::Lf,
        };
        assert!(validate_unique_endpoints([("SMU 1", &lxi_raw_a), ("SMU 2", &lxi_raw_b)]).is_err());
        assert!(
            validate_unique_endpoints([("SMU 1", &lxi_raw_a), ("SMU 2", &lxi_raw_other_port)])
                .is_ok()
        );

        let sim_a = EndpointConfig::Simulated {
            profile: "hp3458a_ref".to_string(),
            pad: 22,
        };
        let sim_b = EndpointConfig::Simulated {
            profile: "hp3458a_good".to_string(),
            pad: 22,
        };
        assert!(validate_unique_endpoints([("Slot 1", &sim_a), ("Slot 2", &sim_b)]).is_ok());
    }
}
