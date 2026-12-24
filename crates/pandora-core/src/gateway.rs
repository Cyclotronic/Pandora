//! Core **Pandora Gateway Workbench** (`Pandora-Gateway`) engine, simulator, journaling,
//! and background worker.
//!
//! Designed around an extensible multi-gateway profile abstraction (`GatewayProfileKind`)
//! with **Agilent / Keysight E5810A** as the initial full-featured profile (portable VXI-11,
//! VXI-11.2 GPIB interface controls, opt-in E5810A extensions, isolated SICL-LAN backend,
//! RS-232 serial terminal, and non-mutating HTTP/XML health/configuration management).

use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use pandora_transport::{
    apply_e5810a_lan_config, fetch_e5810a_running_config, model_e5810a_t1_quantization,
    poll_e5810a_health_readonly, resolve_app_path, BusMonitor, CapabilityEvidence,
    E5810AConfigAction, E5810AHealthSnapshot, E5810ALanConfig, E5810APackedBusStatus, E5810AVxi11,
    GatewayCapabilityEntry, GatewayProfileKind, GpibSession, SerialBaudRate, SerialDataBits,
    SerialFlowControl, SerialParity, SerialStopBits, SiclLanSession, Vxi11BusStatusSelector,
    Vxi11InterfaceSession, Vxi11Session, SICL_MODEM_DTR, SICL_MODEM_RTS,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Default settings filename for `Pandora-Gateway`.
pub const GATEWAY_CONFIG_FILENAME: &str = "Pandora-Gateway.local.json";

/// Maximum journal entries retained in memory.
pub const MAX_GATEWAY_JOURNAL_ENTRIES: usize = 2000;

/// Named gateway connection profile persisted in `Pandora-Gateway.local.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayProfileConfig {
    pub name: String,
    pub profile_kind: GatewayProfileKind,
    pub host: String,
    pub http_port: u16,
    pub gpib_interface: String,
    pub serial_interface: String,
    pub timeout_ms: u64,
    pub simulated: bool,
    pub opt_in_e5810a_extensions: bool,
    pub opt_in_sicl_lan: bool,
    pub health_poll_interval_s: u32,
}

impl Default for GatewayProfileConfig {
    fn default() -> Self {
        Self {
            name: "Bench E5810A (Simulated)".to_string(),
            profile_kind: GatewayProfileKind::AgilentE5810A,
            host: "192.0.2.10".to_string(),
            http_port: 80,
            gpib_interface: "gpib0".to_string(),
            serial_interface: "COM1".to_string(),
            timeout_ms: 3000,
            simulated: true,
            opt_in_e5810a_extensions: true,
            opt_in_sicl_lan: true,
            health_poll_interval_s: 15,
        }
    }
}

/// Top-level persisted workbench configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GatewayWorkbenchConfig {
    pub active_profile_idx: usize,
    pub profiles: Vec<GatewayProfileConfig>,
    pub dark_theme: bool,
    pub ui_zoom: f32,
}

impl Default for GatewayWorkbenchConfig {
    fn default() -> Self {
        Self {
            active_profile_idx: 0,
            profiles: vec![
                GatewayProfileConfig::default(),
                GatewayProfileConfig {
                    name: "Standard VXI-11 Gateway".to_string(),
                    profile_kind: GatewayProfileKind::StandardVxi11,
                    host: "192.0.2.20".to_string(),
                    http_port: 80,
                    gpib_interface: "gpib0".to_string(),
                    serial_interface: "COM1".to_string(),
                    timeout_ms: 3000,
                    simulated: false,
                    opt_in_e5810a_extensions: false,
                    opt_in_sicl_lan: false,
                    health_poll_interval_s: 30,
                },
            ],
            dark_theme: true,
            ui_zoom: 1.0,
        }
    }
}

impl GatewayWorkbenchConfig {
    pub fn active_profile(&self) -> &GatewayProfileConfig {
        self.profiles
            .get(self.active_profile_idx)
            .or_else(|| self.profiles.first())
            .expect("at least one gateway profile")
    }

    pub fn active_profile_mut(&mut self) -> &mut GatewayProfileConfig {
        if self.profiles.is_empty() {
            self.profiles.push(GatewayProfileConfig::default());
        }
        if self.active_profile_idx >= self.profiles.len() {
            self.active_profile_idx = 0;
        }
        &mut self.profiles[self.active_profile_idx]
    }
}

/// Loads `GatewayWorkbenchConfig` from JSON, falling back to defaults if absent/invalid.
pub fn load_gateway_config(path: Option<&Path>) -> GatewayWorkbenchConfig {
    let target = path
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| resolve_app_path(Path::new(GATEWAY_CONFIG_FILENAME)));
    if let Ok(text) = std::fs::read_to_string(&target) {
        if let Ok(mut cfg) = serde_json::from_str::<GatewayWorkbenchConfig>(&text) {
            if cfg.profiles.is_empty() {
                cfg.profiles.push(GatewayProfileConfig::default());
            }
            if cfg.active_profile_idx >= cfg.profiles.len() {
                cfg.active_profile_idx = 0;
            }
            return cfg;
        }
    }
    GatewayWorkbenchConfig::default()
}

/// Saves `GatewayWorkbenchConfig` atomically to JSON.
pub fn save_gateway_config(
    cfg: &GatewayWorkbenchConfig,
    path: Option<&Path>,
) -> Result<std::path::PathBuf, String> {
    let target = path
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| resolve_app_path(Path::new(GATEWAY_CONFIG_FILENAME)));
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    std::fs::write(&target, json)
        .map_err(|e| format!("Failed writing {}: {e}", target.display()))?;
    Ok(target)
}

/// Explicit error classification separating transport, VXI-11, SICL-LAN, and instrument faults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GatewayErrorCategory {
    None,
    Transport,
    Vxi11,
    SiclLan,
    Instrument,
    HttpManagement,
    Configuration,
}

/// Line termination appended to outgoing text payloads in the I/O console.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum IoTermination {
    #[default]
    Lf,
    CrLf,
    None,
}

impl IoTermination {
    pub const fn bytes(self) -> &'static [u8] {
        match self {
            Self::Lf => b"\n",
            Self::CrLf => b"\r\n",
            Self::None => b"",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF (\\n)",
            Self::CrLf => "CRLF (\\r\\n)",
            Self::None => "None",
        }
    }
}

/// Explicit GPIB address (`PAD` 0..=30, optional `SAD` 96..=126).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GpibAddress {
    pub pad: u8,
    pub sad: Option<u8>,
}

impl GpibAddress {
    pub fn vxi11_device_name(self, interface: &str) -> String {
        match self.sad {
            Some(sad) => format!("{},{},{}", interface, self.pad, sad),
            None => format!("{},{}", interface, self.pad),
        }
    }

    pub fn display_label(self) -> String {
        match self.sad {
            Some(sad) => format!("PAD {}, SAD {}", self.pad, sad),
            None => format!("PAD {}", self.pad),
        }
    }
}

/// Result of explicit NDAC listener discovery and optional documented-command identification.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiscoveredGpibDevice {
    pub address: GpibAddress,
    /// True if NDAC asserted during bus presence probe (independent of any ID query).
    pub ndac_present: bool,
    pub id_command_used: Option<String>,
    pub id_reply: Option<String>,
    pub error: Option<String>,
}

/// Snapshot of GPIB bus control/status lines.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GpibBusSnapshot {
    pub collected_at_utc: Option<DateTime<Utc>>,
    pub srq: bool,
    pub ndac: bool,
    pub ren: bool,
    pub cic: bool,
    pub talker: bool,
    pub listener: bool,
    pub controller_addr: Option<u8>,
    pub packed_raw: Option<u16>,
    pub source: String,
}

/// Typed VXI-11.2 GPIB interface operation with explicit bus-wide warning metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpibInterfaceOp {
    PulseIfc,
    SetRen(bool),
    SetAtn(bool),
    SetBusAddress(u8),
    PassControl(u8),
    SendCommandByte(u8),
}

impl GpibInterfaceOp {
    pub const fn is_bus_wide_disruptive(self) -> bool {
        matches!(
            self,
            Self::PulseIfc | Self::PassControl(_) | Self::SetAtn(true) | Self::SendCommandByte(_)
        )
    }

    pub const fn warning_text(self) -> &'static str {
        match self {
            Self::PulseIfc => {
                "Bus-wide effect: IFC resets GPIB talker/listener state across ALL instruments on the bus."
            }
            Self::SetRen(_) => {
                "Bus-wide effect: Toggling REN affects remote/local state for all listening instruments."
            }
            Self::SetAtn(_) => {
                "Bus-wide effect: Direct ATN assertion places the entire GPIB bus into command mode."
            }
            Self::SetBusAddress(_) => {
                "Interface effect: Changes the gateway controller primary GPIB address."
            }
            Self::PassControl(_) => {
                "Bus-wide effect: Transfers Controller-In-Charge (CIC) authority to another GPIB device."
            }
            Self::SendCommandByte(_) => {
                "Bus-wide effect: Sends a raw IEEE-488 multiline command byte with ATN asserted."
            }
        }
    }
}

/// Device-level I/O console operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstrumentIoOp {
    Write {
        payload: Vec<u8>,
        termination: IoTermination,
    },
    Read {
        max_bytes: usize,
    },
    Query {
        payload: Vec<u8>,
        termination: IoTermination,
        max_bytes: usize,
    },
    ReadStb,
    Trigger,
    Clear,
    Local,
    Remote,
    Lock {
        exclusive: bool,
    },
    Unlock,
    AttemptAbort,
}

/// Result of a single I/O console transfer, preserving partial replies on timeout.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IoTransferResult {
    pub timestamp_utc: DateTime<Utc>,
    pub address: GpibAddress,
    pub operation: String,
    pub tx_bytes: Vec<u8>,
    pub rx_bytes: Vec<u8>,
    pub decoded_text: String,
    pub hex_dump: String,
    pub partial_reply: bool,
    pub status_byte: Option<u8>,
    pub duration_ms: f64,
    pub error_category: GatewayErrorCategory,
    pub error_detail: Option<String>,
}

