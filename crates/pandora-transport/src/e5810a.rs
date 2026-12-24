//! Opt-in Agilent/Keysight E5810A VXI-11 extensions and structured capability provenance.
//!
//! Portable VXI-11 sessions (`Vxi11Session` and `Vxi11InterfaceSession`) never emit vendor
//! `device_docmd` IDs or non-zero reserved flag bits on their own. Callers that explicitly
//! target an E5810A gateway opt into these extensions via [`E5810AVxi11`].

use crate::vxi11::{Vxi11InterfaceSession, Vxi11Session, VXI11_DOCMD_BUS_STATUS};
use crate::TransportError;
use serde::{Deserialize, Serialize};
use std::time::Duration;

// Opt-in E5810A / SICL `device_docmd` command IDs forwarded over VXI-11.
pub const E5810A_DOCMD_DEVICE_ADDR_SEL: i32 = 0x05;
pub const E5810A_DOCMD_INTERFACE_TYPE: i32 = 0x06;
pub const E5810A_DOCMD_SESSION_TYPE: i32 = 0x07;
pub const E5810A_DOCMD_DEVICE_ADDRESSES: i32 = 0x08;
pub const E5810A_DOCMD_LOGICAL_UNIT: i32 = 0x09;
pub const E5810A_DOCMD_TRANSFER_HINT: i32 = 0x0c;
pub const E5810A_DOCMD_DRIVER_VERSION: i32 = 0x0f;
pub const E5810A_DOCMD_SUPPORTED_HINTS: i32 = 0x10;
pub const E5810A_DOCMD_GPIB_BUFFER_SIZE: i32 = 0x13;
pub const E5810A_DOCMD_CHECK_SRQ_STATE: i32 = 0x2000e;
pub const E5810A_DOCMD_PULSE_IFC: i32 = 0x2000f;

/// E5810A `Bus Status` (`0x20001`) packed board word selector (`9`, outside VXI-11.2 `1..=8`).
pub const E5810A_BUS_STATUS_PACKED_SELECTOR: u16 = 9;

/// Provenance classification for a gateway capability (distinct from a single boolean).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CapabilityEvidence {
    /// Defined by the published VXI-11 / VXI-11.2 specification.
    StandardDefined,
    /// Present in E5810A firmware and reachable over the specified backend.
    FirmwarePresent,
    /// Present in firmware, but blocked by the E5810A VXI-11 wrapper (requires SICL/LAN).
    WrapperBlocked,
    /// Verified against physical gateway hardware.
    HardwareVerified,
    /// Observed degraded, unreliable, or unqualified in firmware/hardware behavior.
    FailedOrDegraded,
    /// Not yet characterized or intentionally left unpolled.
    Unknown,
}

/// Session scope required by a gateway operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SessionKind {
    Gateway,
    GpibInterface,
    GpibInstrument,
    SerialInterface,
    Serial488Instrument,
}

/// Transport backend used to invoke a capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CapabilityBackend {
    PortableVxi11,
    E5810AVxi11Extension,
    SiclLan,
    Vxi11AndSiclLan,
}

/// Single capability descriptor entry with provenance and session requirements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GatewayCapabilityEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub required_session: SessionKind,
    pub backend: CapabilityBackend,
    pub evidence: CapabilityEvidence,
    pub notes: &'static str,
}

