//! Clean-room LAN GPIB gateway profile abstraction and non-mutating HTTP/XML management client.
//!
//! Provides:
//! - Extensible [`GatewayProfileKind`] registry (`StandardVxi11`, `AgilentE5810A`,
//!   `PrologixEthernet`, `PrologixUsb`) with explicit [`CapabilityEvidence`] provenance.
//! - Non-mutating HTTP/XML health and identity polling for Agilent/Keysight E5810A gateways
//!   (without requiring UPnP/SSDP discovery).
//! - Explicit, operator-confirmed configuration diffing and complete-form submission for
//!   `/html/config_lan.html`, keeping mutating endpoints strictly isolated from health polling.

use crate::e5810a::{
    CapabilityBackend, CapabilityEvidence, GatewayCapabilityEntry, SessionKind,
    E5810A_A01_10_CAPABILITIES,
};
use crate::TransportError;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Supported gateway profile families in `Pandora-Gateway`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum GatewayProfileKind {
    /// Portable VXI-11 / VXI-11.2 gateway without vendor-specific extensions.
    StandardVxi11,
    /// Agilent / Keysight E5810A LAN/GPIB/RS-232 gateway with opt-in VXI-11 extensions,
    /// SICL-LAN backend, RS-232 serial port, and HTTP/XML health/config management.
    #[default]
    AgilentE5810A,
    /// Prologix GPIB-ETHERNET bridge (future/preview profile in gateway workbench).
    PrologixEthernet,
    /// Prologix GPIB-USB bridge (future/preview profile in gateway workbench).
    PrologixUsb,
}

impl GatewayProfileKind {
    pub const ALL: [Self; 4] = [
        Self::AgilentE5810A,
        Self::StandardVxi11,
        Self::PrologixEthernet,
        Self::PrologixUsb,
    ];

    pub const fn id(self) -> &'static str {
        match self {
            Self::StandardVxi11 => "standard_vxi11",
            Self::AgilentE5810A => "agilent_e5810a",
            Self::PrologixEthernet => "prologix_ethernet",
            Self::PrologixUsb => "prologix_usb",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::StandardVxi11 => "Standard VXI-11 / VXI-11.2 Gateway",
            Self::AgilentE5810A => "Agilent / Keysight E5810A LAN-GPIB Gateway",
            Self::PrologixEthernet => "Prologix GPIB-ETHERNET (Preview)",
            Self::PrologixUsb => "Prologix GPIB-USB (Preview)",
        }
    }

    pub const fn supports_vxi11(self) -> bool {
        matches!(self, Self::StandardVxi11 | Self::AgilentE5810A)
    }

    pub const fn supports_e5810a_extensions(self) -> bool {
        matches!(self, Self::AgilentE5810A)
    }

    pub const fn supports_sicl_lan(self) -> bool {
        matches!(self, Self::AgilentE5810A)
    }

    pub const fn supports_serial_port(self) -> bool {
        matches!(self, Self::AgilentE5810A)
    }

    pub const fn supports_http_management(self) -> bool {
        matches!(self, Self::AgilentE5810A)
    }

    /// Returns the explicit capability provenance table for this gateway profile.
    pub fn capabilities(self) -> &'static [GatewayCapabilityEntry] {
        match self {
            Self::StandardVxi11 => STANDARD_VXI11_CAPABILITIES,
            Self::AgilentE5810A => E5810A_A01_10_CAPABILITIES,
            Self::PrologixEthernet | Self::PrologixUsb => PROLOGIX_CAPABILITIES,
        }
    }
}

/// Capability provenance table for a portable, standards-only VXI-11 / VXI-11.2 gateway.
pub const STANDARD_VXI11_CAPABILITIES: &[GatewayCapabilityEntry] = &[
    GatewayCapabilityEntry {
        id: "vxi11.core.link_io",
        name: "VXI-11 Core Link, Write, Read, ReadSTB, Clear, Lock",
        required_session: SessionKind::GpibInstrument,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::StandardDefined,
        notes: "Standard ONC-RPC program 0x0607af v1 procedures 10..=23 with reserved flag bits = 0.",
    },
    GatewayCapabilityEntry {
        id: "vxi11.2.interface_docmd",
        name: "VXI-11.2 Table B.1 Interface Controls (Send Command, ATN, REN, Pass Control, Bus Addr, IFC, Bus Status 1..=8)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::StandardDefined,
        notes: "Portable VXI-11.2 GPIB interface controls; requires opening the GPIB interface link (e.g. gpib0).",
    },
    GatewayCapabilityEntry {
        id: "vxi11.srq_callback",
        name: "VXI-11 Interrupt Channel SRQ Monitor (0x0607b1)",
        required_session: SessionKind::GpibInstrument,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::StandardDefined,
        notes: "Standard create_intr_chan + device_enable_srq callback listener.",
    },
    GatewayCapabilityEntry {
        id: "vxi11.abort_0x0607b0",
        name: "VXI-11 Out-of-Band Abort (0x0607b0 proc 1)",
        required_session: SessionKind::Gateway,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::Unknown,
        notes: "Gateway-dependent behavior; clear/reconnect fallback is always retained.",
    },
];