/// Opt-in Agilent E5810A VXI-11 extension + isolated SICL-LAN advanced state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct E5810AAdvancedState {
    pub session_type: String,
    pub interface_type: String,
    pub logical_unit: Option<u32>,
    pub driver_version: String,
    pub supported_hints: Option<u32>,
    pub transfer_hint: u32,
    pub gpib_buffer_size: Option<u32>,
    pub packed_bus_status: Option<u16>,
    pub sicl_connected: bool,
    pub parallel_poll_byte: Option<u8>,
    pub local_lockout_active: bool,
    /// Operator-requested T1 delay in nanoseconds (kept separate from quantized readback).
    pub t1_requested_ns: u16,
    /// Quantized hardware step code returned by E5810A T1 timing.
    pub t1_quantized_code: Option<u8>,
    /// Actual quantized T1 readback in nanoseconds (NEVER auto-reapplied).
    pub t1_readback_ns: Option<u16>,
    pub last_note: String,
}

impl Default for E5810AAdvancedState {
    fn default() -> Self {
        Self {
            session_type: "Unknown".to_string(),
            interface_type: "Unknown".to_string(),
            logical_unit: None,
            driver_version: "Unknown".to_string(),
            supported_hints: None,
            transfer_hint: 0,
            gpib_buffer_size: None,
            packed_bus_status: None,
            sicl_connected: false,
            parallel_poll_byte: None,
            local_lockout_active: false,
            t1_requested_ns: 500,
            t1_quantized_code: None,
            t1_readback_ns: None,
            last_note: "Opt-in E5810A profile idle.".to_string(),
        }
    }
}

/// State of the E5810A external RS-232 port (`COM1` / `COM1,488`) over SICL-LAN.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SerialTerminalState {
    pub interface_name: String,
    pub connected: bool,
    pub baud: u32,
    pub parity: String,
    pub data_bits: u8,
    pub stop_bits: u8,
    pub flow_control: String,
    pub rts: bool,
    pub dtr: bool,
    pub dcd: bool,
    pub dsr: bool,
    pub cts: bool,
    pub ri: bool,
    pub rx_log: Vec<String>,
    pub last_status_note: String,
}

impl Default for SerialTerminalState {
    fn default() -> Self {
        Self {
            interface_name: "COM1".to_string(),
            connected: false,
            baud: 9600,
            parity: "NONE".to_string(),
            data_bits: 8,
            stop_bits: 1,
            flow_control: "NONE".to_string(),
            rts: true,
            dtr: true,
            dcd: false,
            dsr: true,
            cts: true,
            ri: false,
            rx_log: Vec::new(),
            last_status_note: "Non-mutating serial status refresh (selectors 9/99 never polled)."
                .to_string(),
        }
    }
}

/// Timestamped availability & temperature sample for Gateway Health graphing.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HealthHistorySample {
    pub timestamp_utc: DateTime<Utc>,
    pub elapsed_s: f64,
    pub reachable: bool,
    pub temperature_c: Option<f64>,
    pub latency_ms: f64,
    /// True if a collection gap preceded this sample (missed poll window or previous failure).
    pub gap_before: bool,
}

/// Journal entry for every utility transfer, timing, error, and capability check.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GatewayJournalEntry {
    pub seq: u64,
    pub timestamp_utc: DateTime<Utc>,
    pub category: String,
    pub target: String,
    pub summary: String,
    pub duration_ms: f64,
    pub error_category: GatewayErrorCategory,
    pub error_detail: Option<String>,
}

/// Connection & portmapper resolution overview state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GatewayConnectionOverview {
    pub connected: bool,
    pub simulated: bool,
    pub profile_kind: GatewayProfileKind,
    pub host: String,
    pub vxi11_core_port: Option<u16>,
    pub vxi11_abort_port: Option<u16>,
    pub sicl_lan_port: Option<u16>,
    pub gateway_identity: String,
    pub firmware_revision: String,
    pub gpib_interface: String,
    pub serial_interface: String,
    pub upnp_required: bool,
    pub status_message: String,
}

/// Prevents browser reconnects or retried HTTP requests from replaying instrument writes.
#[derive(Debug, Default)]
pub struct WriteIdempotencyGuard {
    seen_tokens: VecDeque<String>,
    max_tokens: usize,
}

impl WriteIdempotencyGuard {
    pub fn new(max_tokens: usize) -> Self {
        Self {
            seen_tokens: VecDeque::new(),
            max_tokens: max_tokens.max(16),
        }
    }

    /// Returns `Ok(())` on first sight of `token`, or `Err(...)` if the token was already executed
    /// or empty.
    pub fn check_and_record(&mut self, token: &str) -> Result<(), String> {
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Err(
                "Missing idempotency token (X-Pandora-Request-Id); refusing mutating write.".into(),
            );
        }
        if self.seen_tokens.iter().any(|t| t == trimmed) {
            return Err(format!(
                "Duplicate request token '{trimmed}'; blocked replay of instrument write."
            ));
        }
        self.seen_tokens.push_back(trimmed.to_string());
        while self.seen_tokens.len() > self.max_tokens {
            self.seen_tokens.pop_front();
        }
        Ok(())
    }
}

/// Formats raw bytes as a clean hex + ASCII dump for the I/O console.
pub fn format_hex_dump(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "(empty)".to_string();
    }
    let mut lines = Vec::new();
    for (idx, chunk) in bytes.chunks(16).enumerate() {
        let offset = idx * 16;
        let hex_part: String = chunk
            .iter()
            .map(|b| format!("{:02X}", b))
            .collect::<Vec<_>>()
            .join(" ");
        let ascii_part: String = chunk
            .iter()
            .map(|&b| {
                if (0x20..=0x7E).contains(&b) {
                    b as char
                } else {
                    '.'
                }
            })
            .collect();
        lines.push(format!("{offset:04X}: {hex_part:<47}  |{ascii_part}|"));
    }
    lines.join("\n")
}

/// Parses a hex byte string (e.g. `"2A 49 44 4E 3F 0A"` or `"2A49444E3F"`) into bytes.
pub fn parse_hex_input(input: &str) -> Result<Vec<u8>, String> {
    let cleaned: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && *c != ',' && *c != ':')
        .collect();
    if cleaned.len() % 2 != 0 {
        return Err("Hex payload must contain an even number of hex digits".into());
    }
    let mut out = Vec::with_capacity(cleaned.len() / 2);
    for pair in cleaned.as_bytes().chunks(2) {
        let s = std::str::from_utf8(pair).map_err(|e| e.to_string())?;
        let val = u8::from_str_radix(s, 16).map_err(|e| format!("Invalid hex '{s}': {e}"))?;
        out.push(val);
    }
    Ok(out)
}

/// Redacts IP/host strings in freeform text when exporting with identity redaction enabled.
fn redact_text(s: &str, host: &str) -> String {
    if host.is_empty() || host == "192.0.2.10" {
        return s.to_string();
    }
    s.replace(host, "192.0.2.10")
}

/// Exports the diagnostics journal as JSON, optionally redacting gateway identity.
pub fn export_journal_json(
    entries: &[GatewayJournalEntry],
    host: &str,
    redact_identity: bool,
) -> Result<String, String> {
    if !redact_identity {
        return serde_json::to_string_pretty(entries).map_err(|e| e.to_string());
    }
    let redacted: Vec<GatewayJournalEntry> = entries
        .iter()
        .map(|e| {
            let mut copy = e.clone();
            copy.target = redact_text(&copy.target, host);
            copy.summary = redact_text(&copy.summary, host);
            copy.error_detail = copy.error_detail.map(|d| redact_text(&d, host));
            copy
        })
        .collect();
    serde_json::to_string_pretty(&redacted).map_err(|e| e.to_string())
}

/// Exports the diagnostics journal as CSV, optionally redacting gateway identity.
pub fn export_journal_csv(
    entries: &[GatewayJournalEntry],
    host: &str,
    redact_identity: bool,
) -> String {
    let mut out = String::from(
        "seq,timestamp_utc,category,target,summary,duration_ms,error_category,error_detail\n",
    );
    for e in entries {
        let target = if redact_identity {
            redact_text(&e.target, host)
        } else {
            e.target.clone()
        };
        let summary = if redact_identity {
            redact_text(&e.summary, host)
        } else {
            e.summary.clone()
        };
        let err = e
            .error_detail
            .as_deref()
            .map(|d| {
                if redact_identity {
                    redact_text(d, host)
                } else {
                    d.to_string()
                }
            })
            .unwrap_or_default();
        let esc = |v: &str| format!("\"{}\"", v.replace('"', "\"\""));
        out.push_str(&format!(
            "{},{},{},{},{},{:.2},{:?},{}\n",
            e.seq,
            e.timestamp_utc.to_rfc3339(),
            esc(&e.category),
            esc(&target),
            esc(&summary),
            e.duration_ms,
            e.error_category,
            esc(&err)
        ));
    }
    out
}

/// Exports a human-readable Markdown diagnostics & capability report.
pub fn export_workbench_report_md(
    overview: &GatewayConnectionOverview,
    health: Option<&E5810AHealthSnapshot>,
    capabilities: &[GatewayCapabilityEntry],
    entries: &[GatewayJournalEntry],
    redact_identity: bool,
) -> String {
    let host_shown = if redact_identity {
        "192.0.2.10 (redacted)"
    } else {
        overview.host.as_str()
    };
    let mut md = String::new();
    md.push_str("# Pandora Gateway Workbench Report\n\n");
    md.push_str(&format!(
        "- **Generated (UTC)**: {}\n",
        Utc::now().to_rfc3339()
    ));
    md.push_str(&format!(
        "- **Profile**: {}\n",
        overview.profile_kind.display_name()
    ));
    md.push_str(&format!("- **Host**: `{}`\n", host_shown));
    md.push_str(&format!("- **Simulated**: `{}`\n", overview.simulated));
    md.push_str(&format!(
        "- **Firmware**: `{}`\n\n",
        overview.firmware_revision
    ));

    if let Some(h) = health {
        let h_eff = if redact_identity {
            h.redacted()
        } else {
            h.clone()
        };
        md.push_str("## Health Snapshot\n\n");
        md.push_str(&format!("- **Reachable**: `{}`\n", h_eff.reachable));
        md.push_str(&format!(
            "- **Temperature**: {}\n",
            h_eff
                .temperature_c
                .map(|t| format!("{t:.1} C"))
                .unwrap_or_else(|| "N/A".into())
        ));
        md.push_str(&format!(
            "- **Uptime (coarse XML)**: {}\n",
            h_eff
                .uptime_hours_coarse
                .map(|u| format!("{u} h"))
                .unwrap_or_else(|| "N/A".into())
        ));
        md.push_str(&format!(
            "- **UPnP Guidance**: {}\n\n",
            h_eff.upnp_guidance()
        ));
    }

    md.push_str("## Capability Provenance\n\n");
    md.push_str("| ID | Name | Backend | Evidence |\n|---|---|---|---|\n");
    for cap in capabilities {
        md.push_str(&format!(
            "| `{}` | {} | {:?} | {:?} |\n",
            cap.id, cap.name, cap.backend, cap.evidence
        ));
    }
    md.push_str(&format!(
        "\n## Journal Summary ({} entries)\n\n",
        entries.len()
    ));
    for e in entries.iter().rev().take(25) {
        let summary = if redact_identity {
            redact_text(&e.summary, &overview.host)
        } else {
            e.summary.clone()
        };
        md.push_str(&format!(
            "- `{}` [{}] {}: {} ({:.1} ms)\n",
            e.timestamp_utc.format("%H:%M:%S"),
            e.category,
            if redact_identity {
                redact_text(&e.target, &overview.host)
            } else {
                e.target.clone()
            },
            summary,
            e.duration_ms
        ));
    }
    md
}