/// Explicit capability provenance table for Keysight/Agilent E5810A (firmware A.01.10).
///
/// Distinguishes standard VXI-11, VXI-forwarded E5810A extensions, VXI-wrapper-blocked
/// SICL-only operations (`0x0607ac`), and degraded/unqualified abort (`0x0607b0`).
pub const E5810A_A01_10_CAPABILITIES: &[GatewayCapabilityEntry] = &[
    GatewayCapabilityEntry {
        id: "vxi11.core.link_io",
        name: "VXI-11 Core Link, Write, Read, ReadSTB, Clear, Lock",
        required_session: SessionKind::GpibInstrument,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::StandardDefined,
        notes: "Standard VXI-11 program 0x0607af v1 procedures 10..=23 with reserved flag bits = 0.",
    },
    GatewayCapabilityEntry {
        id: "vxi11.2.interface_docmd",
        name: "VXI-11.2 Table B.1 Interface Controls (0x20000..0x20004, 0x2000a, 0x20010, Bus Status 1..=8)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::StandardDefined,
        notes: "Standard VXI-11.2 GPIB interface device_docmd operations; safe in portable mode.",
    },
    GatewayCapabilityEntry {
        id: "vxi11.abort_0x0607b0",
        name: "VXI-11 Out-of-Band Abort (0x0607b0 proc 1)",
        required_session: SessionKind::Gateway,
        backend: CapabilityBackend::PortableVxi11,
        evidence: CapabilityEvidence::FailedOrDegraded,
        notes: "VXI-11 abortPort/0x0607b0 and SICL/LAN 0x0607ad are treated as degraded/unqualified on E5810A A.01.10; clear/reconnect fallback is required.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.vxi11.bus_status_sel9",
        name: "Packed Bus Status Selector 9 (0x20001[9])",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::E5810AVxi11Extension,
        evidence: CapabilityEvidence::FirmwarePresent,
        notes: "Opt-in E5810A extension returning packed 16-bit board status word (SRQ/NDAC/REN/CIC/Talker/Listener).",
    },
    GatewayCapabilityEntry {
        id: "e5810a.vxi11.session_introspection",
        name: "Generic SICL Session Introspection & Hints (0x05..0x10, 0x13)",
        required_session: SessionKind::GpibInstrument,
        backend: CapabilityBackend::E5810AVxi11Extension,
        evidence: CapabilityEvidence::FirmwarePresent,
        notes: "Forwarded by E5810A VXI-11 device_docmd with full in/out buffers and network_order=true; 0x05 and 0x08 require a device session.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.vxi11.check_srq_state",
        name: "Check/Service SRQ State (0x2000e)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::E5810AVxi11Extension,
        evidence: CapabilityEvidence::FirmwarePresent,
        notes: "Opt-in VXI-11 interface docmd; may mutate internal SRQ state on E5810A.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.vxi11.pulse_ifc",
        name: "Pulse IFC Extension (0x2000f)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::E5810AVxi11Extension,
        evidence: CapabilityEvidence::FirmwarePresent,
        notes: "Opt-in E5810A alias; prefer standard VXI-11.2 0x20010 in portable mode.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.sicl.parallel_poll",
        name: "GPIB Parallel Poll & Config (0x20005, 0x20006, 0x2000b)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::SiclLan,
        evidence: CapabilityEvidence::WrapperBlocked,
        notes: "Blocked by E5810A VXI-11 wrapper; requires isolated SICL/LAN (0x0607ac) LAN_DOCMD.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.sicl.local_lockout",
        name: "GPIB Local Lockout (0x20008)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::SiclLan,
        evidence: CapabilityEvidence::WrapperBlocked,
        notes: "Blocked by E5810A VXI-11 wrapper; requires isolated SICL/LAN (0x0607ac) LAN_DOCMD.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.sicl.t1_delay",
        name: "GPIB T1 Delay Read/Set (0x2000c, 0x2000d)",
        required_session: SessionKind::GpibInterface,
        backend: CapabilityBackend::SiclLan,
        evidence: CapabilityEvidence::WrapperBlocked,
        notes: "Blocked by E5810A VXI-11 wrapper; quantizes to 30.3 ns clock ticks (350..=2400 ns) via SICL/LAN.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.sicl.serial_com1",
        name: "External RS-232 COM1 / COM1,488 Controls (0x40000..0x40008)",
        required_session: SessionKind::SerialInterface,
        backend: CapabilityBackend::SiclLan,
        evidence: CapabilityEvidence::WrapperBlocked,
        notes: "Serial interface controls are only exposed on SICL/LAN (0x0607ac); COM1 differs from COM1,488.",
    },
    GatewayCapabilityEntry {
        id: "e5810a.sicl.serial_diag_99",
        name: "Serial Console Diagnostic Selector 99",
        required_session: SessionKind::SerialInterface,
        backend: CapabilityBackend::SiclLan,
        evidence: CapabilityEvidence::Unknown,
        notes: "Console diagnostic print side-effect; never exposed or polled in status queries.",
    },
];

/// Looks up an E5810A capability entry by stable capability identifier.
pub fn lookup_e5810a_capability(id: &str) -> Option<&'static GatewayCapabilityEntry> {
    E5810A_A01_10_CAPABILITIES
        .iter()
        .find(|entry| entry.id == id)
}

/// Returns all E5810A capability entries matching a given provenance classification.
pub fn e5810a_capabilities_with_evidence(
    evidence: CapabilityEvidence,
) -> Vec<&'static GatewayCapabilityEntry> {
    E5810A_A01_10_CAPABILITIES
        .iter()
        .filter(|entry| entry.evidence == evidence)
        .collect()
}

/// Decoded E5810A packed board status word from `device_docmd` `0x20001` selector `9`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct E5810APackedBusStatus {
    pub raw: u16,
    pub srq: bool,
    pub ndac: bool,
    pub ren: bool,
    pub cic: bool,
    pub talker: bool,
    pub listener: bool,
}

impl E5810APackedBusStatus {
    pub const BIT_SRQ: u16 = 0x0001;
    pub const BIT_NDAC: u16 = 0x0002;
    pub const BIT_REN: u16 = 0x0100;
    pub const BIT_CIC: u16 = 0x0400;
    pub const BIT_TALKER: u16 = 0x0800;
    pub const BIT_LISTENER: u16 = 0x1000;
    pub const KNOWN_MASK: u16 = Self::BIT_SRQ
        | Self::BIT_NDAC
        | Self::BIT_REN
        | Self::BIT_CIC
        | Self::BIT_TALKER
        | Self::BIT_LISTENER;

    pub const fn from_raw(raw: u16) -> Self {
        Self {
            raw,
            srq: (raw & Self::BIT_SRQ) != 0,
            ndac: (raw & Self::BIT_NDAC) != 0,
            ren: (raw & Self::BIT_REN) != 0,
            cic: (raw & Self::BIT_CIC) != 0,
            talker: (raw & Self::BIT_TALKER) != 0,
            listener: (raw & Self::BIT_LISTENER) != 0,
        }
    }