/// Capability provenance table for Prologix GPIB-ETHERNET / GPIB-USB bridges.
pub const PROLOGIX_CAPABILITIES: &[GatewayCapabilityEntry] = &[
    GatewayCapabilityEntry {
        id: "prologix.gpib.io",
        name: "Prologix ++addr / ++read / ++spoll / ++clr / ++trg / ++loc",
        required_session: SessionKind::GpibInstrument,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::StandardDefined,
        notes: "Uses Pandora's existing prologix.rs transport backend; full workbench adapter planned in follow-on pass.",
    },
    GatewayCapabilityEntry {
        id: "prologix.bus.ifc_srq",
        name: "Prologix ++ifc / ++srq / ++ver Interface Commands",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::Unknown,
        notes: "Pending dedicated Prologix workbench profile qualification.",
    },
];

/// Read-only HTTP paths permitted during E5810A health & identity polling.
pub const E5810A_READONLY_HEALTH_PATHS: &[&str] = &[
    "/description.xml",
    "/agilentExtensions.xml",
    "/html/statuspage.html",
    "/html/home.html",
    "/html/get_lan_config.html",
    "/systemLog.htm",
];

/// Mutating HTTP path that MUST NEVER be fetched during read-only health polling.
pub const E5810A_MUTATING_CONFIG_PATH: &str = "/html/config_lan.html";

/// Returns `true` iff `path` is safe for non-mutating E5810A health/status polling.
///
/// Explicitly rejects `/html/config_lan.html` (whose handler triggers NVRAM unlock/save
/// even with no query parameters) and rejects `/systemLog.htm` when `submitted=on` is present
/// (which clears the gateway syslog).
pub fn is_read_only_e5810a_http_path(path: &str) -> bool {
    let trimmed = path.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("/html/config_lan.html") {
        return false;
    }
    if lower.starts_with("/systemlog.htm") && lower.contains("submitted=on") {
        return false;
    }
    let base = trimmed.split('?').next().unwrap_or(trimmed);
    E5810A_READONLY_HEALTH_PATHS
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(base))
}

/// Non-mutating health & identity snapshot collected from an E5810A gateway over HTTP/XML.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct E5810AHealthSnapshot {
    pub collected_at_utc: DateTime<Utc>,
    pub host: String,
    pub http_port: u16,
    pub reachable: bool,
    pub latency_ms: f64,
    pub model: String,
    pub hostname: String,
    pub mac_address: String,
    pub ip_address: String,
    pub serial_number: String,
    pub firmware_revision: String,
    pub fpga_revision: String,
    pub board_revision: String,
    pub bsp_revision: String,
    pub gpib_interface_name: String,
    pub rs232_interface_name: String,
    pub temperature_c: Option<f64>,
    /// Coarse integer-hour uptime reported by `/agilentExtensions.xml`.
    pub uptime_hours_coarse: Option<u64>,
    pub uptime_text: String,
    pub lan_speed: String,
    pub upnp_enabled: Option<bool>,
    pub active_sessions: Vec<String>,
    pub endpoints_polled: Vec<String>,
    pub notes: Vec<String>,
    pub error_message: Option<String>,
}

impl E5810AHealthSnapshot {
    /// Returns explicit A.01.10 UPnP/SSDP workaround guidance when UPnP is enabled or firmware is A.01.10.
    pub fn upnp_guidance(&self) -> String {
        let is_a0110 = self.firmware_revision.contains("A.01.10");
        match (self.upnp_enabled, is_a0110) {
            (Some(true), true) => "UPnP is ON (firmware A.01.10): runtime UPnP OFF alone does not stop an active SSDP listener. Recommended workaround: Save UPnP OFF + Reboot. Pandora-Gateway connects directly by IP/portmapper without UPnP.".to_string(),
            (Some(true), false) => "UPnP is ON: Pandora-Gateway connects directly by IP/portmapper and does not require UPnP. Disabling UPnP (Save + Reboot) reduces unsolicited LAN traffic.".to_string(),
            (Some(false), _) => "UPnP is OFF: Direct IP/portmapper connection active (verified UPnP-independent operation).".to_string(),
            (None, true) => "UPnP state unknown on A.01.10: if disabling UPnP, use Save UPnP OFF + Reboot (runtime toggle alone leaves SSDP active).".to_string(),
            (None, false) => "UPnP state not reported by last poll.".to_string(),
        }
    }

    /// Returns a copy with gateway-identifying host/IP/MAC/serial fields redacted for export.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        copy.host = "192.0.2.10".to_string();
        copy.hostname = "gateway-redacted".to_string();
        copy.ip_address = "192.0.2.10".to_string();
        copy.mac_address = "00:00:5E:00:53:01".to_string();
        copy.serial_number = "REDACTED-SN".to_string();
        copy
    }
}