/// Deterministic simulated Agilent E5810A + GPIB bench for offline operation & CI tests.
#[derive(Debug, Clone)]
pub struct SimGatewayState {
    pub host: String,
    pub firmware: String,
    pub controller_addr: u8,
    pub ren: bool,
    pub atn: bool,
    pub srq: bool,
    pub locked: bool,
    pub local_lockout: bool,
    pub transfer_hint: u32,
    pub gpib_buffer_size: u32,
    pub t1_requested_ns: u16,
    pub t1_quantized_code: u8,
    pub t1_readback_ns: u16,
    pub temperature_c: f64,
    pub poll_count: u64,
    pub lan_config: E5810ALanConfig,
    pub serial_state: SerialTerminalState,
    /// Simulated attached instruments: `PAD -> (expected_id_cmd, id_reply, stb)`.
    pub devices: BTreeMap<u8, (String, String, u8)>,
}

impl Default for SimGatewayState {
    fn default() -> Self {
        let mut devices = BTreeMap::new();
        devices.insert(1, ("ID?".to_string(), "HP3458A".to_string(), 0x10));
        devices.insert(
            5,
            (
                "*IDN?".to_string(),
                "FLUKE,5720A,SIM0001,1.3+".to_string(),
                0x00,
            ),
        );
        devices.insert(
            16,
            (
                "*IDN?".to_string(),
                "KEITHLEY INSTRUMENTS INC.,MODEL 2002,SIM0002,A09".to_string(),
                0x40,
            ),
        );
        let (code, rb) = model_e5810a_t1_quantization(500);
        Self {
            host: "192.0.2.10".to_string(),
            firmware: "A.01.10".to_string(),
            controller_addr: 21,
            ren: true,
            atn: false,
            srq: false,
            locked: false,
            local_lockout: false,
            transfer_hint: 1,
            gpib_buffer_size: 4096,
            t1_requested_ns: 500,
            t1_quantized_code: code,
            t1_readback_ns: rb,
            temperature_c: 36.4,
            poll_count: 0,
            lan_config: E5810ALanConfig::default(),
            serial_state: SerialTerminalState {
                connected: true,
                ..SerialTerminalState::default()
            },
            devices,
        }
    }
}

impl SimGatewayState {
    pub fn bus_snapshot(&self) -> GpibBusSnapshot {
        let mut raw = 0u16;
        if self.srq {
            raw |= E5810APackedBusStatus::BIT_SRQ;
        }
        if !self.devices.is_empty() {
            raw |= E5810APackedBusStatus::BIT_NDAC;
        }
        if self.ren {
            raw |= E5810APackedBusStatus::BIT_REN;
        }
        raw |= E5810APackedBusStatus::BIT_CIC;
        let decoded = E5810APackedBusStatus::from_raw(raw);
        GpibBusSnapshot {
            collected_at_utc: Some(Utc::now()),
            srq: decoded.srq,
            ndac: decoded.ndac,
            ren: decoded.ren,
            cic: decoded.cic,
            talker: decoded.talker,
            listener: decoded.listener,
            controller_addr: Some(self.controller_addr),
            packed_raw: Some(raw),
            source: "Simulated E5810A (selector 9 + VXI-11.2)".to_string(),
        }
    }

    pub fn discover_listeners(
        &self,
        start_pad: u8,
        end_pad: u8,
        id_command: Option<&str>,
    ) -> Vec<DiscoveredGpibDevice> {
        let mut hits = Vec::new();
        for pad in start_pad..=end_pad.min(30) {
            if let Some((expected_cmd, reply, _stb)) = self.devices.get(&pad) {
                let (used, id_reply, err) = if let Some(cmd) = id_command {
                    let trimmed = cmd.trim();
                    if trimmed.eq_ignore_ascii_case(expected_cmd) {
                        (Some(trimmed.to_string()), Some(reply.clone()), None)
                    } else {
                        (
                            Some(trimmed.to_string()),
                            None,
                            Some(format!(
                                "No reply to '{trimmed}' (instrument expects '{expected_cmd}')"
                            )),
                        )
                    }
                } else {
                    (None, None, None)
                };
                hits.push(DiscoveredGpibDevice {
                    address: GpibAddress { pad, sad: None },
                    ndac_present: true,
                    id_command_used: used,
                    id_reply,
                    error: err,
                });
            }
        }
        hits
    }