    /// Preserved raw bits outside the documented SRQ/NDAC/REN/CIC/Talker/Listener mask.
    pub const fn remaining_bits(self) -> u16 {
        self.raw & !Self::KNOWN_MASK
    }
}

/// Selector for E5810A `device_docmd` `0x05` (device address/status query).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum E5810ADeviceAddressSelector {
    Primary = 1,
    Secondary = 2,
}

/// Interface type reported by E5810A `device_docmd` `0x06`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E5810AInterfaceType {
    Gpib,
    Other(u32),
}

impl E5810AInterfaceType {
    pub const fn from_u32(val: u32) -> Self {
        match val {
            1 => Self::Gpib,
            other => Self::Other(other),
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Gpib => 1,
            Self::Other(val) => val,
        }
    }
}

/// Session type reported by E5810A `device_docmd` `0x07`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum E5810ASessionType {
    Interface,
    Device,
    Commander,
    Mapped,
    Unknown(u32),
}

impl E5810ASessionType {
    pub const fn from_u32(val: u32) -> Self {
        match val {
            1 => Self::Interface,
            2 => Self::Device,
            3 => Self::Commander,
            4 => Self::Mapped,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_u32(self) -> u32 {
        match self {
            Self::Interface => 1,
            Self::Device => 2,
            Self::Commander => 3,
            Self::Mapped => 4,
            Self::Unknown(val) => val,
        }
    }
}

/// Primary and secondary address pair returned by E5810A `device_docmd` `0x08`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct E5810ADeviceAddresses {
    pub primary: u32,
    pub secondary: u32,
}

/// Driver `(major, minor)` version tuple returned by E5810A `device_docmd` `0x0f`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct E5810ADriverVersion {
    pub major: u16,
    pub minor: u16,
}

/// Internal transport abstraction over VXI-11 sessions that expose `device_docmd`.
pub trait Vxi11DocmdTransport {
    fn exec_docmd(
        &mut self,
        cmd: i32,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError>;
}

impl Vxi11DocmdTransport for Vxi11Session {
    fn exec_docmd(
        &mut self,
        cmd: i32,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        self.device_docmd(cmd, datasize, data_in, timeout)
    }
}

impl Vxi11DocmdTransport for Vxi11InterfaceSession {
    fn exec_docmd(
        &mut self,
        cmd: i32,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        self.device_docmd(cmd, datasize, data_in, timeout)
    }
}

/// Explicit opt-in wrapper exposing E5810A-specific `device_docmd` extensions on a VXI-11 link.
pub struct E5810AVxi11<'a, S: ?Sized> {
    session: &'a mut S,
}

pub type E5810AVxi11Interface<'a> = E5810AVxi11<'a, Vxi11InterfaceSession>;
pub type E5810AVxi11Device<'a> = E5810AVxi11<'a, Vxi11Session>;

impl<'a> E5810AVxi11<'a, Vxi11InterfaceSession> {
    /// Opts into E5810A extensions on an explicit VXI-11 interface session (e.g. `"gpib0"`).
    pub fn for_interface(session: &'a mut Vxi11InterfaceSession) -> Self {
        Self { session }
    }

    /// E5810A `0x20001` selector `9`: reads the packed 16-bit board bus-status word.
    pub fn bus_status_packed(
        &mut self,
        timeout: Duration,
    ) -> Result<E5810APackedBusStatus, TransportError> {
        let input = E5810A_BUS_STATUS_PACKED_SELECTOR.to_be_bytes();
        let data_out = self
            .session
            .exec_docmd(VXI11_DOCMD_BUS_STATUS, 2, &input, timeout)?;
        let word = decode_u16_exact(&data_out, "0x20001[9] packed bus status")?;
        Ok(E5810APackedBusStatus::from_raw(word))
    }

    /// E5810A `0x2000e`: checks/services SRQ state on the interface.
    ///
    /// Warning: on E5810A firmware this operation may mutate internal SRQ state.
    pub fn check_srq_state(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_CHECK_SRQ_STATE, 0, &[], timeout)?;
        expect_empty(&data_out, "0x2000e check_srq_state")
    }

    /// E5810A `0x2000f`: pulses IEEE-488 IFC on the interface.
    ///
    /// Prefer standard VXI-11.2 `0x20010` (`Vxi11InterfaceSession::ifc`) in portable mode.
    pub fn pulse_ifc(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_PULSE_IFC, 0, &[], timeout)?;
        expect_empty(&data_out, "0x2000f pulse_ifc")
    }
}

impl<'a> E5810AVxi11<'a, Vxi11Session> {
    /// Opts into E5810A extensions on an explicit VXI-11 GPIB or serial-488 device session.
    pub fn for_device(session: &'a mut Vxi11Session) -> Self {
        Self { session }
    }