/// Complete E5810A LAN/GPIB/RS-232 configuration form model matching `/html/config_lan.html`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct E5810ALanConfig {
    pub dhcp_enabled: bool,
    pub host_name: String,
    pub ip_address: String,
    pub subnet_mask: String,
    /// Note: E5810A uses form field name `subnetAddress` for the default gateway IP.
    pub default_gateway: String,
    pub dns_server: String,
    /// LAN idle timeout in seconds (`0` = disabled, or `>= 600`).
    pub lan_timeout_s: u32,
    /// Default I/O timeout in seconds.
    pub io_timeout_s: u32,
    pub gpib_name: String,
    pub gpib_addr: u8,
    pub gpib_lu: u8,
    pub rs232_name: String,
    pub baud_setting: u32,
    pub parity_setting: String,
    pub bits_setting: u8,
    pub stop_bits_setting: u8,
    pub flow_setting: String,
    pub srq_setting: String,
    pub description: String,
    pub upnp_enabled: bool,
}

impl Default for E5810ALanConfig {
    fn default() -> Self {
        Self {
            dhcp_enabled: false,
            host_name: "e5810a-bench".to_string(),
            ip_address: "192.0.2.10".to_string(),
            subnet_mask: "255.255.255.0".to_string(),
            default_gateway: "192.0.2.1".to_string(),
            dns_server: "192.0.2.2".to_string(),
            lan_timeout_s: 0,
            io_timeout_s: 120,
            gpib_name: "gpib0".to_string(),
            gpib_addr: 21,
            gpib_lu: 7,
            rs232_name: "COM1".to_string(),
            baud_setting: 9600,
            parity_setting: "NONE".to_string(),
            bits_setting: 8,
            stop_bits_setting: 1,
            flow_setting: "NONE".to_string(),
            srq_setting: "RI".to_string(),
            description: "Agilent E5810A LAN/GPIB Gateway".to_string(),
            upnp_enabled: false,
        }
    }
}

/// Persistence scope of a configuration change on E5810A.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfigPersistence {
    RuntimeOrSave,
    RequiresSaveAndReboot,
}

/// Single field difference between current running configuration and proposed edits.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigDiffEntry {
    pub field_name: &'static str,
    pub form_param: &'static str,
    pub current: String,
    pub proposed: String,
    pub persistence: ConfigPersistence,
    pub note: &'static str,
}

/// Explicit action button submitted to `/html/config_lan.html`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum E5810AConfigAction {
    SaveOnly,
    SaveAndReboot,
    RebootOnly,
}

impl E5810ALanConfig {
    /// Validates field bounds against E5810A firmware constraints before submission.
    pub fn validate(&self) -> Result<(), TransportError> {
        if self.host_name.len() > 35 {
            return Err(TransportError::Io(
                "hostName exceeds E5810A 35-character limit".into(),
            ));
        }
        if self.lan_timeout_s != 0 && self.lan_timeout_s < 600 {
            return Err(TransportError::Io(
                "lanTO must be 0 (disabled) or >= 600 seconds".into(),
            ));
        }
        if self.gpib_name.is_empty() || self.gpib_name.len() > 15 {
            return Err(TransportError::Io(
                "gpibName must be 1..=15 characters".into(),
            ));
        }
        if self.gpib_addr > 30 {
            return Err(TransportError::Io("gpibAddr must be in 0..=30".into()));
        }
        if self.gpib_lu < 2 {
            return Err(TransportError::Io("gpibLU must be in 2..=255".into()));
        }
        if self.rs232_name.is_empty() || self.rs232_name.len() > 15 {
            return Err(TransportError::Io(
                "rs232Name must be 1..=15 characters".into(),
            ));
        }
        if !(300..=115_200).contains(&self.baud_setting) {
            return Err(TransportError::Io(
                "BaudSetting must be in 300..=115200".into(),
            ));
        }
        if !matches!(
            self.parity_setting.as_str(),
            "NONE" | "EVEN" | "ODD" | "MARK" | "SPACE"
        ) {
            return Err(TransportError::Io(format!(
                "Invalid ParitySetting '{}'",
                self.parity_setting
            )));
        }
        if !(5..=8).contains(&self.bits_setting) {
            return Err(TransportError::Io("BitsSetting must be in 5..=8".into()));
        }
        if !(1..=2).contains(&self.stop_bits_setting) {
            return Err(TransportError::Io("StopBitsSetting must be 1 or 2".into()));
        }
        if !matches!(
            self.flow_setting.as_str(),
            "NONE" | "XON" | "RTS-CTS" | "DTR-DSR"
        ) {
            return Err(TransportError::Io(format!(
                "Invalid FlowSetting '{}'",
                self.flow_setting
            )));
        }
        if !matches!(self.srq_setting.as_str(), "RI" | "DSR" | "DCD" | "CTS") {
            return Err(TransportError::Io(format!(
                "Invalid SrqSetting '{}'",
                self.srq_setting
            )));
        }
        if self.description.len() > 39 {
            return Err(TransportError::Io(
                "description exceeds E5810A 39-character limit".into(),
            ));
        }
        Ok(())
    }