    pub fn execute_io(&mut self, address: GpibAddress, op: InstrumentIoOp) -> IoTransferResult {
        let now = Utc::now();
        match op {
            InstrumentIoOp::Write {
                payload,
                termination,
            } => {
                let mut tx = payload;
                tx.extend_from_slice(termination.bytes());
                let present = self.devices.contains_key(&address.pad);
                IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Write".to_string(),
                    tx_bytes: tx,
                    rx_bytes: Vec::new(),
                    decoded_text: if present {
                        "OK".to_string()
                    } else {
                        String::new()
                    },
                    hex_dump: "(no read)".to_string(),
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: 1.2,
                    error_category: if present {
                        GatewayErrorCategory::None
                    } else {
                        GatewayErrorCategory::Vxi11
                    },
                    error_detail: if present {
                        None
                    } else {
                        Some(format!("VXI-11 error 15 (IO timeout): no listener at PAD {}", address.pad))
                    },
                }
            }
            InstrumentIoOp::Read { .. } => {
                let rx = if let Some((_, reply, _)) = self.devices.get(&address.pad) {
                    format!("{reply}\n").into_bytes()
                } else {
                    Vec::new()
                };
                let ok = !rx.is_empty();
                IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Read".to_string(),
                    tx_bytes: Vec::new(),
                    decoded_text: String::from_utf8_lossy(&rx).trim_end().to_string(),
                    hex_dump: format_hex_dump(&rx),
                    rx_bytes: rx,
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: 1.8,
                    error_category: if ok {
                        GatewayErrorCategory::None
                    } else {
                        GatewayErrorCategory::Vxi11
                    },
                    error_detail: if ok {
                        None
                    } else {
                        Some("VXI-11 error 15 (IO timeout)".to_string())
                    },
                }
            }
            InstrumentIoOp::Query {
                payload,
                termination,
                ..
            } => {
                let cmd_str = String::from_utf8_lossy(&payload).trim().to_string();
                let mut tx = payload;
                tx.extend_from_slice(termination.bytes());
                if cmd_str.eq_ignore_ascii_case("PARTIAL_TIMEOUT") {
                    let partial = b"PARTIAL_DATA_3.14159".to_vec();
                    return IoTransferResult {
                        timestamp_utc: now,
                        address,
                        operation: "Query".to_string(),
                        tx_bytes: tx,
                        decoded_text: String::from_utf8_lossy(&partial).to_string(),
                        hex_dump: format_hex_dump(&partial),
                        rx_bytes: partial,
                        partial_reply: true,
                        status_byte: None,
                        duration_ms: 3000.0,
                        error_category: GatewayErrorCategory::Vxi11,
                        error_detail: Some(
                            "VXI-11 error 15 (IO timeout); preserved 20 partial bytes".to_string(),
                        ),
                    };
                }
                if let Some((expected_cmd, reply, _)) = self.devices.get(&address.pad) {
                    if cmd_str.eq_ignore_ascii_case(expected_cmd) {
                        let rx = format!("{reply}\n").into_bytes();
                        return IoTransferResult {
                            timestamp_utc: now,
                            address,
                            operation: "Query".to_string(),
                            tx_bytes: tx,
                            decoded_text: reply.clone(),
                            hex_dump: format_hex_dump(&rx),
                            rx_bytes: rx,
                            partial_reply: false,
                            status_byte: None,
                            duration_ms: 2.1,
                            error_category: GatewayErrorCategory::None,
                            error_detail: None,
                        };
                    }
                    return IoTransferResult {
                        timestamp_utc: now,
                        address,
                        operation: "Query".to_string(),
                        tx_bytes: tx,
                        rx_bytes: Vec::new(),
                        decoded_text: String::new(),
                        hex_dump: "(empty)".to_string(),
                        partial_reply: false,
                        status_byte: None,
                        duration_ms: 15.0,
                        error_category: GatewayErrorCategory::Instrument,
                        error_detail: Some(format!(
                            "Instrument at PAD {} did not answer '{cmd_str}' (documented ID query: '{expected_cmd}')",
                            address.pad
                        )),
                    };
                }
                IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Query".to_string(),
                    tx_bytes: tx,
                    rx_bytes: Vec::new(),
                    decoded_text: String::new(),
                    hex_dump: "(empty)".to_string(),
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: 50.0,
                    error_category: GatewayErrorCategory::Vxi11,
                    error_detail: Some(format!(
                        "VXI-11 error 15 (IO timeout): no listener at PAD {}",
                        address.pad
                    )),
                }
            }
            InstrumentIoOp::ReadStb => {
                let stb = self.devices.get(&address.pad).map(|(_, _, s)| *s);
                IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "ReadSTB".to_string(),
                    tx_bytes: Vec::new(),
                    rx_bytes: stb.map(|s| vec![s]).unwrap_or_default(),
                    decoded_text: stb
                        .map(|s| format!("STB = 0x{s:02X} (bin {:08b})", s))
                        .unwrap_or_default(),
                    hex_dump: stb
                        .map(|s| format!("{s:02X}"))
                        .unwrap_or_else(|| "(empty)".into()),
                    partial_reply: false,
                    status_byte: stb,
                    duration_ms: 0.9,
                    error_category: if stb.is_some() {
                        GatewayErrorCategory::None
                    } else {
                        GatewayErrorCategory::Vxi11
                    },
                    error_detail: if stb.is_some() {
                        None
                    } else {
                        Some("No listener for ReadSTB".into())
                    },
                }
            }
            InstrumentIoOp::Trigger
            | InstrumentIoOp::Clear
            | InstrumentIoOp::Local
            | InstrumentIoOp::Remote
            | InstrumentIoOp::Lock { .. }
            | InstrumentIoOp::Unlock => {
                if let InstrumentIoOp::Lock { .. } = op {
                    self.locked = true;
                } else if matches!(op, InstrumentIoOp::Unlock) {
                    self.locked = false;
                }
                IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: format!("{op:?}"),
                    tx_bytes: Vec::new(),
                    rx_bytes: Vec::new(),
                    decoded_text: "OK".to_string(),
                    hex_dump: "(control op)".to_string(),
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: 0.8,
                    error_category: GatewayErrorCategory::None,
                    error_detail: None,
                }
            }
            InstrumentIoOp::AttemptAbort => IoTransferResult {
                timestamp_utc: now,
                address,
                operation: "Out-of-Band Abort (0x0607b0)".to_string(),
                tx_bytes: Vec::new(),
                rx_bytes: Vec::new(),
                decoded_text:
                    "Degraded/unqualified on E5810A A.01.10; fell back to device_clear / reconnect."
                        .to_string(),
                hex_dump: "(abort fallback)".to_string(),
                partial_reply: false,
                status_byte: None,
                duration_ms: 4.5,
                error_category: GatewayErrorCategory::Vxi11,
                error_detail: Some(
                    "Capability vxi11.abort_0x0607b0 is FailedOrDegraded on E5810A A.01.10; clear fallback executed.".into(),
                ),
            },
        }
    }

    pub fn set_t1_delay(&mut self, requested_ns: u16) -> E5810AAdvancedState {
        let (code, quantized_ns) = model_e5810a_t1_quantization(requested_ns);
        self.t1_requested_ns = requested_ns;
        self.t1_quantized_code = code;
        self.t1_readback_ns = quantized_ns;
        self.advanced_state()
    }

    pub fn advanced_state(&self) -> E5810AAdvancedState {
        E5810AAdvancedState {
            session_type: "Device / Interface".to_string(),
            interface_type: "GPIB (IEEE-488)".to_string(),
            logical_unit: Some(self.lan_config.gpib_lu as u32),
            driver_version: format!("E5810A {}", self.firmware),
            supported_hints: Some(0x0003),
            transfer_hint: self.transfer_hint,
            gpib_buffer_size: Some(self.gpib_buffer_size),
            packed_bus_status: self.bus_snapshot().packed_raw,
            sicl_connected: true,
            parallel_poll_byte: Some(0x05),
            local_lockout_active: self.local_lockout,
            t1_requested_ns: self.t1_requested_ns,
            t1_quantized_code: Some(self.t1_quantized_code),
            t1_readback_ns: Some(self.t1_readback_ns),
            last_note: format!(
                "T1 requested {} ns -> quantized hardware step {} ({} ns readback; never auto-reapplied).",
                self.t1_requested_ns, self.t1_quantized_code, self.t1_readback_ns
            ),
        }
    }

    pub fn poll_health(&mut self) -> E5810AHealthSnapshot {
        self.poll_count += 1;
        let ripple = ((self.poll_count as f64) * 0.45).sin() * 0.35;
        let temp = self.temperature_c + ripple;
        E5810AHealthSnapshot {
            collected_at_utc: Utc::now(),
            host: self.host.clone(),
            http_port: 80,
            reachable: true,
            latency_ms: 4.2,
            model: "Agilent E5810A (Simulated)".to_string(),
            hostname: self.lan_config.host_name.clone(),
            mac_address: "00:00:5E:00:53:10".to_string(),
            ip_address: self.lan_config.ip_address.clone(),
            serial_number: "MY00000001".to_string(),
            firmware_revision: self.firmware.clone(),
            fpga_revision: "1.02".to_string(),
            board_revision: "Rev B".to_string(),
            bsp_revision: "VxWorks 5.4".to_string(),
            gpib_interface_name: self.lan_config.gpib_name.clone(),
            rs232_interface_name: self.lan_config.rs232_name.clone(),
            temperature_c: Some((temp * 10.0).round() / 10.0),
            uptime_hours_coarse: Some(128 + self.poll_count / 60),
            uptime_text: format!("{} hours (coarse XML integer)", 128 + self.poll_count / 60),
            lan_speed: "100 Mbps Full-Duplex".to_string(),
            upnp_enabled: Some(self.lan_config.upnp_enabled),
            active_sessions: vec![
                format!("VXI-11 {} (simulated)", self.lan_config.gpib_name),
                format!("SICL-LAN {} (simulated)", self.lan_config.rs232_name),
            ],
            endpoints_polled: vec![
                "/agilentExtensions.xml (200)".to_string(),
                "/description.xml (200)".to_string(),
                "/html/statuspage.html (200)".to_string(),
                "/html/home.html (200)".to_string(),
            ],
            notes: vec![
                "Read-only poll: /html/config_lan.html and syslog clear were intentionally skipped."
                    .to_string(),
            ],
            error_message: None,
        }
    }
}

/// Commands sent from UI/TUI/Web to the background `GatewayWorker`.
#[derive(Debug, Clone)]
pub enum GatewayCommand {
    Connect(GatewayProfileConfig),
    Disconnect,
    DiscoverListeners {
        start_pad: u8,
        end_pad: u8,
        id_command: Option<String>,
    },
    InstrumentIo {
        address: GpibAddress,
        op: InstrumentIoOp,
        timeout_ms: u64,
    },
    ReadBusStatus {
        use_packed_selector9: bool,
    },
    InterfaceOp(GpibInterfaceOp),
    RefreshE5810AAdvanced {
        address: GpibAddress,
    },
    SetE5810AT1Delay {
        requested_ns: u16,
    },
    SetE5810AGpibBufferSize {
        bytes: u32,
    },
    SetE5810ATransferHint {
        hint: u32,
    },
    RunParallelPoll,
    SetLocalLockout(bool),
    SerialRefreshStatus,
    SerialConfigure {
        baud: u32,
        parity: String,
        data_bits: u8,
        stop_bits: u8,
        flow_control: String,
    },
    SerialSetModem {
        rts: bool,
        dtr: bool,
    },
    SerialSendBreak,
    SerialWriteRead {
        payload: Vec<u8>,
        read_reply: bool,
    },
    PollHealth,
    FetchRunningConfig,
    ApplyLanConfig {
        config: E5810ALanConfig,
        action: E5810AConfigAction,
        confirmed: bool,
    },
    Shutdown,
}

/// Events emitted by the background `GatewayWorker` back to the UI/TUI/Web state.
#[derive(Debug, Clone)]
pub enum GatewayEvent {
    OverviewUpdated(GatewayConnectionOverview),
    ListenersDiscovered(Vec<DiscoveredGpibDevice>),
    IoCompleted(IoTransferResult),
    BusStatusUpdated(GpibBusSnapshot),
    AdvancedUpdated(E5810AAdvancedState),
    SerialUpdated(SerialTerminalState),
    HealthUpdated(E5810AHealthSnapshot),
    RunningConfigLoaded(E5810ALanConfig),
    ConfigApplyResult(Result<String, String>),
    JournalEntry(GatewayJournalEntry),
    StatusNotice(String),
}

/// Cloneable command sender handle for communicating with `GatewayWorker`.
pub type GatewayCommandTx = Sender<GatewayCommand>;

/// Channel handles for communicating with the background `GatewayWorker`.
pub struct GatewayChannels {
    pub tx: Sender<GatewayCommand>,
    pub rx: Receiver<GatewayEvent>,
}