    /// E5810A `0x05`: queries primary (`1`) or secondary (`2`) device address on a device link.
    pub fn device_address_selector(
        &mut self,
        selector: E5810ADeviceAddressSelector,
        timeout: Duration,
    ) -> Result<u32, TransportError> {
        let input = (selector as u32).to_be_bytes();
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_DEVICE_ADDR_SEL, 4, &input, timeout)?;
        decode_u32_exact(&data_out, "0x05 device_address_selector")
    }

    /// E5810A `0x08`: queries `(primary, secondary)` addresses (allocating 8 bytes for two 32-bit slots).
    pub fn device_addresses(
        &mut self,
        timeout: Duration,
    ) -> Result<E5810ADeviceAddresses, TransportError> {
        let input = [0u8; 8];
        let data_out =
            self.session
                .exec_docmd(E5810A_DOCMD_DEVICE_ADDRESSES, 4, &input, timeout)?;
        if data_out.len() != 8 {
            return Err(TransportError::Io(format!(
                "E5810A docmd 0x08 device_addresses expected 8 bytes, got {}",
                data_out.len()
            )));
        }
        Ok(E5810ADeviceAddresses {
            primary: u32::from_be_bytes(data_out[0..4].try_into().unwrap()),
            secondary: u32::from_be_bytes(data_out[4..8].try_into().unwrap()),
        })
    }
}

impl<'a, S: Vxi11DocmdTransport + ?Sized> E5810AVxi11<'a, S> {
    /// Creates an opt-in E5810A extension handle over any VXI-11 link supporting `device_docmd`.
    pub fn new(session: &'a mut S) -> Self {
        Self { session }
    }

    /// E5810A `0x06`: queries the SICL interface type (`1` = GPIB).
    pub fn interface_type(
        &mut self,
        timeout: Duration,
    ) -> Result<E5810AInterfaceType, TransportError> {
        let input = [0u8; 4];
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_INTERFACE_TYPE, 4, &input, timeout)?;
        let raw = decode_u32_exact(&data_out, "0x06 interface_type")?;
        Ok(E5810AInterfaceType::from_u32(raw))
    }

    /// E5810A `0x07`: queries the SICL session type (`1`=interface, `2`=device, `3`=commander, `4`=mapped).
    pub fn session_type(&mut self, timeout: Duration) -> Result<E5810ASessionType, TransportError> {
        let input = [0u8; 4];
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_SESSION_TYPE, 4, &input, timeout)?;
        let raw = decode_u32_exact(&data_out, "0x07 session_type")?;
        Ok(E5810ASessionType::from_u32(raw))
    }

    /// E5810A `0x09`: queries the gateway logical unit (`LU`).
    pub fn logical_unit(&mut self, timeout: Duration) -> Result<u32, TransportError> {
        let input = [0u8; 4];
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_LOGICAL_UNIT, 4, &input, timeout)?;
        decode_u32_exact(&data_out, "0x09 logical_unit")
    }

    /// E5810A `0x0c`: sets the transfer hint (`0..=5`, `datasize = 2`).
    pub fn set_transfer_hint(
        &mut self,
        hint: u16,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        if hint > 5 {
            return Err(TransportError::Io(format!(
                "Invalid E5810A transfer hint {hint} (expected 0..=5)"
            )));
        }
        let input = hint.to_be_bytes();
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_TRANSFER_HINT, 2, &input, timeout)?;
        expect_empty_or_len(&data_out, 2, "0x0c transfer_hint")
    }

    /// E5810A `0x0f`: queries the SICL driver `(major, minor)` version (`4` bytes, `datasize = 2`).
    pub fn driver_version(
        &mut self,
        timeout: Duration,
    ) -> Result<E5810ADriverVersion, TransportError> {
        let input = [0u8; 4];
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_DRIVER_VERSION, 2, &input, timeout)?;
        if data_out.len() != 4 {
            return Err(TransportError::Io(format!(
                "E5810A docmd 0x0f driver_version expected 4 bytes, got {}",
                data_out.len()
            )));
        }
        Ok(E5810ADriverVersion {
            major: u16::from_be_bytes([data_out[0], data_out[1]]),
            minor: u16::from_be_bytes([data_out[2], data_out[3]]),
        })
    }

    /// E5810A `0x10`: queries supported transfer hints bitmask (`2` bytes, `datasize = 2`).
    pub fn supported_hints(&mut self, timeout: Duration) -> Result<u16, TransportError> {
        let input = [0u8; 2];
        let data_out = self
            .session
            .exec_docmd(E5810A_DOCMD_SUPPORTED_HINTS, 2, &input, timeout)?;
        decode_u16_exact(&data_out, "0x10 supported_hints")
    }

    /// E5810A `0x13`: configures GPIB buffer size (even value in `2..=32766`, `< 32767`).
    pub fn set_gpib_buffer_size(
        &mut self,
        size: u16,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        if size == 0 || size >= 32767 || size % 2 != 0 {
            return Err(TransportError::Io(format!(
                "Invalid E5810A GPIB buffer size {size} (must be even and in 2..=32766, < 32767)"
            )));
        }
        let input = size.to_be_bytes();
        let data_out =
            self.session
                .exec_docmd(E5810A_DOCMD_GPIB_BUFFER_SIZE, 2, &input, timeout)?;
        expect_empty_or_len(&data_out, 2, "0x13 gpib_buffer_size")
    }
}