    /// Computes field-by-field differences between `self` (current) and `proposed`.
    pub fn diff(&self, proposed: &Self) -> Vec<ConfigDiffEntry> {
        let mut out = Vec::new();
        let mut check = |field_name: &'static str,
                         form_param: &'static str,
                         cur: String,
                         prop: String,
                         persistence: ConfigPersistence,
                         note: &'static str| {
            if cur != prop {
                out.push(ConfigDiffEntry {
                    field_name,
                    form_param,
                    current: cur,
                    proposed: prop,
                    persistence,
                    note,
                });
            }
        };
        check(
            "DHCP",
            "dhcpSetting",
            self.dhcp_enabled.to_string(),
            proposed.dhcp_enabled.to_string(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Network addressing takes effect after Save & Reboot.",
        );
        check(
            "Hostname",
            "hostName",
            self.host_name.clone(),
            proposed.host_name.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Max 35 chars; persists across reboot.",
        );
        check(
            "IP Address",
            "ipAddress",
            self.ip_address.clone(),
            proposed.ip_address.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Changing IP requires reconnect after Save & Reboot.",
        );
        check(
            "Subnet Mask",
            "subnetMask",
            self.subnet_mask.clone(),
            proposed.subnet_mask.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Persists after Save & Reboot.",
        );
        check(
            "Default Gateway",
            "subnetAddress",
            self.default_gateway.clone(),
            proposed.default_gateway.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "E5810A form parameter name is subnetAddress.",
        );
        check(
            "DNS Server",
            "DNSserver",
            self.dns_server.clone(),
            proposed.dns_server.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Persists after Save & Reboot.",
        );
        check(
            "LAN Timeout (s)",
            "lanTO",
            self.lan_timeout_s.to_string(),
            proposed.lan_timeout_s.to_string(),
            ConfigPersistence::RuntimeOrSave,
            "0 disables idle timeout; otherwise >= 600 s.",
        );
        check(
            "I/O Timeout (s)",
            "ioTO",
            self.io_timeout_s.to_string(),
            proposed.io_timeout_s.to_string(),
            ConfigPersistence::RuntimeOrSave,
            "Default gateway-side I/O timeout.",
        );
        check(
            "GPIB Interface Name",
            "gpibName",
            self.gpib_name.clone(),
            proposed.gpib_name.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "SICL / VXI-11 interface name (max 15 chars).",
        );
        check(
            "GPIB Controller Addr",
            "gpibAddr",
            self.gpib_addr.to_string(),
            proposed.gpib_addr.to_string(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Controller primary address (0..=30).",
        );
        check(
            "GPIB Logical Unit",
            "gpibLU",
            self.gpib_lu.to_string(),
            proposed.gpib_lu.to_string(),
            ConfigPersistence::RequiresSaveAndReboot,
            "SICL logical unit (2..=255).",
        );
        check(
            "RS-232 Interface Name",
            "rs232Name",
            self.rs232_name.clone(),
            proposed.rs232_name.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "SICL RS-232 port name (e.g. COM1).",
        );
        check(
            "RS-232 Baud",
            "BaudSetting",
            self.baud_setting.to_string(),
            proposed.baud_setting.to_string(),
            ConfigPersistence::RuntimeOrSave,
            "300..=115200 bps.",
        );
        check(
            "RS-232 Parity",
            "ParitySetting",
            self.parity_setting.clone(),
            proposed.parity_setting.clone(),
            ConfigPersistence::RuntimeOrSave,
            "NONE / EVEN / ODD / MARK / SPACE.",
        );
        check(
            "RS-232 Data Bits",
            "BitsSetting",
            self.bits_setting.to_string(),
            proposed.bits_setting.to_string(),
            ConfigPersistence::RuntimeOrSave,
            "5..=8 bits.",
        );
        check(
            "RS-232 Stop Bits",
            "StopBitsSetting",
            self.stop_bits_setting.to_string(),
            proposed.stop_bits_setting.to_string(),
            ConfigPersistence::RuntimeOrSave,
            "1 or 2 stop bits.",
        );
        check(
            "RS-232 Flow Control",
            "FlowSetting",
            self.flow_setting.clone(),
            proposed.flow_setting.clone(),
            ConfigPersistence::RuntimeOrSave,
            "NONE / XON / RTS-CTS / DTR-DSR.",
        );
        check(
            "RS-232 SRQ Line",
            "SrqSetting",
            self.srq_setting.clone(),
            proposed.srq_setting.clone(),
            ConfigPersistence::RuntimeOrSave,
            "RI / DSR / DCD / CTS.",
        );
        check(
            "Description",
            "description",
            self.description.clone(),
            proposed.description.clone(),
            ConfigPersistence::RequiresSaveAndReboot,
            "Max 39 chars.",
        );
        check(
            "UPnP Discovery",
            "UPnPSetting",
            self.upnp_enabled.to_string(),
            proposed.upnp_enabled.to_string(),
            ConfigPersistence::RequiresSaveAndReboot,
            "On A.01.10, Save UPnP OFF + Reboot is required to stop SSDP.",
        );
        out
    }

    /// Serializes ALL exact case-sensitive E5810A form fields so partial synthetic
    /// submissions can never overwrite UPnP or description defaults.
    pub fn to_form_urlencoded(&self, action: E5810AConfigAction) -> String {
        let mut pairs: Vec<(&str, String)> = vec![
            (
                "dhcpSetting",
                if self.dhcp_enabled { "1" } else { "0" }.to_string(),
            ),
            ("hostName", self.host_name.clone()),
            ("ipAddress", self.ip_address.clone()),
            ("subnetMask", self.subnet_mask.clone()),
            ("subnetAddress", self.default_gateway.clone()),
            ("DNSserver", self.dns_server.clone()),
            ("lanTO", self.lan_timeout_s.to_string()),
            ("ioTO", self.io_timeout_s.to_string()),
            ("gpibName", self.gpib_name.clone()),
            ("gpibAddr", self.gpib_addr.to_string()),
            ("gpibLU", self.gpib_lu.to_string()),
            ("rs232Name", self.rs232_name.clone()),
            ("BaudSetting", self.baud_setting.to_string()),
            ("ParitySetting", self.parity_setting.clone()),
            ("BitsSetting", self.bits_setting.to_string()),
            ("StopBitsSetting", self.stop_bits_setting.to_string()),
            ("FlowSetting", self.flow_setting.clone()),
            ("SrqSetting", self.srq_setting.clone()),
            ("description", self.description.clone()),
            (
                "UPnPSetting",
                if self.upnp_enabled { "1" } else { "0" }.to_string(),
            ),
        ];
        match action {
            E5810AConfigAction::SaveOnly => pairs.push(("Save", "Save".to_string())),
            E5810AConfigAction::SaveAndReboot => {
                pairs.push(("Save", "Save".to_string()));
                pairs.push(("Reboot", "Reboot".to_string()));
            }
            E5810AConfigAction::RebootOnly => pairs.push(("Reboot", "Reboot".to_string())),
        }
        pairs
            .into_iter()
            .map(|(k, v)| format!("{}={}", k, form_urlencode(&v)))
            .collect::<Vec<_>>()
            .join("&")
    }
}

fn form_urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn http_request_plain(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> Result<(u16, String), TransportError> {
    let addr = format!("{}:{}", host, port)
        .to_socket_addrs()
        .map_err(|e| TransportError::Io(format!("Resolve {host}:{port} failed: {e}")))?
        .next()
        .ok_or_else(|| TransportError::Io(format!("No socket address for {host}:{port}")))?;
    let mut stream = TcpStream::connect_timeout(&addr, timeout)
        .map_err(|e| TransportError::Io(format!("HTTP connect {host}:{port} failed: {e}")))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    let req = if let Some(payload) = body {
        format!(
            "{method} {path} HTTP/1.0\r\nHost: {host}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!("{method} {path} HTTP/1.0\r\nHost: {host}\r\nConnection: close\r\n\r\n")
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| TransportError::Io(format!("HTTP write {path} failed: {e}")))?;

    let mut raw = Vec::new();
    let _ = stream.read_to_end(&mut raw);
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (header_block, body_part) = text
        .split_once("\r\n\r\n")
        .or_else(|| text.split_once("\n\n"))
        .unwrap_or((text.as_str(), ""));
    let status_code = header_block
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    Ok((status_code, body_part.to_string()))
}

fn extract_xml_tag(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let start = xml.find(&open)? + open.len();
    let end = xml[start..].find(&close)? + start;
    let val = xml[start..end].trim();
    if val.is_empty() {
        None
    } else {
        Some(val.to_string())
    }
}

fn extract_html_input_value(html: &str, field_name: &str) -> Option<String> {
    let needle = format!("name=\"{}\"", field_name);
    let needle_sq = format!("name='{}'", field_name);
    let pos = html.find(&needle).or_else(|| html.find(&needle_sq))?;
    let window = &html[pos..html.len().min(pos + 256)];
    let end_tag = window.find('>').unwrap_or(window.len());
    let tag_slice = &window[..end_tag];
    if let Some(vpos) = tag_slice.find("value=\"") {
        let rest = &tag_slice[vpos + 7..];
        let end = rest.find('"')?;
        return Some(rest[..end].to_string());
    }
    if let Some(vpos) = tag_slice.find("value='") {
        let rest = &tag_slice[vpos + 7..];
        let end = rest.find('\'')?;
        return Some(rest[..end].to_string());
    }
    None
}

fn extract_html_checkbox_checked(html: &str, field_name: &str) -> Option<bool> {
    let needle = format!("name=\"{}\"", field_name);
    let needle_sq = format!("name='{}'", field_name);
    let pos = html.find(&needle).or_else(|| html.find(&needle_sq))?;
    let window = &html[pos..html.len().min(pos + 256)];
    let end_tag = window.find('>').unwrap_or(window.len());
    let tag_slice = window[..end_tag].to_ascii_lowercase();
    Some(tag_slice.contains("checked"))
}

/// Parses an E5810A `/agilentExtensions.xml` payload into snapshot fields.
pub fn parse_e5810a_extensions_xml(xml: &str, snap: &mut E5810AHealthSnapshot) {
    if let Some(v) = extract_xml_tag(xml, "modelName")
        .or_else(|| extract_xml_tag(xml, "Model"))
        .or_else(|| extract_xml_tag(xml, "modelNumber"))
    {
        snap.model = v;
    }
    if let Some(v) = extract_xml_tag(xml, "hostName").or_else(|| extract_xml_tag(xml, "hostname")) {
        snap.hostname = v;
    }
    if let Some(v) = extract_xml_tag(xml, "ipAddress").or_else(|| extract_xml_tag(xml, "IPAddress"))
    {
        snap.ip_address = v;
    }
    if let Some(v) =
        extract_xml_tag(xml, "macAddress").or_else(|| extract_xml_tag(xml, "MACAddress"))
    {
        snap.mac_address = v;
    }
    if let Some(v) =
        extract_xml_tag(xml, "serialNumber").or_else(|| extract_xml_tag(xml, "SerialNumber"))
    {
        snap.serial_number = v;
    }
    if let Some(v) = extract_xml_tag(xml, "firmwareRevision")
        .or_else(|| extract_xml_tag(xml, "FirmwareRevision"))
    {
        snap.firmware_revision = v;
    }
    if let Some(v) =
        extract_xml_tag(xml, "fpgaRevision").or_else(|| extract_xml_tag(xml, "FPGARevision"))
    {
        snap.fpga_revision = v;
    }
    if let Some(v) =
        extract_xml_tag(xml, "boardRevision").or_else(|| extract_xml_tag(xml, "BoardRevision"))
    {
        snap.board_revision = v;
    }
    if let Some(v) =
        extract_xml_tag(xml, "bspRevision").or_else(|| extract_xml_tag(xml, "BSPRevision"))
    {
        snap.bsp_revision = v;
    }
    if let Some(v) = extract_xml_tag(xml, "gpibName").or_else(|| extract_xml_tag(xml, "GPIBName")) {
        snap.gpib_interface_name = v;
    }
    if let Some(v) = extract_xml_tag(xml, "rs232Name").or_else(|| extract_xml_tag(xml, "RS232Name"))
    {
        snap.rs232_interface_name = v;
    }
    if let Some(v) =
        extract_xml_tag(xml, "temperature").or_else(|| extract_xml_tag(xml, "Temperature"))
    {
        let num_str: String = v
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.' || *c == '-' || *c == '+')
            .collect();
        if let Ok(temp) = num_str.parse::<f64>() {
            snap.temperature_c = Some(temp);
        }
    }
    if let Some(v) = extract_xml_tag(xml, "uptime").or_else(|| extract_xml_tag(xml, "Uptime")) {
        snap.uptime_text = v.clone();
        let digits: String = v.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(hours) = digits.parse::<u64>() {
            snap.uptime_hours_coarse = Some(hours);
        }
    }
    if let Some(v) = extract_xml_tag(xml, "upnpEnabled")
        .or_else(|| extract_xml_tag(xml, "UPnP"))
        .or_else(|| extract_xml_tag(xml, "UPnPEnabled"))
    {
        let lower = v.to_ascii_lowercase();
        snap.upnp_enabled =
            Some(lower == "1" || lower == "true" || lower == "on" || lower == "yes");
    }
}

/// Polls E5810A strictly non-mutating HTTP/XML endpoints to gather identity, firmware,
/// temperature, uptime, and service status. Never touches `/html/config_lan.html` or
/// `/systemLog.htm?submitted=on`.
pub fn poll_e5810a_health_readonly(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<E5810AHealthSnapshot, TransportError> {
    let start = std::time::Instant::now();
    let mut snap = E5810AHealthSnapshot {
        collected_at_utc: Utc::now(),
        host: host.to_string(),
        http_port: port,
        reachable: false,
        latency_ms: 0.0,
        model: "Agilent E5810A".to_string(),
        hostname: String::new(),
        mac_address: String::new(),
        ip_address: host.to_string(),
        serial_number: String::new(),
        firmware_revision: String::new(),
        fpga_revision: String::new(),
        board_revision: String::new(),
        bsp_revision: String::new(),
        gpib_interface_name: "gpib0".to_string(),
        rs232_interface_name: "COM1".to_string(),
        temperature_c: None,
        uptime_hours_coarse: None,
        uptime_text: String::new(),
        lan_speed: String::new(),
        upnp_enabled: None,
        active_sessions: Vec::new(),
        endpoints_polled: Vec::new(),
        notes: vec![
            "Read-only poll: /html/config_lan.html and syslog clear were intentionally skipped."
                .to_string(),
        ],
        error_message: None,
    };

    let poll_paths = [
        "/agilentExtensions.xml",
        "/description.xml",
        "/html/statuspage.html",
        "/html/home.html",
    ];
    let mut any_ok = false;
    let mut last_err = None;
    for path in poll_paths {
        debug_assert!(is_read_only_e5810a_http_path(path));
        match http_request_plain(host, port, "GET", path, None, timeout) {
            Ok((status, body)) if (200..300).contains(&status) => {
                any_ok = true;
                snap.endpoints_polled.push(format!("{path} ({status})"));
                if path.ends_with(".xml") {
                    parse_e5810a_extensions_xml(&body, &mut snap);
                } else if path.contains("statuspage") && snap.lan_speed.is_empty() {
                    if body.contains("100") && body.contains("Mbps") {
                        snap.lan_speed = "100 Mbps".to_string();
                    } else if body.contains("10") && body.contains("Mbps") {
                        snap.lan_speed = "10 Mbps".to_string();
                    }
                }
            }
            Ok((status, _)) => {
                snap.endpoints_polled
                    .push(format!("{path} (HTTP {status})"));
            }
            Err(err) => {
                last_err = Some(err.to_string());
            }
        }
    }

    snap.reachable = any_ok;
    snap.latency_ms = start.elapsed().as_secs_f64() * 1000.0;
    if !any_ok {
        snap.error_message = last_err.or_else(|| Some("Gateway HTTP unreachable".to_string()));
    }
    Ok(snap)
}

/// Fetches the current running E5810A configuration from the read-only `/html/get_lan_config.html` endpoint.
pub fn fetch_e5810a_running_config(
    host: &str,
    port: u16,
    timeout: Duration,
) -> Result<E5810ALanConfig, TransportError> {
    let path = "/html/get_lan_config.html";
    if !is_read_only_e5810a_http_path(path) {
        return Err(TransportError::Io(
            "Refusing non-readonly path in fetch_e5810a_running_config".into(),
        ));
    }
    let (status, body) = http_request_plain(host, port, "GET", path, None, timeout)?;
    if !(200..300).contains(&status) {
        return Err(TransportError::Io(format!(
            "GET {path} returned HTTP {status}"
        )));
    }
    let mut cfg = E5810ALanConfig::default();
    if let Some(v) = extract_html_checkbox_checked(&body, "dhcpSetting") {
        cfg.dhcp_enabled = v;
    }
    if let Some(v) = extract_html_input_value(&body, "hostName") {
        cfg.host_name = v;
    }
    if let Some(v) = extract_html_input_value(&body, "ipAddress") {
        cfg.ip_address = v;
    }
    if let Some(v) = extract_html_input_value(&body, "subnetMask") {
        cfg.subnet_mask = v;
    }
    if let Some(v) = extract_html_input_value(&body, "subnetAddress") {
        cfg.default_gateway = v;
    }
    if let Some(v) = extract_html_input_value(&body, "DNSserver") {
        cfg.dns_server = v;
    }
    if let Some(v) = extract_html_input_value(&body, "lanTO").and_then(|s| s.parse().ok()) {
        cfg.lan_timeout_s = v;
    }
    if let Some(v) = extract_html_input_value(&body, "ioTO").and_then(|s| s.parse().ok()) {
        cfg.io_timeout_s = v;
    }
    if let Some(v) = extract_html_input_value(&body, "gpibName") {
        cfg.gpib_name = v;
    }
    if let Some(v) = extract_html_input_value(&body, "gpibAddr").and_then(|s| s.parse().ok()) {
        cfg.gpib_addr = v;
    }
    if let Some(v) = extract_html_input_value(&body, "gpibLU").and_then(|s| s.parse().ok()) {
        cfg.gpib_lu = v;
    }
    if let Some(v) = extract_html_input_value(&body, "rs232Name") {
        cfg.rs232_name = v;
    }
    if let Some(v) = extract_html_input_value(&body, "BaudSetting").and_then(|s| s.parse().ok()) {
        cfg.baud_setting = v;
    }
    if let Some(v) = extract_html_input_value(&body, "description") {
        cfg.description = v;
    }
    if let Some(v) = extract_html_checkbox_checked(&body, "UPnPSetting") {
        cfg.upnp_enabled = v;
    }
    Ok(cfg)
}

/// Applies an operator-confirmed complete E5810A configuration to `/html/config_lan.html`.
///
/// Requires `operator_confirmed == true` and validates all E5810A parameter constraints
/// before sending any mutating HTTP request.
pub fn apply_e5810a_lan_config(
    host: &str,
    port: u16,
    config: &E5810ALanConfig,
    action: E5810AConfigAction,
    operator_confirmed: bool,
    timeout: Duration,
) -> Result<String, TransportError> {
    if !operator_confirmed {
        return Err(TransportError::Io(
            "Explicit operator confirmation is required before submitting /html/config_lan.html"
                .into(),
        ));
    }
    config.validate()?;
    let payload = config.to_form_urlencoded(action);
    let (status, _body) = http_request_plain(
        host,
        port,
        "POST",
        E5810A_MUTATING_CONFIG_PATH,
        Some(&payload),
        timeout,
    )?;
    if !(200..400).contains(&status) {
        return Err(TransportError::Io(format!(
            "POST {E5810A_MUTATING_CONFIG_PATH} returned HTTP {status}"
        )));
    }
    Ok(format!(
        "Submitted complete E5810A configuration ({action:?}) — HTTP {status}"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::thread;

    #[test]
    fn readonly_path_guard_blocks_mutating_endpoints() {
        assert!(is_read_only_e5810a_http_path("/description.xml"));
        assert!(is_read_only_e5810a_http_path("/agilentExtensions.xml"));
        assert!(is_read_only_e5810a_http_path("/html/statuspage.html"));
        assert!(is_read_only_e5810a_http_path("/html/home.html"));
        assert!(is_read_only_e5810a_http_path("/html/get_lan_config.html"));
        assert!(is_read_only_e5810a_http_path("/systemLog.htm"));
        assert!(!is_read_only_e5810a_http_path("/html/config_lan.html"));
        assert!(!is_read_only_e5810a_http_path(
            "/html/config_lan.html?Save=Save"
        ));
        assert!(!is_read_only_e5810a_http_path(
            "/systemLog.htm?submitted=on"
        ));
    }

    #[test]
    fn config_diff_and_complete_form_serialization() {
        let current = E5810ALanConfig::default();
        let mut proposed = current.clone();
        proposed.upnp_enabled = true;
        proposed.gpib_addr = 18;
        proposed.default_gateway = "192.0.2.254".to_string();

        let diffs = current.diff(&proposed);
        assert_eq!(diffs.len(), 3);
        assert!(diffs.iter().any(|d| d.form_param == "UPnPSetting"));
        assert!(diffs.iter().any(|d| d.form_param == "gpibAddr"));
        assert!(diffs.iter().any(|d| d.form_param == "subnetAddress"));

        let form = proposed.to_form_urlencoded(E5810AConfigAction::SaveAndReboot);
        assert!(form.contains("UPnPSetting=1"));
        assert!(form.contains("gpibAddr=18"));
        assert!(form.contains("subnetAddress=192.0.2.254"));
        assert!(form.contains("Save=Save"));
        assert!(form.contains("Reboot=Reboot"));
        assert!(form.contains("description="));
    }

    #[test]
    fn readonly_health_poll_parses_xml_and_never_touches_config_lan() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind mock http");
        let port = listener.local_addr().expect("addr").port();
        let seen_paths: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen_paths);

        let handle = thread::spawn(move || {
            for _ in 0..4 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0u8; 2048];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req
                        .lines()
                        .next()
                        .and_then(|l| l.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_string();
                    seen_clone.lock().unwrap().push(path.clone());
                    let body = if path == "/agilentExtensions.xml" {
                        "<ext><modelName>E5810A</modelName><hostName>bench-gw</hostName><firmwareRevision>A.01.10</firmwareRevision><temperature>38.5 C</temperature><uptime>142 hours</uptime><upnpEnabled>false</upnpEnabled></ext>"
                    } else if path == "/html/statuspage.html" {
                        "<html><body>LAN Speed: 100 Mbps</body></html>"
                    } else {
                        "<html><body>OK</body></html>"
                    };
                    let resp = format!(
                        "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let snap = poll_e5810a_health_readonly("127.0.0.1", port, Duration::from_secs(2))
            .expect("poll succeeds");
        handle.join().expect("server thread");

        assert!(snap.reachable);
        assert_eq!(snap.firmware_revision, "A.01.10");
        assert_eq!(snap.temperature_c, Some(38.5));
        assert_eq!(snap.uptime_hours_coarse, Some(142));
        assert_eq!(snap.upnp_enabled, Some(false));
        assert_eq!(snap.lan_speed, "100 Mbps");

        let paths = seen_paths.lock().unwrap();
        assert!(!paths.iter().any(|p| p.contains("config_lan")));
        assert!(!paths.iter().any(|p| p.contains("submitted=on")));
    }

    #[test]
    fn apply_config_requires_explicit_operator_confirmation() {
        let cfg = E5810ALanConfig::default();
        let err = apply_e5810a_lan_config(
            "127.0.0.1",
            80,
            &cfg,
            E5810AConfigAction::SaveOnly,
            false,
            Duration::from_millis(100),
        )
        .expect_err("must reject unconfirmed submit");
        assert!(err.to_string().contains("confirmation"));
    }
}