/// Spawns the non-blocking background `GatewayWorker` thread.
pub fn spawn_gateway_worker() -> GatewayChannels {
    let (cmd_tx, cmd_rx) = unbounded::<GatewayCommand>();
    let (evt_tx, evt_rx) = unbounded::<GatewayEvent>();

    thread::spawn(move || {
        let mut active_profile: Option<GatewayProfileConfig> = None;
        let mut sim = SimGatewayState::default();
        let mut seq: u64 = 0;

        let mut emit_journal = |category: &str,
                                target: &str,
                                summary: String,
                                duration_ms: f64,
                                error_category: GatewayErrorCategory,
                                error_detail: Option<String>| {
            seq += 1;
            let _ = evt_tx.send(GatewayEvent::JournalEntry(GatewayJournalEntry {
                seq,
                timestamp_utc: Utc::now(),
                category: category.to_string(),
                target: target.to_string(),
                summary,
                duration_ms,
                error_category,
                error_detail,
            }));
        };

        while let Ok(cmd) = cmd_rx.recv() {
            match cmd {
                GatewayCommand::Shutdown => break,
                GatewayCommand::Disconnect => {
                    let host = active_profile
                        .as_ref()
                        .map(|p| p.host.clone())
                        .unwrap_or_default();
                    active_profile = None;
                    let _ = evt_tx.send(GatewayEvent::OverviewUpdated(GatewayConnectionOverview {
                        connected: false,
                        host,
                        status_message: "Disconnected.".to_string(),
                        ..GatewayConnectionOverview::default()
                    }));
                }
                GatewayCommand::Connect(profile) => {
                    let t0 = Instant::now();
                    if profile.simulated {
                        sim.host = profile.host.clone();
                        sim.lan_config.ip_address = profile.host.clone();
                        sim.lan_config.gpib_name = profile.gpib_interface.clone();
                        sim.lan_config.rs232_name = profile.serial_interface.clone();
                        active_profile = Some(profile.clone());
                        let overview = GatewayConnectionOverview {
                            connected: true,
                            simulated: true,
                            profile_kind: profile.profile_kind,
                            host: profile.host.clone(),
                            vxi11_core_port: Some(1024),
                            vxi11_abort_port: Some(1025),
                            sicl_lan_port: if profile.opt_in_sicl_lan {
                                Some(1026)
                            } else {
                                None
                            },
                            gateway_identity: format!(
                                "{} (Simulated)",
                                profile.profile_kind.display_name()
                            ),
                            firmware_revision: sim.firmware.clone(),
                            gpib_interface: profile.gpib_interface.clone(),
                            serial_interface: profile.serial_interface.clone(),
                            upnp_required: false,
                            status_message:
                                "Connected to simulated gateway (no UPnP required; portmapper active)."
                                    .to_string(),
                        };
                        let _ = evt_tx.send(GatewayEvent::OverviewUpdated(overview));
                        let _ = evt_tx.send(GatewayEvent::BusStatusUpdated(sim.bus_snapshot()));
                        let _ = evt_tx.send(GatewayEvent::AdvancedUpdated(sim.advanced_state()));
                        let _ = evt_tx.send(GatewayEvent::SerialUpdated(sim.serial_state.clone()));
                        let _ = evt_tx.send(GatewayEvent::HealthUpdated(sim.poll_health()));
                        let _ =
                            evt_tx.send(GatewayEvent::RunningConfigLoaded(sim.lan_config.clone()));
                        emit_journal(
                            "connect",
                            &profile.host,
                            format!("Connected (simulated {:?})", profile.profile_kind),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        let vxi_res = Vxi11InterfaceSession::connect(
                            &profile.host,
                            &profile.gpib_interface,
                            timeout,
                            BusMonitor::default(),
                        );
                        let sicl_ok = if profile.opt_in_sicl_lan
                            && profile.profile_kind.supports_sicl_lan()
                        {
                            SiclLanSession::connect(&profile.host, &profile.gpib_interface, timeout)
                                .is_ok()
                        } else {
                            false
                        };
                        match vxi_res {
                            Ok(_intf) => {
                                active_profile = Some(profile.clone());
                                let overview = GatewayConnectionOverview {
                                    connected: true,
                                    simulated: false,
                                    profile_kind: profile.profile_kind,
                                    host: profile.host.clone(),
                                    vxi11_core_port: Some(111),
                                    vxi11_abort_port: None,
                                    sicl_lan_port: if sicl_ok { Some(111) } else { None },
                                    gateway_identity: profile
                                        .profile_kind
                                        .display_name()
                                        .to_string(),
                                    firmware_revision: "Live (poll Health for XML revisions)"
                                        .to_string(),
                                    gpib_interface: profile.gpib_interface.clone(),
                                    serial_interface: profile.serial_interface.clone(),
                                    upnp_required: false,
                                    status_message: format!(
                                        "Connected via direct portmapper/VXI-11 ({}) — UPnP not required.",
                                        profile.gpib_interface
                                    ),
                                };
                                let _ = evt_tx.send(GatewayEvent::OverviewUpdated(overview));
                                emit_journal(
                                    "connect",
                                    &profile.host,
                                    format!(
                                        "Connected VXI-11 {} (SICL-LAN={})",
                                        profile.gpib_interface, sicl_ok
                                    ),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::None,
                                    None,
                                );
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                let _ = evt_tx.send(GatewayEvent::OverviewUpdated(
                                    GatewayConnectionOverview {
                                        connected: false,
                                        simulated: false,
                                        profile_kind: profile.profile_kind,
                                        host: profile.host.clone(),
                                        status_message: format!("Connect failed: {msg}"),
                                        ..GatewayConnectionOverview::default()
                                    },
                                ));
                                emit_journal(
                                    "connect",
                                    &profile.host,
                                    "VXI-11 connect failed".to_string(),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::Transport,
                                    Some(msg),
                                );
                            }
                        }
                    }
                }
                GatewayCommand::DiscoverListeners {
                    start_pad,
                    end_pad,
                    id_command,
                } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        let _ = evt_tx.send(GatewayEvent::StatusNotice(
                            "Connect to a gateway before running NDAC listener discovery.".into(),
                        ));
                        continue;
                    };
                    if profile.simulated {
                        let hits =
                            sim.discover_listeners(start_pad, end_pad, id_command.as_deref());
                        let count = hits.len();
                        let _ = evt_tx.send(GatewayEvent::ListenersDiscovered(hits));
                        emit_journal(
                            "discovery",
                            &profile.host,
                            format!(
                                "NDAC listener scan PAD {start_pad}..={end_pad}: {count} present (ID cmd: {:?})",
                                id_command
                            ),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.clamp(300, 1500));
                        let mut hits = Vec::new();
                        for pad in start_pad..=end_pad.min(30) {
                            let addr = GpibAddress { pad, sad: None };
                            let target_name = format!("GW_SCAN_{pad}");
                            if let Ok(mut sess) = Vxi11Session::new_for_target_with_sad_timeout(
                                &target_name,
                                &profile.host,
                                &profile.gpib_interface,
                                pad,
                                None,
                                timeout,
                                BusMonitor::default(),
                            ) {
                                let stb_ok = sess.read_stb().is_ok();
                                if stb_ok {
                                    let (used, id_reply, err) = if let Some(cmd) =
                                        id_command.as_deref().filter(|s| !s.trim().is_empty())
                                    {
                                        match sess
                                            .write_raw(format!("{cmd}\n").as_bytes(), timeout)
                                            .and_then(|_| sess.read_bytes_to_eoi(timeout))
                                        {
                                            Ok(bytes) => (
                                                Some(cmd.to_string()),
                                                Some(
                                                    String::from_utf8_lossy(&bytes)
                                                        .trim()
                                                        .to_string(),
                                                ),
                                                None,
                                            ),
                                            Err(e) => {
                                                (Some(cmd.to_string()), None, Some(e.to_string()))
                                            }
                                        }
                                    } else {
                                        (None, None, None)
                                    };
                                    hits.push(DiscoveredGpibDevice {
                                        address: addr,
                                        ndac_present: true,
                                        id_command_used: used,
                                        id_reply,
                                        error: err,
                                    });
                                }
                            }
                        }
                        let count = hits.len();
                        let _ = evt_tx.send(GatewayEvent::ListenersDiscovered(hits));
                        emit_journal(
                            "discovery",
                            &profile.host,
                            format!("Live listener scan PAD {start_pad}..={end_pad}: {count} hits"),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    }
                }
                GatewayCommand::InstrumentIo {
                    address,
                    op,
                    timeout_ms,
                } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        let _ = evt_tx.send(GatewayEvent::StatusNotice(
                            "Connect to a gateway before running Instrument I/O.".into(),
                        ));
                        continue;
                    };
                    let result = if profile.simulated {
                        sim.execute_io(address, op)
                    } else {
                        execute_live_instrument_io(&profile, address, op, timeout_ms)
                    };
                    emit_journal(
                        "io",
                        &format!("{} {}", profile.host, address.display_label()),
                        format!("{}: {}", result.operation, result.decoded_text),
                        t0.elapsed().as_secs_f64() * 1000.0,
                        result.error_category,
                        result.error_detail.clone(),
                    );
                    let _ = evt_tx.send(GatewayEvent::IoCompleted(result));
                }
                GatewayCommand::ReadBusStatus {
                    use_packed_selector9,
                } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let snap = sim.bus_snapshot();
                        let _ = evt_tx.send(GatewayEvent::BusStatusUpdated(snap));
                        emit_journal(
                            "bus",
                            &profile.host,
                            format!("Read GPIB Bus Status (packed9={use_packed_selector9})"),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        match Vxi11InterfaceSession::connect(
                            &profile.host,
                            &profile.gpib_interface,
                            timeout,
                            BusMonitor::default(),
                        ) {
                            Ok(mut intf) => {
                                let mut snap = GpibBusSnapshot {
                                    collected_at_utc: Some(Utc::now()),
                                    source: "Live VXI-11.2".to_string(),
                                    ..GpibBusSnapshot::default()
                                };
                                if use_packed_selector9 && profile.opt_in_e5810a_extensions {
                                    let mut ext = E5810AVxi11::for_interface(&mut intf);
                                    if let Ok(packed) = ext.bus_status_packed(timeout) {
                                        snap.srq = packed.srq;
                                        snap.ndac = packed.ndac;
                                        snap.ren = packed.ren;
                                        snap.cic = packed.cic;
                                        snap.talker = packed.talker;
                                        snap.listener = packed.listener;
                                        snap.packed_raw = Some(packed.raw);
                                        snap.source = "Live E5810A Packed Selector 9".to_string();
                                    }
                                } else {
                                    snap.ren = intf
                                        .bus_status(Vxi11BusStatusSelector::Remote, timeout)
                                        .unwrap_or(0)
                                        != 0;
                                    snap.srq = intf
                                        .bus_status(Vxi11BusStatusSelector::Srq, timeout)
                                        .unwrap_or(0)
                                        != 0;
                                    snap.ndac = intf
                                        .bus_status(Vxi11BusStatusSelector::Ndac, timeout)
                                        .unwrap_or(0)
                                        != 0;
                                    snap.cic = intf
                                        .bus_status(
                                            Vxi11BusStatusSelector::ControllerInCharge,
                                            timeout,
                                        )
                                        .unwrap_or(0)
                                        != 0;
                                    snap.talker = intf
                                        .bus_status(Vxi11BusStatusSelector::Talker, timeout)
                                        .unwrap_or(0)
                                        != 0;
                                    snap.listener = intf
                                        .bus_status(Vxi11BusStatusSelector::Listener, timeout)
                                        .unwrap_or(0)
                                        != 0;
                                    snap.controller_addr = intf
                                        .bus_status(Vxi11BusStatusSelector::BusAddress, timeout)
                                        .ok()
                                        .map(|v| (v & 0x1F) as u8);
                                }
                                let _ = evt_tx.send(GatewayEvent::BusStatusUpdated(snap));
                                emit_journal(
                                    "bus",
                                    &profile.host,
                                    "Read live GPIB bus status".to_string(),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::None,
                                    None,
                                );
                            }
                            Err(e) => {
                                emit_journal(
                                    "bus",
                                    &profile.host,
                                    "Failed reading GPIB bus status".to_string(),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::Vxi11,
                                    Some(e.to_string()),
                                );
                            }
                        }
                    }
                }
                GatewayCommand::InterfaceOp(op) => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        match op {
                            GpibInterfaceOp::SetRen(v) => sim.ren = v,
                            GpibInterfaceOp::SetAtn(v) => sim.atn = v,
                            GpibInterfaceOp::SetBusAddress(a) => sim.controller_addr = a.min(30),
                            GpibInterfaceOp::PulseIfc => {
                                sim.atn = false;
                                sim.srq = false;
                            }
                            GpibInterfaceOp::PassControl(_)
                            | GpibInterfaceOp::SendCommandByte(_) => {}
                        }
                        let _ = evt_tx.send(GatewayEvent::BusStatusUpdated(sim.bus_snapshot()));
                        emit_journal(
                            "bus_op",
                            &profile.host,
                            format!("Simulated VXI-11.2 {:?}", op),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        let res = Vxi11InterfaceSession::connect(
                            &profile.host,
                            &profile.gpib_interface,
                            timeout,
                            BusMonitor::default(),
                        )
                        .and_then(|mut intf| match op {
                            GpibInterfaceOp::PulseIfc => intf.ifc(timeout),
                            GpibInterfaceOp::SetRen(v) => intf.set_ren(v, timeout),
                            GpibInterfaceOp::SetAtn(v) => intf.set_atn(v, timeout),
                            GpibInterfaceOp::SetBusAddress(a) => intf.set_bus_address(a, timeout),
                            GpibInterfaceOp::PassControl(a) => intf.pass_control(a, timeout),
                            GpibInterfaceOp::SendCommandByte(b) => intf.send_command(&[b], timeout),
                        });
                        match res {
                            Ok(()) => emit_journal(
                                "bus_op",
                                &profile.host,
                                format!("Executed VXI-11.2 {:?}", op),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::None,
                                None,
                            ),
                            Err(e) => emit_journal(
                                "bus_op",
                                &profile.host,
                                format!("Failed VXI-11.2 {:?}", op),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::Vxi11,
                                Some(e.to_string()),
                            ),
                        }
                    }
                }
                GatewayCommand::RefreshE5810AAdvanced { address } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let _ = evt_tx.send(GatewayEvent::AdvancedUpdated(sim.advanced_state()));
                        emit_journal(
                            "e5810a_adv",
                            &profile.host,
                            format!(
                                "Refreshed E5810A advanced state ({})",
                                address.display_label()
                            ),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        let mut adv = E5810AAdvancedState::default();
                        if let Ok(mut intf) = Vxi11InterfaceSession::connect(
                            &profile.host,
                            &profile.gpib_interface,
                            timeout,
                            BusMonitor::default(),
                        ) {
                            let mut ext = E5810AVxi11::for_interface(&mut intf);
                            if let Ok(it) = ext.interface_type(timeout) {
                                adv.interface_type = format!("{it:?}");
                            }
                            if let Ok(st) = ext.session_type(timeout) {
                                adv.session_type = format!("{st:?}");
                            }
                            if let Ok(lu) = ext.logical_unit(timeout) {
                                adv.logical_unit = Some(lu);
                            }
                            if let Ok(dv) = ext.driver_version(timeout) {
                                adv.driver_version = format!("{}.{}", dv.major, dv.minor);
                            }
                            if let Ok(bs) = ext.bus_status_packed(timeout) {
                                adv.packed_bus_status = Some(bs.raw);
                            }
                        }
                        if profile.opt_in_sicl_lan {
                            if let Ok(mut sicl) = SiclLanSession::connect(
                                &profile.host,
                                &profile.gpib_interface,
                                timeout,
                            ) {
                                adv.sicl_connected = true;
                                if let Ok(t1_ns) = sicl.read_t1_delay(timeout) {
                                    let (code, _) = model_e5810a_t1_quantization(t1_ns);
                                    adv.t1_quantized_code = Some(code);
                                    adv.t1_readback_ns = Some(t1_ns);
                                }
                            }
                        }
                        let _ = evt_tx.send(GatewayEvent::AdvancedUpdated(adv));
                        emit_journal(
                            "e5810a_adv",
                            &profile.host,
                            "Refreshed live E5810A introspection".to_string(),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    }
                }
                GatewayCommand::SetE5810AT1Delay { requested_ns } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let adv = sim.set_t1_delay(requested_ns);
                        let _ = evt_tx.send(GatewayEvent::AdvancedUpdated(adv));
                        emit_journal(
                            "sicl_t1",
                            &profile.host,
                            format!(
                                "Set T1 requested={requested_ns} ns -> quantized={} ns (never auto-reapplied)",
                                sim.t1_readback_ns
                            ),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        match SiclLanSession::connect(
                            &profile.host,
                            &profile.gpib_interface,
                            timeout,
                        )
                        .and_then(|mut s| s.set_t1_delay_with_readback(requested_ns, timeout))
                        {
                            Ok(t1) => {
                                let (code, _) = model_e5810a_t1_quantization(t1.reported_ns);
                                let adv = E5810AAdvancedState {
                                    sicl_connected: true,
                                    t1_requested_ns: requested_ns,
                                    t1_quantized_code: Some(code),
                                    t1_readback_ns: Some(t1.reported_ns),
                                    last_note: format!(
                                        "Requested {} ns -> quantized {} ns (code {}); readback not auto-reapplied.",
                                        requested_ns, t1.reported_ns, code
                                    ),
                                    ..Default::default()
                                };
                                let _ = evt_tx.send(GatewayEvent::AdvancedUpdated(adv));
                                emit_journal(
                                    "sicl_t1",
                                    &profile.host,
                                    format!(
                                        "Live T1 set requested={requested_ns} ns -> readback={} ns",
                                        t1.reported_ns
                                    ),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::None,
                                    None,
                                );
                            }
                            Err(e) => emit_journal(
                                "sicl_t1",
                                &profile.host,
                                "SICL-LAN T1 set failed".to_string(),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::SiclLan,
                                Some(e.to_string()),
                            ),
                        }
                    }
                }
                GatewayCommand::SetE5810AGpibBufferSize { bytes } => {
                    if let Some(profile) = active_profile.clone() {
                        if profile.simulated {
                            sim.gpib_buffer_size = bytes.clamp(256, 65536);
                            let _ =
                                evt_tx.send(GatewayEvent::AdvancedUpdated(sim.advanced_state()));
                        }
                    }
                }
                GatewayCommand::SetE5810ATransferHint { hint } => {
                    if let Some(profile) = active_profile.clone() {
                        if profile.simulated {
                            sim.transfer_hint = hint;
                            let _ =
                                evt_tx.send(GatewayEvent::AdvancedUpdated(sim.advanced_state()));
                        }
                    }
                }
                GatewayCommand::RunParallelPoll => {
                    let t0 = Instant::now();
                    if let Some(profile) = active_profile.clone() {
                        if profile.simulated {
                            let _ =
                                evt_tx.send(GatewayEvent::AdvancedUpdated(sim.advanced_state()));
                            emit_journal(
                                "sicl_ppoll",
                                &profile.host,
                                "Parallel poll response = 0x05 (simulated)".to_string(),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::None,
                                None,
                            );
                        } else {
                            let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                            match SiclLanSession::connect(
                                &profile.host,
                                &profile.gpib_interface,
                                timeout,
                            )
                            .and_then(|mut s| s.parallel_poll(timeout))
                            {
                                Ok(raw) => {
                                    let byte = (raw & 0xFF) as u8;
                                    let adv = E5810AAdvancedState {
                                        sicl_connected: true,
                                        parallel_poll_byte: Some(byte),
                                        ..Default::default()
                                    };
                                    let _ = evt_tx.send(GatewayEvent::AdvancedUpdated(adv));
                                    emit_journal(
                                        "sicl_ppoll",
                                        &profile.host,
                                        format!("Live parallel poll = 0x{byte:02X}"),
                                        t0.elapsed().as_secs_f64() * 1000.0,
                                        GatewayErrorCategory::None,
                                        None,
                                    );
                                }
                                Err(e) => emit_journal(
                                    "sicl_ppoll",
                                    &profile.host,
                                    "Parallel poll failed".to_string(),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::SiclLan,
                                    Some(e.to_string()),
                                ),
                            }
                        }
                    }
                }
                GatewayCommand::SetLocalLockout(enable) => {
                    if let Some(profile) = active_profile.clone() {
                        if profile.simulated {
                            sim.local_lockout = enable;
                            let _ =
                                evt_tx.send(GatewayEvent::AdvancedUpdated(sim.advanced_state()));
                        }
                    }
                }
                GatewayCommand::SerialRefreshStatus => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let _ = evt_tx.send(GatewayEvent::SerialUpdated(sim.serial_state.clone()));
                        emit_journal(
                            "serial",
                            &profile.serial_interface,
                            "Non-mutating serial status refresh (selectors 9/99 skipped)"
                                .to_string(),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        match SiclLanSession::connect(
                            &profile.host,
                            &profile.serial_interface,
                            timeout,
                        )
                        .and_then(|mut s| s.read_serial_snapshot(timeout))
                        {
                            Ok(snap) => {
                                let st = SerialTerminalState {
                                    interface_name: profile.serial_interface.clone(),
                                    connected: true,
                                    baud: snap.baud.as_u32(),
                                    parity: format!("{:?}", snap.parity),
                                    data_bits: snap.data_bits.as_u32() as u8,
                                    stop_bits: snap.stop_bits.as_u32() as u8,
                                    flow_control: format!("{:?}", snap.flow_control),
                                    rts: snap.rts_asserted,
                                    dtr: snap.dtr_asserted,
                                    dcd: snap.modem_input.dcd,
                                    dsr: snap.modem_input.dsr,
                                    cts: snap.modem_input.cts,
                                    ri: snap.modem_input.ri,
                                    rx_log: Vec::new(),
                                    last_status_note:
                                        "Live SICL-LAN non-mutating snapshot (selectors 9/99 skipped)."
                                            .to_string(),
                                };
                                let _ = evt_tx.send(GatewayEvent::SerialUpdated(st));
                            }
                            Err(e) => emit_journal(
                                "serial",
                                &profile.serial_interface,
                                "Serial status refresh failed".to_string(),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::SiclLan,
                                Some(e.to_string()),
                            ),
                        }
                    }
                }
                GatewayCommand::SerialConfigure {
                    baud,
                    parity,
                    data_bits,
                    stop_bits,
                    flow_control,
                } => {
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        sim.serial_state.baud = baud;
                        sim.serial_state.parity = parity;
                        sim.serial_state.data_bits = data_bits;
                        sim.serial_state.stop_bits = stop_bits;
                        sim.serial_state.flow_control = flow_control;
                        let _ = evt_tx.send(GatewayEvent::SerialUpdated(sim.serial_state.clone()));
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        if let Ok(mut s) = SiclLanSession::connect(
                            &profile.host,
                            &profile.serial_interface,
                            timeout,
                        ) {
                            if let Ok(b) = SerialBaudRate::from_u32(baud) {
                                let _ = s.set_serial_baud(b, timeout);
                            }
                            let p_enum = match parity.as_str() {
                                "EVEN" => SerialParity::Even,
                                "ODD" => SerialParity::Odd,
                                "MARK" => SerialParity::Mark,
                                "SPACE" => SerialParity::Space,
                                _ => SerialParity::None,
                            };
                            let _ = s.set_serial_parity(p_enum, timeout);
                            if let Ok(db) = SerialDataBits::from_u32(data_bits as u32) {
                                let _ = s.set_serial_data_bits(db, timeout);
                            }
                            if let Ok(sb) = SerialStopBits::from_u32(stop_bits as u32) {
                                let _ = s.set_serial_stop_bits(sb, timeout);
                            }
                            let fc_enum = match flow_control.as_str() {
                                "XON" => SerialFlowControl::XonXoff,
                                "RTS-CTS" => SerialFlowControl::RtsCts,
                                "DTR-DSR" => SerialFlowControl::DtrDsr,
                                _ => SerialFlowControl::None,
                            };
                            let _ = s.set_serial_flow_control(fc_enum, timeout);
                        }
                    }
                }
                GatewayCommand::SerialSetModem { rts, dtr } => {
                    if let Some(profile) = active_profile.clone() {
                        if profile.simulated {
                            sim.serial_state.rts = rts;
                            sim.serial_state.dtr = dtr;
                            let _ =
                                evt_tx.send(GatewayEvent::SerialUpdated(sim.serial_state.clone()));
                        } else {
                            let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                            if let Ok(mut s) = SiclLanSession::connect(
                                &profile.host,
                                &profile.serial_interface,
                                timeout,
                            ) {
                                let _ = s.set_serial_modem_output(SICL_MODEM_RTS, rts, timeout);
                                let _ = s.set_serial_modem_output(SICL_MODEM_DTR, dtr, timeout);
                            }
                        }
                    }
                }
                GatewayCommand::SerialSendBreak => {
                    if let Some(profile) = active_profile.clone() {
                        if profile.simulated {
                            sim.serial_state
                                .rx_log
                                .push("[BREAK sent on simulated COM1]".to_string());
                            let _ =
                                evt_tx.send(GatewayEvent::SerialUpdated(sim.serial_state.clone()));
                        } else {
                            let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                            if let Ok(mut s) = SiclLanSession::connect(
                                &profile.host,
                                &profile.serial_interface,
                                timeout,
                            ) {
                                let _ = s.send_serial_break(timeout);
                            }
                        }
                    }
                }
                GatewayCommand::SerialWriteRead {
                    payload,
                    read_reply,
                } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let tx_txt = String::from_utf8_lossy(&payload).trim().to_string();
                        sim.serial_state.rx_log.push(format!("TX> {tx_txt}"));
                        if read_reply {
                            sim.serial_state
                                .rx_log
                                .push(format!("RX< SIM-RS232-ECHO: {tx_txt}"));
                        }
                        let _ = evt_tx.send(GatewayEvent::SerialUpdated(sim.serial_state.clone()));
                        emit_journal(
                            "serial_io",
                            &profile.serial_interface,
                            format!("Serial TX '{}' (read={read_reply})", tx_txt),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(500));
                        match SiclLanSession::connect(
                            &profile.host,
                            &profile.serial_interface,
                            timeout,
                        ) {
                            Ok(mut s) => {
                                let _ = s.lan_write(&payload, timeout);
                                if read_reply {
                                    if let Ok(rx) = s.lan_read(None, timeout) {
                                        let mut st = SerialTerminalState {
                                            interface_name: profile.serial_interface.clone(),
                                            connected: true,
                                            ..SerialTerminalState::default()
                                        };
                                        st.rx_log.push(format!(
                                            "RX< {}",
                                            String::from_utf8_lossy(&rx).trim()
                                        ));
                                        let _ = evt_tx.send(GatewayEvent::SerialUpdated(st));
                                    }
                                }
                            }
                            Err(e) => emit_journal(
                                "serial_io",
                                &profile.serial_interface,
                                "Serial I/O failed".to_string(),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::SiclLan,
                                Some(e.to_string()),
                            ),
                        }
                    }
                }
                GatewayCommand::PollHealth => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let snap = sim.poll_health();
                        let _ = evt_tx.send(GatewayEvent::HealthUpdated(snap));
                        emit_journal(
                            "health",
                            &profile.host,
                            "Simulated non-mutating health poll OK".to_string(),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            GatewayErrorCategory::None,
                            None,
                        );
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(1000));
                        match poll_e5810a_health_readonly(&profile.host, profile.http_port, timeout)
                        {
                            Ok(snap) => {
                                let ok = snap.reachable;
                                let err = snap.error_message.clone();
                                let _ = evt_tx.send(GatewayEvent::HealthUpdated(snap));
                                emit_journal(
                                    "health",
                                    &profile.host,
                                    format!("Read-only HTTP/XML health poll (reachable={ok})"),
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    if ok {
                                        GatewayErrorCategory::None
                                    } else {
                                        GatewayErrorCategory::HttpManagement
                                    },
                                    err,
                                );
                            }
                            Err(e) => emit_journal(
                                "health",
                                &profile.host,
                                "Health poll error".to_string(),
                                t0.elapsed().as_secs_f64() * 1000.0,
                                GatewayErrorCategory::HttpManagement,
                                Some(e.to_string()),
                            ),
                        }
                    }
                }
                GatewayCommand::FetchRunningConfig => {
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if profile.simulated {
                        let _ =
                            evt_tx.send(GatewayEvent::RunningConfigLoaded(sim.lan_config.clone()));
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(1000));
                        if let Ok(cfg) =
                            fetch_e5810a_running_config(&profile.host, profile.http_port, timeout)
                        {
                            let _ = evt_tx.send(GatewayEvent::RunningConfigLoaded(cfg));
                        }
                    }
                }
                GatewayCommand::ApplyLanConfig {
                    config,
                    action,
                    confirmed,
                } => {
                    let t0 = Instant::now();
                    let Some(profile) = active_profile.clone() else {
                        continue;
                    };
                    if !confirmed {
                        let _ = evt_tx.send(GatewayEvent::ConfigApplyResult(Err(
                            "Explicit operator confirmation required before Save/Reboot.".into(),
                        )));
                        continue;
                    }
                    if profile.simulated {
                        match config.validate() {
                            Ok(()) => {
                                sim.lan_config = config.clone();
                                let msg =
                                    format!("Simulated E5810A configuration applied ({action:?}).");
                                let _ = evt_tx.send(GatewayEvent::RunningConfigLoaded(config));
                                let _ =
                                    evt_tx.send(GatewayEvent::ConfigApplyResult(Ok(msg.clone())));
                                emit_journal(
                                    "config",
                                    &profile.host,
                                    msg,
                                    t0.elapsed().as_secs_f64() * 1000.0,
                                    GatewayErrorCategory::None,
                                    None,
                                );
                            }
                            Err(e) => {
                                let _ = evt_tx
                                    .send(GatewayEvent::ConfigApplyResult(Err(e.to_string())));
                            }
                        }
                    } else {
                        let timeout = Duration::from_millis(profile.timeout_ms.max(2000));
                        let res = apply_e5810a_lan_config(
                            &profile.host,
                            profile.http_port,
                            &config,
                            action,
                            confirmed,
                            timeout,
                        )
                        .map_err(|e| e.to_string());
                        emit_journal(
                            "config",
                            &profile.host,
                            format!("Apply E5810A config ({action:?})"),
                            t0.elapsed().as_secs_f64() * 1000.0,
                            if res.is_ok() {
                                GatewayErrorCategory::None
                            } else {
                                GatewayErrorCategory::HttpManagement
                            },
                            res.as_ref().err().cloned(),
                        );
                        let _ = evt_tx.send(GatewayEvent::ConfigApplyResult(res));
                    }
                }
            }
        }
    });

    GatewayChannels {
        tx: cmd_tx,
        rx: evt_rx,
    }
}