fn decode_u16_exact(data: &[u8], op: &str) -> Result<u16, TransportError> {
    if data.len() != 2 {
        return Err(TransportError::Io(format!(
            "E5810A docmd {op} expected 2 bytes, got {}",
            data.len()
        )));
    }
    Ok(u16::from_be_bytes([data[0], data[1]]))
}

fn decode_u32_exact(data: &[u8], op: &str) -> Result<u32, TransportError> {
    if data.len() != 4 {
        return Err(TransportError::Io(format!(
            "E5810A docmd {op} expected 4 bytes, got {}",
            data.len()
        )));
    }
    Ok(u32::from_be_bytes(data[0..4].try_into().unwrap()))
}

fn expect_empty(data: &[u8], op: &str) -> Result<(), TransportError> {
    if !data.is_empty() {
        return Err(TransportError::Io(format!(
            "E5810A docmd {op} expected empty reply, got {} bytes",
            data.len()
        )));
    }
    Ok(())
}

fn expect_empty_or_len(data: &[u8], expected: usize, op: &str) -> Result<(), TransportError> {
    if !data.is_empty() && data.len() != expected {
        return Err(TransportError::Io(format!(
            "E5810A docmd {op} expected 0 or {expected} bytes, got {}",
            data.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::BusMonitor;
    use crate::vxi11::{
        encode_rpc_reply, read_rpc_record, read_xdr_string, xdr_string, Vxi11BusStatusSelector,
        Vxi11IoOptions, VXI11_DOCMD_ATN, VXI11_DOCMD_BUS_ADDRESS, VXI11_DOCMD_BUS_STATUS,
        VXI11_DOCMD_IFC, VXI11_DOCMD_PASS_CONTROL, VXI11_DOCMD_REN, VXI11_DOCMD_SEND_COMMAND,
    };
    use crate::GpibSession;
    use parking_lot::Mutex;
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    const VXI11_CREATE_LINK: u32 = 10;
    const VXI11_DEVICE_WRITE: u32 = 11;
    const VXI11_DEVICE_READ: u32 = 12;
    const VXI11_DEVICE_READSTB: u32 = 13;
    const VXI11_DEVICE_DOCMD: u32 = 22;
    const VXI11_DESTROY_LINK: u32 = 23;

    #[derive(Debug, Clone)]
    struct RecordedDocmd {
        flags: u32,
        cmd: i32,
        network_order: bool,
        datasize: i32,
        data_in: Vec<u8>,
    }

    struct MockVxi11E5810AServer {
        host_port: String,
        seen_flags: Arc<Mutex<Vec<u32>>>,
        recorded_docmds: Arc<Mutex<Vec<RecordedDocmd>>>,
    }

    fn spawn_vxi11_e5810a_mock() -> MockVxi11E5810AServer {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_flags = Arc::new(Mutex::new(Vec::<u32>::new()));
        let recorded_docmds = Arc::new(Mutex::new(Vec::<RecordedDocmd>::new()));

        let flags_srv = seen_flags.clone();
        let docmds_srv = recorded_docmds.clone();

        thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut stream) = conn else { break };
                let flags_conn = flags_srv.clone();
                let docmds_conn = docmds_srv.clone();
                thread::spawn(move || {
                    let mut is_iface = false;
                    while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        let reply = match proc {
                            VXI11_CREATE_LINK => {
                                let (dev, _) = read_xdr_string(&frag, 52).unwrap();
                                is_iface = dev == b"gpib0";
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(
                                    &(if is_iface { 70u32 } else { 71u32 }).to_be_bytes(),
                                );
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&1024u32.to_be_bytes());
                                encode_rpc_reply(xid, 0, &p)
                            }
                            VXI11_DEVICE_WRITE => {
                                let flags = u32::from_be_bytes(frag[52..56].try_into().unwrap());
                                flags_conn.lock().push(flags);
                                let (data, _) = read_xdr_string(&frag, 56).unwrap();
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                                encode_rpc_reply(xid, 0, &p)
                            }
                            VXI11_DEVICE_READ => {
                                let flags = u32::from_be_bytes(frag[56..60].try_into().unwrap());
                                flags_conn.lock().push(flags);
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&0x04u32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(b"OK\n"));
                                encode_rpc_reply(xid, 0, &p)
                            }
                            VXI11_DEVICE_READSTB => {
                                let flags = u32::from_be_bytes(frag[44..48].try_into().unwrap());
                                flags_conn.lock().push(flags);
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&0x10u32.to_be_bytes());
                                encode_rpc_reply(xid, 0, &p)
                            }
                            VXI11_DEVICE_DOCMD => {
                                let flags = u32::from_be_bytes(frag[44..48].try_into().unwrap());
                                let cmd = i32::from_be_bytes(frag[56..60].try_into().unwrap());
                                let net_order =
                                    u32::from_be_bytes(frag[60..64].try_into().unwrap()) != 0;
                                let datasize = i32::from_be_bytes(frag[64..68].try_into().unwrap());
                                let (data_in, _) = read_xdr_string(&frag, 68).unwrap();
                                docmds_conn.lock().push(RecordedDocmd {
                                    flags,
                                    cmd,
                                    network_order: net_order,
                                    datasize,
                                    data_in: data_in.to_vec(),
                                });

                                let data_out: Vec<u8> = match cmd {
                                    VXI11_DOCMD_BUS_STATUS => {
                                        let sel = u16::from_be_bytes([data_in[0], data_in[1]]);
                                        if sel == 9 {
                                            // SRQ (0x0001) | REN (0x0100) | CIC (0x0400) | Listener (0x1000) | extra bit 0x0020
                                            0x1521u16.to_be_bytes().to_vec()
                                        } else {
                                            1i16.to_be_bytes().to_vec()
                                        }
                                    }
                                    E5810A_DOCMD_DEVICE_ADDR_SEL => {
                                        let sel =
                                            u32::from_be_bytes(data_in[0..4].try_into().unwrap());
                                        let val = if sel == 1 { 22u32 } else { 3u32 };
                                        val.to_be_bytes().to_vec()
                                    }
                                    E5810A_DOCMD_INTERFACE_TYPE => {
                                        assert_eq!(data_in, &[0, 0, 0, 0]);
                                        1u32.to_be_bytes().to_vec()
                                    }
                                    E5810A_DOCMD_SESSION_TYPE => {
                                        assert_eq!(data_in, &[0, 0, 0, 0]);
                                        let val = if is_iface { 1u32 } else { 2u32 };
                                        val.to_be_bytes().to_vec()
                                    }
                                    E5810A_DOCMD_DEVICE_ADDRESSES => {
                                        assert_eq!(data_in, &[0; 8]);
                                        let mut out = Vec::with_capacity(8);
                                        out.extend_from_slice(&22u32.to_be_bytes());
                                        out.extend_from_slice(&3u32.to_be_bytes());
                                        out
                                    }
                                    E5810A_DOCMD_LOGICAL_UNIT => {
                                        assert_eq!(data_in, &[0, 0, 0, 0]);
                                        7u32.to_be_bytes().to_vec()
                                    }
                                    E5810A_DOCMD_DRIVER_VERSION => {
                                        assert_eq!(data_in, &[0, 0, 0, 0]);
                                        let mut out = Vec::with_capacity(4);
                                        out.extend_from_slice(&14u16.to_be_bytes());
                                        out.extend_from_slice(&1416u16.to_be_bytes());
                                        out
                                    }
                                    E5810A_DOCMD_SUPPORTED_HINTS => {
                                        assert_eq!(data_in, &[0, 0]);
                                        0x003fu16.to_be_bytes().to_vec()
                                    }
                                    E5810A_DOCMD_TRANSFER_HINT
                                    | E5810A_DOCMD_GPIB_BUFFER_SIZE
                                    | E5810A_DOCMD_CHECK_SRQ_STATE
                                    | E5810A_DOCMD_PULSE_IFC
                                    | VXI11_DOCMD_SEND_COMMAND
                                    | VXI11_DOCMD_ATN
                                    | VXI11_DOCMD_REN
                                    | VXI11_DOCMD_PASS_CONTROL
                                    | VXI11_DOCMD_BUS_ADDRESS
                                    | VXI11_DOCMD_IFC => Vec::new(),
                                    _ => Vec::new(),
                                };
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(&data_out));
                                encode_rpc_reply(xid, 0, &p)
                            }
                            VXI11_DESTROY_LINK => {
                                let _ = stream.write_all(&encode_rpc_reply(
                                    xid,
                                    0,
                                    &0u32.to_be_bytes(),
                                ));
                                break;
                            }
                            _ => encode_rpc_reply(xid, 0, &0u32.to_be_bytes()),
                        };
                        let _ = stream.write_all(&reply);
                    }
                });
            }
        });

        MockVxi11E5810AServer {
            host_port: format!("127.0.0.1:{port}"),
            seen_flags,
            recorded_docmds,
        }
    }

    #[test]
    fn capability_provenance_table_distinguishes_all_categories() {
        assert!(!E5810A_A01_10_CAPABILITIES.is_empty());

        let std_core = lookup_e5810a_capability("vxi11.core.link_io").unwrap();
        assert_eq!(std_core.evidence, CapabilityEvidence::StandardDefined);
        assert_eq!(std_core.backend, CapabilityBackend::PortableVxi11);
        assert_eq!(std_core.required_session, SessionKind::GpibInstrument);

        let abort = lookup_e5810a_capability("vxi11.abort_0x0607b0").unwrap();
        assert_eq!(abort.evidence, CapabilityEvidence::FailedOrDegraded);
        assert_eq!(abort.required_session, SessionKind::Gateway);

        let sel9 = lookup_e5810a_capability("e5810a.vxi11.bus_status_sel9").unwrap();
        assert_eq!(sel9.evidence, CapabilityEvidence::FirmwarePresent);
        assert_eq!(sel9.backend, CapabilityBackend::E5810AVxi11Extension);
        assert_eq!(sel9.required_session, SessionKind::GpibInterface);

        let t1 = lookup_e5810a_capability("e5810a.sicl.t1_delay").unwrap();
        assert_eq!(t1.evidence, CapabilityEvidence::WrapperBlocked);
        assert_eq!(t1.backend, CapabilityBackend::SiclLan);

        let serial = lookup_e5810a_capability("e5810a.sicl.serial_com1").unwrap();
        assert_eq!(serial.evidence, CapabilityEvidence::WrapperBlocked);
        assert_eq!(serial.required_session, SessionKind::SerialInterface);

        assert!(!e5810a_capabilities_with_evidence(CapabilityEvidence::StandardDefined).is_empty());
        assert!(!e5810a_capabilities_with_evidence(CapabilityEvidence::FirmwarePresent).is_empty());
        assert!(!e5810a_capabilities_with_evidence(CapabilityEvidence::WrapperBlocked).is_empty());
        assert!(
            !e5810a_capabilities_with_evidence(CapabilityEvidence::FailedOrDegraded).is_empty()
        );
        assert!(!e5810a_capabilities_with_evidence(CapabilityEvidence::Unknown).is_empty());
    }

    #[test]
    fn portable_vxi11_never_emits_vendor_docmd_or_reserved_flag_bits() {
        let mock = spawn_vxi11_e5810a_mock();

        let mut dev = Vxi11Session::new_for_target(
            "portable_dev",
            &mock.host_port,
            "gpib0",
            22,
            BusMonitor::new(),
        )
        .unwrap();
        dev.set_io_options(Vxi11IoOptions::with_lf_termination());
        dev.write("*IDN?", Duration::from_secs(1)).unwrap();
        let resp = dev.read_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(resp, "OK");
        assert_eq!(dev.read_stb().unwrap(), 0x10);

        let mut iface = Vxi11InterfaceSession::connect(
            &mock.host_port,
            "gpib0",
            Duration::from_secs(1),
            BusMonitor::new(),
        )
        .unwrap();
        iface.ifc(Duration::from_secs(1)).unwrap();
        let _ = iface
            .bus_status(Vxi11BusStatusSelector::Srq, Duration::from_secs(1))
            .unwrap();

        // Standard flags only: 0x08 (END on write), 0x80 (TERMCHRSET on read), 0x00 otherwise.
        for &flag in mock.seen_flags.lock().iter() {
            assert_eq!(
                flag & !(0x08 | 0x80 | 0x01),
                0,
                "portable VXI-11 emitted non-standard reserved flag bits: 0x{flag:x}"
            );
        }

        // Portable VXI-11 mode never sends E5810A vendor docmd IDs.
        let vendor_cmds = [
            E5810A_DOCMD_DEVICE_ADDR_SEL,
            E5810A_DOCMD_INTERFACE_TYPE,
            E5810A_DOCMD_SESSION_TYPE,
            E5810A_DOCMD_DEVICE_ADDRESSES,
            E5810A_DOCMD_LOGICAL_UNIT,
            E5810A_DOCMD_TRANSFER_HINT,
            E5810A_DOCMD_DRIVER_VERSION,
            E5810A_DOCMD_SUPPORTED_HINTS,
            E5810A_DOCMD_GPIB_BUFFER_SIZE,
            E5810A_DOCMD_CHECK_SRQ_STATE,
            E5810A_DOCMD_PULSE_IFC,
        ];
        for rec in mock.recorded_docmds.lock().iter() {
            assert_eq!(rec.flags, 0);
            assert!(
                !vendor_cmds.contains(&rec.cmd),
                "portable mode emitted vendor docmd 0x{:x}",
                rec.cmd
            );
            if rec.cmd == VXI11_DOCMD_BUS_STATUS {
                let sel = u16::from_be_bytes([rec.data_in[0], rec.data_in[1]]);
                assert!((1..=8).contains(&sel));
            }
        }
    }

    #[test]
    fn e5810a_opt_in_packed_bus_status_and_generic_docmd_extensions() {
        let mock = spawn_vxi11_e5810a_mock();

        let mut iface = Vxi11InterfaceSession::connect(
            &mock.host_port,
            "gpib0",
            Duration::from_secs(1),
            BusMonitor::new(),
        )
        .unwrap();
        let mut dev = Vxi11Session::new_for_target(
            "e5810a_dev",
            &mock.host_port,
            "gpib0",
            22,
            BusMonitor::new(),
        )
        .unwrap();

        {
            let mut ext_if = E5810AVxi11::for_interface(&mut iface);
            let packed = ext_if.bus_status_packed(Duration::from_secs(1)).unwrap();
            assert_eq!(packed.raw, 0x1521);
            assert!(packed.srq);
            assert!(!packed.ndac);
            assert!(packed.ren);
            assert!(packed.cic);
            assert!(!packed.talker);
            assert!(packed.listener);
            assert_eq!(packed.remaining_bits(), 0x0020);

            assert_eq!(
                ext_if.interface_type(Duration::from_secs(1)).unwrap(),
                E5810AInterfaceType::Gpib
            );
            assert_eq!(
                ext_if.session_type(Duration::from_secs(1)).unwrap(),
                E5810ASessionType::Interface
            );
            assert_eq!(ext_if.logical_unit(Duration::from_secs(1)).unwrap(), 7);
            ext_if.set_transfer_hint(3, Duration::from_secs(1)).unwrap();
            assert!(ext_if.set_transfer_hint(6, Duration::from_secs(1)).is_err());

            let ver = ext_if.driver_version(Duration::from_secs(1)).unwrap();
            assert_eq!(
                ver,
                E5810ADriverVersion {
                    major: 14,
                    minor: 1416
                }
            );
            assert_eq!(
                ext_if.supported_hints(Duration::from_secs(1)).unwrap(),
                0x003f
            );

            ext_if
                .set_gpib_buffer_size(4096, Duration::from_secs(1))
                .unwrap();
            assert!(ext_if
                .set_gpib_buffer_size(0, Duration::from_secs(1))
                .is_err());
            assert!(ext_if
                .set_gpib_buffer_size(4095, Duration::from_secs(1))
                .is_err());
            assert!(ext_if
                .set_gpib_buffer_size(32767, Duration::from_secs(1))
                .is_err());
            assert!(ext_if
                .set_gpib_buffer_size(32768, Duration::from_secs(1))
                .is_err());

            ext_if.check_srq_state(Duration::from_secs(1)).unwrap();
            ext_if.pulse_ifc(Duration::from_secs(1)).unwrap();
        }

        {
            let mut ext_dev = E5810AVxi11::for_device(&mut dev);
            assert_eq!(
                ext_dev
                    .device_address_selector(
                        E5810ADeviceAddressSelector::Primary,
                        Duration::from_secs(1)
                    )
                    .unwrap(),
                22
            );
            assert_eq!(
                ext_dev
                    .device_address_selector(
                        E5810ADeviceAddressSelector::Secondary,
                        Duration::from_secs(1)
                    )
                    .unwrap(),
                3
            );
            assert_eq!(
                ext_dev.session_type(Duration::from_secs(1)).unwrap(),
                E5810ASessionType::Device
            );
            assert_eq!(
                ext_dev.device_addresses(Duration::from_secs(1)).unwrap(),
                E5810ADeviceAddresses {
                    primary: 22,
                    secondary: 3
                }
            );
        }

        let cmds = mock.recorded_docmds.lock();
        assert!(cmds.iter().all(|c| c.flags == 0 && c.network_order));
        assert!(cmds.iter().any(|c| {
            c.cmd == VXI11_DOCMD_BUS_STATUS && c.datasize == 2 && c.data_in == [0x00, 0x09]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_DEVICE_ADDR_SEL && c.datasize == 4 && c.data_in == [0, 0, 0, 1]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_INTERFACE_TYPE && c.datasize == 4 && c.data_in == [0, 0, 0, 0]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_SESSION_TYPE && c.datasize == 4 && c.data_in == [0, 0, 0, 0]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_DEVICE_ADDRESSES && c.datasize == 4 && c.data_in == [0; 8]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_LOGICAL_UNIT && c.datasize == 4 && c.data_in == [0, 0, 0, 0]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_TRANSFER_HINT && c.datasize == 2 && c.data_in == [0, 3]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_DRIVER_VERSION && c.datasize == 2 && c.data_in == [0, 0, 0, 0]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_SUPPORTED_HINTS && c.datasize == 2 && c.data_in == [0, 0]
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_GPIB_BUFFER_SIZE
                && c.datasize == 2
                && c.data_in == 4096u16.to_be_bytes()
        }));
        assert!(cmds.iter().any(|c| {
            c.cmd == E5810A_DOCMD_CHECK_SRQ_STATE && c.datasize == 0 && c.data_in.is_empty()
        }));
        assert!(cmds
            .iter()
            .any(|c| c.cmd == E5810A_DOCMD_PULSE_IFC && c.datasize == 0 && c.data_in.is_empty()));

        // Verify individual bit decoding of E5810APackedBusStatus.
        let b_srq = E5810APackedBusStatus::from_raw(0x0001);
        assert!(
            b_srq.srq
                && !b_srq.ndac
                && !b_srq.ren
                && !b_srq.cic
                && !b_srq.talker
                && !b_srq.listener
        );
        let b_ndac = E5810APackedBusStatus::from_raw(0x0002);
        assert!(b_ndac.ndac && !b_ndac.srq);
        let b_ren = E5810APackedBusStatus::from_raw(0x0100);
        assert!(b_ren.ren && !b_ren.cic);
        let b_cic = E5810APackedBusStatus::from_raw(0x0400);
        assert!(b_cic.cic && !b_cic.talker);
        let b_talk = E5810APackedBusStatus::from_raw(0x0800);
        assert!(b_talk.talker && !b_talk.listener);
        let b_listen = E5810APackedBusStatus::from_raw(0x1000);
        assert!(b_listen.listener && !b_listen.talker);

        // Verify session type enum coverage (1..=4 + unknown).
        assert_eq!(E5810ASessionType::from_u32(1), E5810ASessionType::Interface);
        assert_eq!(E5810ASessionType::from_u32(2), E5810ASessionType::Device);
        assert_eq!(E5810ASessionType::from_u32(3), E5810ASessionType::Commander);
        assert_eq!(E5810ASessionType::from_u32(4), E5810ASessionType::Mapped);
        assert_eq!(
            E5810ASessionType::from_u32(9),
            E5810ASessionType::Unknown(9)
        );
    }
}