fn execute_live_instrument_io(
    profile: &GatewayProfileConfig,
    address: GpibAddress,
    op: InstrumentIoOp,
    timeout_ms: u64,
) -> IoTransferResult {
    let now = Utc::now();
    let t0 = Instant::now();
    let timeout = Duration::from_millis(timeout_ms.max(200));
    let target_name = format!("GW_IO_{}", address.pad);
    let mut sess = match Vxi11Session::new_for_target_with_sad_timeout(
        &target_name,
        &profile.host,
        &profile.gpib_interface,
        address.pad,
        address.sad,
        timeout,
        BusMonitor::default(),
    ) {
        Ok(s) => s,
        Err(e) => {
            return IoTransferResult {
                timestamp_utc: now,
                address,
                operation: format!("{op:?}"),
                tx_bytes: Vec::new(),
                rx_bytes: Vec::new(),
                decoded_text: String::new(),
                hex_dump: "(connect failed)".to_string(),
                partial_reply: false,
                status_byte: None,
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error_category: GatewayErrorCategory::Transport,
                error_detail: Some(e.to_string()),
            };
        }
    };

    match op {
        InstrumentIoOp::Write {
            payload,
            termination,
        } => {
            let mut tx = payload;
            tx.extend_from_slice(termination.bytes());
            match sess.write_raw(&tx, timeout) {
                Ok(()) => IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Write".to_string(),
                    tx_bytes: tx,
                    rx_bytes: Vec::new(),
                    decoded_text: "OK".to_string(),
                    hex_dump: "(no read)".to_string(),
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    error_category: GatewayErrorCategory::None,
                    error_detail: None,
                },
                Err(e) => IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Write".to_string(),
                    tx_bytes: tx,
                    rx_bytes: Vec::new(),
                    decoded_text: String::new(),
                    hex_dump: "(error)".to_string(),
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    error_category: GatewayErrorCategory::Vxi11,
                    error_detail: Some(e.to_string()),
                },
            }
        }
        InstrumentIoOp::Read { .. } => match sess.read_bytes_to_eoi(timeout) {
            Ok(rx) => IoTransferResult {
                timestamp_utc: now,
                address,
                operation: "Read".to_string(),
                tx_bytes: Vec::new(),
                decoded_text: String::from_utf8_lossy(&rx).trim_end().to_string(),
                hex_dump: format_hex_dump(&rx),
                rx_bytes: rx,
                partial_reply: false,
                status_byte: None,
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error_category: GatewayErrorCategory::None,
                error_detail: None,
            },
            Err(e) => IoTransferResult {
                timestamp_utc: now,
                address,
                operation: "Read".to_string(),
                tx_bytes: Vec::new(),
                rx_bytes: Vec::new(),
                decoded_text: String::new(),
                hex_dump: "(error)".to_string(),
                partial_reply: false,
                status_byte: None,
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error_category: GatewayErrorCategory::Vxi11,
                error_detail: Some(e.to_string()),
            },
        },
        InstrumentIoOp::Query {
            payload,
            termination,
            ..
        } => {
            let mut tx = payload;
            tx.extend_from_slice(termination.bytes());
            match sess
                .write_raw(&tx, timeout)
                .and_then(|_| sess.read_bytes_to_eoi(timeout))
            {
                Ok(rx) => IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Query".to_string(),
                    tx_bytes: tx,
                    decoded_text: String::from_utf8_lossy(&rx).trim_end().to_string(),
                    hex_dump: format_hex_dump(&rx),
                    rx_bytes: rx,
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    error_category: GatewayErrorCategory::None,
                    error_detail: None,
                },
                Err(e) => IoTransferResult {
                    timestamp_utc: now,
                    address,
                    operation: "Query".to_string(),
                    tx_bytes: tx,
                    rx_bytes: Vec::new(),
                    decoded_text: String::new(),
                    hex_dump: "(error)".to_string(),
                    partial_reply: false,
                    status_byte: None,
                    duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    error_category: GatewayErrorCategory::Vxi11,
                    error_detail: Some(e.to_string()),
                },
            }
        }
        InstrumentIoOp::ReadStb => match sess.read_stb() {
            Ok(stb) => IoTransferResult {
                timestamp_utc: now,
                address,
                operation: "ReadSTB".to_string(),
                tx_bytes: Vec::new(),
                rx_bytes: vec![stb],
                decoded_text: format!("STB = 0x{stb:02X} (bin {:08b})", stb),
                hex_dump: format!("{stb:02X}"),
                partial_reply: false,
                status_byte: Some(stb),
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error_category: GatewayErrorCategory::None,
                error_detail: None,
            },
            Err(e) => IoTransferResult {
                timestamp_utc: now,
                address,
                operation: "ReadSTB".to_string(),
                tx_bytes: Vec::new(),
                rx_bytes: Vec::new(),
                decoded_text: String::new(),
                hex_dump: "(error)".to_string(),
                partial_reply: false,
                status_byte: None,
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error_category: GatewayErrorCategory::Vxi11,
                error_detail: Some(e.to_string()),
            },
        },
        InstrumentIoOp::Trigger => wrap_unit_op(now, address, "Trigger", t0, sess.trigger(timeout)),
        InstrumentIoOp::Clear => wrap_unit_op(now, address, "Clear", t0, sess.clear()),
        InstrumentIoOp::Local => wrap_unit_op(now, address, "Local", t0, sess.go_local()),
        InstrumentIoOp::Remote => wrap_unit_op(now, address, "Remote", t0, sess.remote(timeout)),
        InstrumentIoOp::Lock { exclusive } => {
            wrap_unit_op(now, address, "Lock", t0, sess.lock(exclusive, timeout))
        }
        InstrumentIoOp::Unlock => wrap_unit_op(now, address, "Unlock", t0, sess.unlock()),
        InstrumentIoOp::AttemptAbort => {
            let clear_res = sess.clear();
            IoTransferResult {
                timestamp_utc: now,
                address,
                operation: "Out-of-Band Abort (0x0607b0 -> clear fallback)".to_string(),
                tx_bytes: Vec::new(),
                rx_bytes: Vec::new(),
                decoded_text: match &clear_res {
                    Ok(()) => {
                        "Out-of-band abort is marked degraded/unqualified; device_clear fallback succeeded."
                            .to_string()
                    }
                    Err(e) => format!("device_clear fallback failed: {e}"),
                },
                hex_dump: "(abort fallback)".to_string(),
                partial_reply: false,
                status_byte: None,
                duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
                error_category: if clear_res.is_ok() {
                    GatewayErrorCategory::None
                } else {
                    GatewayErrorCategory::Vxi11
                },
                error_detail: clear_res.err().map(|e| e.to_string()),
            }
        }
    }
}

fn wrap_unit_op(
    now: DateTime<Utc>,
    address: GpibAddress,
    name: &str,
    t0: Instant,
    res: Result<(), pandora_transport::TransportError>,
) -> IoTransferResult {
    IoTransferResult {
        timestamp_utc: now,
        address,
        operation: name.to_string(),
        tx_bytes: Vec::new(),
        rx_bytes: Vec::new(),
        decoded_text: if res.is_ok() {
            "OK".to_string()
        } else {
            String::new()
        },
        hex_dump: "(control op)".to_string(),
        partial_reply: false,
        status_byte: None,
        duration_ms: t0.elapsed().as_secs_f64() * 1000.0,
        error_category: if res.is_ok() {
            GatewayErrorCategory::None
        } else {
            GatewayErrorCategory::Vxi11
        },
        error_detail: res.err().map(|e| e.to_string()),
    }
}

/// Appends a health sample to history, explicitly marking collection gaps when elapsed time
/// exceeds `2.5 * poll_interval_s` or when the prior sample was unreachable.
pub fn record_health_sample(
    history: &mut Vec<HealthHistorySample>,
    snap: &E5810AHealthSnapshot,
    poll_interval_s: u32,
) {
    let first_ts = history
        .first()
        .map(|s| s.timestamp_utc)
        .unwrap_or(snap.collected_at_utc);
    let elapsed_s = (snap.collected_at_utc - first_ts).num_milliseconds() as f64 / 1000.0;
    let gap_before = history.last().is_some_and(|prev| {
        let dt = (snap.collected_at_utc - prev.timestamp_utc).num_seconds();
        !prev.reachable || dt > ((poll_interval_s.max(1) as i64) * 5 / 2)
    });
    history.push(HealthHistorySample {
        timestamp_utc: snap.collected_at_utc,
        elapsed_s: elapsed_s.max(0.0),
        reachable: snap.reachable,
        temperature_c: snap.temperature_c,
        latency_ms: snap.latency_ms,
        gap_before,
    });
    if history.len() > 2000 {
        history.remove(0);
    }
}

/// Helper for capability provenance display badges.
pub const fn capability_evidence_label(ev: CapabilityEvidence) -> &'static str {
    match ev {
        CapabilityEvidence::StandardDefined => "standard-defined",
        CapabilityEvidence::FirmwarePresent => "firmware-present",
        CapabilityEvidence::WrapperBlocked => "wrapper-blocked",
        CapabilityEvidence::HardwareVerified => "hardware-verified",
        CapabilityEvidence::FailedOrDegraded => "failed/degraded",
        CapabilityEvidence::Unknown => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simulator_ndac_discovery_separates_presence_from_documented_id_command() {
        let sim = SimGatewayState::default();
        // Presence-only NDAC scan without assuming *IDN?
        let presence = sim.discover_listeners(0, 30, None);
        assert_eq!(presence.len(), 3);
        assert!(presence
            .iter()
            .all(|d| d.ndac_present && d.id_reply.is_none()));

        // Querying with *IDN? identifies Fluke 5720A & Keithley 2002, but reports HP 3458A needs ID?
        let idn_scan = sim.discover_listeners(0, 30, Some("*IDN?"));
        let hp3458 = idn_scan.iter().find(|d| d.address.pad == 1).unwrap();
        assert!(hp3458.ndac_present);
        assert!(hp3458.id_reply.is_none());
        assert!(hp3458.error.as_deref().unwrap().contains("ID?"));

        // Querying with ID? identifies HP 3458A cleanly
        let id_scan = sim.discover_listeners(0, 30, Some("ID?"));
        let hp3458_ok = id_scan.iter().find(|d| d.address.pad == 1).unwrap();
        assert_eq!(hp3458_ok.id_reply.as_deref(), Some("HP3458A"));
    }

    #[test]
    fn simulator_io_preserves_partial_reply_and_classifies_errors() {
        let mut sim = SimGatewayState::default();
        let res = sim.execute_io(
            GpibAddress { pad: 5, sad: None },
            InstrumentIoOp::Query {
                payload: b"PARTIAL_TIMEOUT".to_vec(),
                termination: IoTermination::Lf,
                max_bytes: 256,
            },
        );
        assert!(res.partial_reply);
        assert_eq!(res.decoded_text, "PARTIAL_DATA_3.14159");
        assert_eq!(res.error_category, GatewayErrorCategory::Vxi11);
    }

    #[test]
    fn t1_quantization_keeps_requested_and_readback_separate() {
        let mut sim = SimGatewayState::default();
        let adv = sim.set_t1_delay(1200);
        assert_eq!(adv.t1_requested_ns, 1200);
        assert!(adv.t1_readback_ns.is_some());
        assert!(adv.last_note.contains("never auto-reapplied"));
    }

    #[test]
    fn write_idempotency_guard_blocks_duplicate_tokens() {
        let mut guard = WriteIdempotencyGuard::new(32);
        assert!(guard.check_and_record("").is_err());
        assert!(guard.check_and_record("req-001").is_ok());
        assert!(guard.check_and_record("req-001").is_err());
        assert!(guard.check_and_record("req-002").is_ok());
    }

    #[test]
    fn redacted_exports_remove_gateway_host_identity() {
        let entries = vec![GatewayJournalEntry {
            seq: 1,
            timestamp_utc: Utc::now(),
            category: "connect".to_string(),
            target: "10.99.88.77".to_string(),
            summary: "Connected to 10.99.88.77".to_string(),
            duration_ms: 3.5,
            error_category: GatewayErrorCategory::None,
            error_detail: None,
        }];
        let csv = export_journal_csv(&entries, "10.99.88.77", true);
        assert!(!csv.contains("10.99.88.77"));
        assert!(csv.contains("192.0.2.10"));

        let json = export_journal_json(&entries, "10.99.88.77", true).unwrap();
        assert!(!json.contains("10.99.88.77"));
    }
}
