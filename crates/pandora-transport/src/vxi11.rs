use crate::gate::check_gate;
use crate::journal::BusMonitor;
use crate::{BusDirection, BusEvent, EndpointConfig, GpibSession, TransportError, WriteGateMode};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub(crate) const PORTMAP_PROG: u32 = 100000;
pub(crate) const PORTMAP_VERS: u32 = 2;
pub(crate) const PORTMAP_GETPORT: u32 = 3;

const CORE_PROG: u32 = 395183; // 0x0607af
const CORE_VERS: u32 = 1;

const ABORT_PROG: u32 = 395184; // 0x0607b0
const ABORT_VERS: u32 = 1;
const DEVICE_ABORT: u32 = 1;

const INTR_PROG: u32 = 395185; // 0x0607b1
const INTR_VERS: u32 = 1;
const DEVICE_INTR_SRQ: u32 = 30;
pub(crate) const DEVICE_TCP_FAMILY: u32 = 0;

pub(crate) const PROC_NULL: u32 = 0;
const CREATE_LINK: u32 = 10;
const DEVICE_WRITE: u32 = 11;
const DEVICE_READ: u32 = 12;
const DEVICE_READSTB: u32 = 13;
const DEVICE_TRIGGER: u32 = 14;
const DEVICE_CLEAR: u32 = 15;
const DEVICE_REMOTE: u32 = 16;
const DEVICE_LOCAL: u32 = 17;
const DEVICE_LOCK: u32 = 18;
const DEVICE_UNLOCK: u32 = 19;
const DEVICE_ENABLE_SRQ: u32 = 20;
const DEVICE_DOCMD: u32 = 22;
const DESTROY_LINK: u32 = 23;
const CREATE_INTR_CHAN: u32 = 25;
const DESTROY_INTR_CHAN: u32 = 26;

// Standard VXI-11.2 Table B.1 IEEE 488.1 Interface Device `device_docmd` IDs.
pub const VXI11_DOCMD_SEND_COMMAND: i32 = 0x20000;
pub const VXI11_DOCMD_BUS_STATUS: i32 = 0x20001;
pub const VXI11_DOCMD_ATN: i32 = 0x20002;
pub const VXI11_DOCMD_REN: i32 = 0x20003;
pub const VXI11_DOCMD_PASS_CONTROL: i32 = 0x20004;
pub const VXI11_DOCMD_BUS_ADDRESS: i32 = 0x2000a;
pub const VXI11_DOCMD_IFC: i32 = 0x20010;

/// Default maximum pooled core TCP connections per VXI-11 gateway `(host, port)`.
/// Kept strictly below 16 to respect embedded gateway socket limits.
pub const MAX_VXI11_CONNECTIONS_PER_HOST: usize = 8;

/// Hard upper bound for pooled VXI-11 connections per gateway (strictly `< 16`).
pub const VXI11_MAX_POOL_LIMIT: usize = 15;

const MAX_RPC_REPLY_BYTES: usize = 16 * 1024 * 1024;
const MAX_RPC_FRAGMENTS: usize = 4096;
const VXI11_SRQ_HANDLE_LEN: usize = 8;
const VXI11_MAX_OPAQUE_HANDLE_LEN: usize = 40;

/// Standard VXI-11 error codes (VXI-11 Section B.5.2 / Table 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Vxi11ErrorCode {
    NoError,
    SyntaxError,
    DeviceNotAccessible,
    InvalidLinkIdentifier,
    ParameterError,
    ChannelNotEstablished,
    OperationNotSupported,
    OutOfResources,
    DeviceLockedByAnotherLink,
    NoLockHeldByThisLink,
    IoTimeout,
    IoError,
    InvalidAddress,
    Abort,
    ChannelAlreadyEstablished,
    Unknown(i32),
}

impl Vxi11ErrorCode {
    pub const fn from_i32(code: i32) -> Self {
        match code {
            0 => Self::NoError,
            1 => Self::SyntaxError,
            3 => Self::DeviceNotAccessible,
            4 => Self::InvalidLinkIdentifier,
            5 => Self::ParameterError,
            6 => Self::ChannelNotEstablished,
            8 => Self::OperationNotSupported,
            9 => Self::OutOfResources,
            11 => Self::DeviceLockedByAnotherLink,
            12 => Self::NoLockHeldByThisLink,
            15 => Self::IoTimeout,
            17 => Self::IoError,
            21 => Self::InvalidAddress,
            23 => Self::Abort,
            29 => Self::ChannelAlreadyEstablished,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_i32(self) -> i32 {
        match self {
            Self::NoError => 0,
            Self::SyntaxError => 1,
            Self::DeviceNotAccessible => 3,
            Self::InvalidLinkIdentifier => 4,
            Self::ParameterError => 5,
            Self::ChannelNotEstablished => 6,
            Self::OperationNotSupported => 8,
            Self::OutOfResources => 9,
            Self::DeviceLockedByAnotherLink => 11,
            Self::NoLockHeldByThisLink => 12,
            Self::IoTimeout => 15,
            Self::IoError => 17,
            Self::InvalidAddress => 21,
            Self::Abort => 23,
            Self::ChannelAlreadyEstablished => 29,
            Self::Unknown(code) => code,
        }
    }

    pub const fn is_ok(self) -> bool {
        matches!(self, Self::NoError)
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::NoError => "no error",
            Self::SyntaxError => "syntax error",
            Self::DeviceNotAccessible => "device not accessible",
            Self::InvalidLinkIdentifier => "invalid link identifier",
            Self::ParameterError => "parameter error",
            Self::ChannelNotEstablished => "channel not established",
            Self::OperationNotSupported => "operation not supported",
            Self::OutOfResources => "out of resources",
            Self::DeviceLockedByAnotherLink => "device locked by another link",
            Self::NoLockHeldByThisLink => "no lock held by this link",
            Self::IoTimeout => "I/O timeout",
            Self::IoError => "I/O error",
            Self::InvalidAddress => "invalid address",
            Self::Abort => "operation aborted",
            Self::ChannelAlreadyEstablished => "channel already established",
            Self::Unknown(_) => "unknown error",
        }
    }
}

impl fmt::Display for Vxi11ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (code {})", self.name(), self.as_i32())
    }
}

/// Policy for handling nonconforming `maxRecvSize` values (`< 1024`) returned by `create_link`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Vxi11MaxRecvPolicy {
    /// Reject `0`; accept `1..1024` with a structured warning while never sending more than advertised.
    #[default]
    RespectAdvertisedWithWarning,
    /// Strictly enforce VXI-11 B.6.3 (`maxRecvSize >= 1024`).
    StrictMin1024,
}

/// Validates `maxRecvSize` advertised by `create_link` per VXI-11 B.6.3 without ever clamping
/// small values upward above what the server advertised.
pub fn validate_max_recv_size(
    raw_max_recv: u32,
    policy: Vxi11MaxRecvPolicy,
) -> Result<(u32, Option<String>), TransportError> {
    if raw_max_recv == 0 {
        return Err(TransportError::Io(
            "VXI-11 create_link returned invalid maxRecvSize = 0 (must be >= 1; VXI-11 B.6.3 requires >= 1024)".into(),
        ));
    }
    if raw_max_recv < 1024 {
        let msg = format!(
            "VXI-11 gateway advertised nonconforming maxRecvSize = {raw_max_recv} (< 1024 per VXI-11 B.6.3); honoring advertised limit without upward clamping"
        );
        match policy {
            Vxi11MaxRecvPolicy::RespectAdvertisedWithWarning => Ok((raw_max_recv, Some(msg))),
            Vxi11MaxRecvPolicy::StrictMin1024 => Err(TransportError::Io(msg)),
        }
    } else {
        Ok((raw_max_recv, None))
    }
}

/// Explicit I/O framing options for `Vxi11Session` (replaces implicit instrument-name heuristics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vxi11IoOptions {
    /// Optional VXI-11 `TERMCHRSET` (`0x80`) byte for `device_read`. `None` keeps reads binary-safe.
    pub term_char: Option<u8>,
    /// Optional trailing byte appended by `GpibSession::write` when non-empty and absent.
    pub append_eol: Option<u8>,
    /// Whether `GpibSession::read_to_eoi` trims trailing `\r`/`\n` bytes.
    pub strip_trailing_eol: bool,
}

impl Default for Vxi11IoOptions {
    fn default() -> Self {
        Self {
            term_char: None,
            append_eol: Some(b'\n'),
            strip_trailing_eol: true,
        }
    }
}

impl Vxi11IoOptions {
    /// Fully binary-safe framing: no `TERMCHRSET`, no EOL injection, no EOL stripping.
    pub const fn binary() -> Self {
        Self {
            term_char: None,
            append_eol: None,
            strip_trailing_eol: false,
        }
    }

    /// Text framing with VXI-11 `TERMCHRSET` (`0x80`) on `\n` (for devices with `END OFF`).
    pub const fn with_lf_termination() -> Self {
        Self {
            term_char: Some(b'\n'),
            append_eol: Some(b'\n'),
            strip_trailing_eol: true,
        }
    }
}

/// Honest metadata describing the link's VXI-11 out-of-band abort (`0x0607b0`) capability.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vxi11AbortCapability {
    /// Gateway advertised a non-zero `abortPort` (`0x0607b0` proc 1).
    StandardDefined { abort_port: u16 },
    /// Gateway advertised `abortPort == 0`; `device_abort` is unavailable.
    Unavailable,
    /// Gateway advertised `abortPort != 0`, but `device_abort` failed or returned unsupported.
    Degraded { abort_port: u16 },
}

/// Partial data preserved when `device_read` fails or times out mid-message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vxi11PartialRead {
    pub data: Vec<u8>,
    pub last_reason: i32,
    pub error_code: Option<Vxi11ErrorCode>,
    pub timed_out: bool,
}

/// Partial progress recorded when `device_write` fails, stalls, or times out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vxi11PartialWrite {
    pub bytes_written: usize,
    pub total_bytes: usize,
    pub error_code: Option<Vxi11ErrorCode>,
    pub stalled: bool,
}

/// Requested vs effective gateway and RPC socket timeout breakdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vxi11TimeoutSpec {
    pub requested_io_ms: u32,
    pub requested_lock_ms: u32,
    pub wire_io_ms: u32,
    pub effective_gateway_ms: u32,
    pub effective_rpc_timeout: Duration,
    pub zero_io_substituted: bool,
}

/// Computes requested vs effective VXI-11 gateway timeouts (`max(io_timeout, lock_timeout, 1)`)
/// and tracks explicit zero-timeout substitution when requested.
pub fn compute_vxi11_timeout(
    requested_io: Duration,
    requested_lock: Duration,
    substitute_zero_with_ms: Option<u32>,
) -> Vxi11TimeoutSpec {
    let requested_io_ms = duration_to_wire_ms(requested_io);
    let requested_lock_ms = duration_to_wire_ms(requested_lock);
    let (wire_io_ms, zero_io_substituted) = if requested_io_ms == 0 {
        match substitute_zero_with_ms {
            Some(sub) => (sub.max(1), true),
            None => (0, false),
        }
    } else {
        (requested_io_ms, false)
    };
    let effective_gateway_ms = wire_io_ms.max(requested_lock_ms).max(1);
    let effective_rpc_timeout = if requested_io >= Duration::from_millis(u32::MAX as u64)
        || requested_lock >= Duration::from_millis(u32::MAX as u64)
    {
        rpc_socket_timeout(requested_io.max(requested_lock))
    } else {
        rpc_socket_timeout(Duration::from_millis(u64::from(effective_gateway_ms)))
    };
    Vxi11TimeoutSpec {
        requested_io_ms,
        requested_lock_ms,
        wire_io_ms,
        effective_gateway_ms,
        effective_rpc_timeout,
        zero_io_substituted,
    }
}

/// Normalizes a GPIB secondary address (`0..=30` or IEEE-488 command-offset `96..=126`) into `0..=30`.
pub fn normalize_gpib_sad(sad: u8) -> Result<u8, TransportError> {
    match sad {
        0..=30 => Ok(sad),
        96..=126 => Ok(sad - 96),
        _ => Err(TransportError::Io(format!(
            "Invalid GPIB secondary address {sad} (expected 0..=30 or 96..=126)"
        ))),
    }
}

/// Validates a portable physical GPIB primary address (`0..=30`) and optional secondary address
/// (`0..=30` or `96..=126`, normalized to `0..=30`).
pub fn validate_gpib_address(pad: u8, sad: Option<u8>) -> Result<(u8, Option<u8>), TransportError> {
    if pad > 30 {
        return Err(TransportError::Io(format!(
            "Invalid GPIB primary address {pad} (expected 0..=30)"
        )));
    }
    let norm_sad = match sad {
        Some(s) => Some(normalize_gpib_sad(s)?),
        None => None,
    };
    Ok((pad, norm_sad))
}

/// Formats a VXI-11 gateway device name as `"{interface},{pad}"` or `"{interface},{pad},{sad}"`.
pub fn format_vxi11_device_name(
    interface: &str,
    pad: u8,
    sad: Option<u8>,
) -> Result<String, TransportError> {
    let intf = interface.trim();
    if intf.is_empty() {
        return Err(TransportError::Io(
            "VXI-11 interface name must not be empty".into(),
        ));
    }
    let (pad, norm_sad) = validate_gpib_address(pad, sad)?;
    Ok(match norm_sad {
        Some(s) => format!("{intf},{pad},{s}"),
        None => format!("{intf},{pad}"),
    })
}

/// Checks whether a target GPIB address collides with the gateway controller's own GPIB address.
pub fn check_gpib_target_vs_controller(
    target_pad: u8,
    target_sad: Option<u8>,
    controller_pad: u8,
    controller_sad: Option<u8>,
) -> Option<String> {
    let norm_target = validate_gpib_address(target_pad, target_sad).ok()?;
    let norm_ctrl = validate_gpib_address(controller_pad, controller_sad).ok()?;
    if norm_target == norm_ctrl {
        Some(format!(
            "Target GPIB address (PAD {}, SAD {:?}) matches the VXI-11 gateway controller's own address",
            norm_target.0, norm_target.1
        ))
    } else {
        None
    }
}

/// Standard VXI-11.2 Table B.1 `Bus Status` (`0x20001`) selectors (`1..=8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum Vxi11BusStatusSelector {
    Remote = 1,
    Srq = 2,
    Ndac = 3,
    SystemController = 4,
    ControllerInCharge = 5,
    Talker = 6,
    Listener = 7,
    BusAddress = 8,
}

impl Vxi11BusStatusSelector {
    pub fn from_u16(val: u16) -> Result<Self, TransportError> {
        match val {
            1 => Ok(Self::Remote),
            2 => Ok(Self::Srq),
            3 => Ok(Self::Ndac),
            4 => Ok(Self::SystemController),
            5 => Ok(Self::ControllerInCharge),
            6 => Ok(Self::Talker),
            7 => Ok(Self::Listener),
            8 => Ok(Self::BusAddress),
            _ => Err(TransportError::Io(format!(
                "Invalid VXI-11.2 Bus Status selector {val} (expected 1..=8)"
            ))),
        }
    }

    pub const fn as_u16(self) -> u16 {
        self as u16
    }
}

/// Received SRQ interrupt notification from the client-side `0x0607b1` proc `30` callback server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vxi11SrqNotification {
    pub handle: Vec<u8>,
    pub lid: Option<u32>,
    pub target_name: Option<String>,
    pub received_at: chrono::DateTime<chrono::Utc>,
}

pub(crate) fn duration_to_wire_ms(timeout: Duration) -> u32 {
    (timeout.as_millis().min(u32::MAX as u128)) as u32
}

/// Socket-level timeout for a VXI-11 RPC call.
///
/// Adds a gateway margin (`timeout` clamped to `250 ms..=1500 ms`) above the wire `io_timeout`
/// so real LAN/GPIB bridges have time to unwind their internal GPIB timeout and transmit a clean
/// VXI-11 `IoTimeout (15)` RPC reply instead of the client tearing down TCP mid-RPC.
pub(crate) fn rpc_socket_timeout(timeout: Duration) -> Duration {
    let allowance = timeout.clamp(Duration::from_millis(250), Duration::from_millis(1500));
    timeout.saturating_add(allowance)
}

/// Extracts the parent VXI-11.2 GPIB bridge interface name (e.g. `"gpib0"`) from a gateway
/// device string (e.g. `"gpib0,14"` or `"gpib0,14,3"`). Returns `None` for direct LXI targets
/// such as `"inst0"`.
fn vxi11_bridge_interface_name(device_name: &str) -> Option<&str> {
    let (iface, rest) = device_name.split_once(',')?;
    let iface = iface.trim();
    if iface.is_empty() || rest.trim().is_empty() {
        None
    } else {
        Some(iface)
    }
}

pub(crate) fn xdr_string(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    let pad = (4 - (data.len() % 4)) % 4;
    out.resize(out.len() + pad, 0);
    out
}

pub(crate) fn read_xdr_string(buf: &[u8], off: usize) -> Result<(&[u8], usize), TransportError> {
    let Some(len_end) = off.checked_add(4) else {
        return Err(TransportError::Io("XDR string offset overflow".into()));
    };
    if len_end > buf.len() {
        return Err(TransportError::Io("XDR string length out of bounds".into()));
    }
    let len = u32::from_be_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
    let data_start = off + 4;
    let Some(data_end) = data_start.checked_add(len) else {
        return Err(TransportError::Io("XDR string length overflow".into()));
    };
    if data_end > buf.len() {
        return Err(TransportError::Io("XDR string data out of bounds".into()));
    }
    let pad = (4 - (len % 4)) % 4;
    let next = data_end
        .checked_add(pad)
        .ok_or_else(|| TransportError::Io("XDR string padding overflow".into()))?;
    if next > buf.len() {
        return Err(TransportError::Io(
            "XDR string padding out of bounds".into(),
        ));
    }
    Ok((&buf[data_start..data_end], next))
}

pub(crate) fn map_socket_err(err: std::io::Error, timeout: Duration) -> TransportError {
    if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
        TransportError::Timeout(timeout)
    } else {
        TransportError::Io(err.to_string())
    }
}

pub(crate) fn read_rpc_record(
    stream: &mut TcpStream,
    eff_timeout: Duration,
) -> Result<Vec<u8>, TransportError> {
    let mut record = Vec::new();
    let mut frag_count = 0usize;
    loop {
        frag_count += 1;
        if frag_count > MAX_RPC_FRAGMENTS {
            return Err(TransportError::Io(format!(
                "VXI-11 RPC record exceeded maximum fragment count ({MAX_RPC_FRAGMENTS})"
            )));
        }
        let mut len_buf = [0u8; 4];
        stream
            .read_exact(&mut len_buf)
            .map_err(|e| map_socket_err(e, eff_timeout))?;
        let len_word = u32::from_be_bytes(len_buf);
        let last_frag = (len_word & 0x8000_0000) != 0;
        let frag_len = (len_word & 0x7FFF_FFFF) as usize;
        if frag_len > MAX_RPC_REPLY_BYTES
            || record.len().saturating_add(frag_len) > MAX_RPC_REPLY_BYTES
        {
            return Err(TransportError::Io(format!(
                "VXI-11 RPC record too large ({} + {frag_len} bytes > {MAX_RPC_REPLY_BYTES})",
                record.len()
            )));
        }

        let mut frag = vec![0u8; frag_len];
        stream
            .read_exact(&mut frag)
            .map_err(|e| map_socket_err(e, eff_timeout))?;
        record.extend_from_slice(&frag);

        if last_frag {
            return Ok(record);
        }
    }
}

/// Parses an ONC-RPC v2 reply frame with dynamic verifier length and XDR padding.
pub(crate) fn parse_rpc_reply(reply: &[u8], expected_xid: u32) -> Result<&[u8], TransportError> {
    if reply.len() < 20 {
        return Err(TransportError::Io("RPC reply too short".into()));
    }
    let rx_xid = u32::from_be_bytes(reply[0..4].try_into().unwrap());
    if rx_xid != expected_xid {
        return Err(TransportError::Io("RPC XID mismatch".into()));
    }
    let msg_type = u32::from_be_bytes(reply[4..8].try_into().unwrap());
    if msg_type != 1 {
        return Err(TransportError::Io("RPC not a reply".into()));
    }
    let reply_stat = u32::from_be_bytes(reply[8..12].try_into().unwrap());
    if reply_stat != 0 {
        return Err(TransportError::Io("RPC MSG_DENIED".into()));
    }

    // Dynamic verifier: verf_flavor (4 bytes) + opaque verf_body<400> (4-byte len + data + XDR pad).
    let _verf_flavor = u32::from_be_bytes(reply[12..16].try_into().unwrap());
    let verf_len = u32::from_be_bytes(reply[16..20].try_into().unwrap()) as usize;
    let verf_pad = (4 - (verf_len % 4)) % 4;
    let accept_off = 20usize
        .checked_add(verf_len)
        .and_then(|n| n.checked_add(verf_pad))
        .ok_or_else(|| TransportError::Io("RPC reply verifier length overflow".into()))?;
    let payload_off = accept_off
        .checked_add(4)
        .ok_or_else(|| TransportError::Io("RPC reply offset overflow".into()))?;
    if payload_off > reply.len() {
        return Err(TransportError::Io(
            "RPC reply truncated inside verifier or accept_stat".into(),
        ));
    }

    let accept_stat = u32::from_be_bytes(reply[accept_off..payload_off].try_into().unwrap());
    if accept_stat != 0 {
        return Err(TransportError::RpcProcUnavailable(accept_stat));
    }

    Ok(&reply[payload_off..])
}

pub(crate) fn send_rpc(
    stream: &mut TcpStream,
    xid: u32,
    prog: u32,
    vers: u32,
    proc: u32,
    args: &[u8],
    socket_timeout: Duration,
) -> Result<Vec<u8>, TransportError> {
    let eff_timeout = socket_timeout.max(Duration::from_millis(50));
    let _ = stream.set_read_timeout(Some(eff_timeout));
    let _ = stream.set_write_timeout(Some(eff_timeout));

    let mut payload = Vec::with_capacity(40 + args.len());
    payload.extend_from_slice(&xid.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // CALL
    payload.extend_from_slice(&2u32.to_be_bytes()); // RPCVERS
    payload.extend_from_slice(&prog.to_be_bytes());
    payload.extend_from_slice(&vers.to_be_bytes());
    payload.extend_from_slice(&proc.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // AUTH_NULL cred
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // AUTH_NULL verf
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(args);

    let header = 0x8000_0000u32 | (payload.len() as u32);
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&header.to_be_bytes());
    frame.extend_from_slice(&payload);

    stream
        .write_all(&frame)
        .map_err(|e| map_socket_err(e, eff_timeout))?;

    let reply = read_rpc_record(stream, eff_timeout)?;
    Ok(parse_rpc_reply(&reply, xid)?.to_vec())
}

pub(crate) fn split_vxi11_host_port(host: &str) -> Result<(String, Option<u16>), TransportError> {
    let h = host.trim();
    if h.is_empty() {
        return Err(TransportError::Io("VXI-11 host must not be empty".into()));
    }
    if let Some(after_open) = h.strip_prefix('[') {
        let Some((inner, rest)) = after_open.split_once(']') else {
            return Err(TransportError::Io("Invalid bracketed IPv6 host".into()));
        };
        if rest.is_empty() {
            return Ok((inner.to_string(), None));
        }
        let Some(port_s) = rest.strip_prefix(':') else {
            return Err(TransportError::Io("Invalid host:port syntax".into()));
        };
        let port = port_s
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| TransportError::Io("Invalid port".into()))?;
        return Ok((inner.to_string(), Some(port)));
    }
    if h.matches(':').count() == 1 {
        let (host_only, port_s) = h.split_once(':').unwrap();
        let port = port_s
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .ok_or_else(|| TransportError::Io("Invalid port".into()))?;
        return Ok((host_only.trim().to_string(), Some(port)));
    }
    Ok((h.to_string(), None))
}

pub(crate) fn resolve_rpc_endpoint(
    host: &str,
    pmap_port: u16,
    prog: u32,
    vers: u32,
    connect_timeout: Duration,
) -> Result<(String, u16, SocketAddr), TransportError> {
    let conn_tmo = connect_timeout.max(Duration::from_millis(300));
    let deadline = Instant::now() + conn_tmo;
    let (host_string, explicit_port) = split_vxi11_host_port(host)?;
    let addr = if let Some(port) = explicit_port {
        (host_string.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| TransportError::Io(e.to_string()))?
            .next()
            .ok_or_else(|| TransportError::Io("No addresses".into()))?
    } else {
        let pmap_addr = (host_string.as_str(), pmap_port)
            .to_socket_addrs()
            .map_err(|e| TransportError::Io(e.to_string()))?
            .next()
            .ok_or_else(|| TransportError::Io("No addresses for portmapper".into()))?;

        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(TransportError::Timeout(connect_timeout));
        }
        let mut pmap_stream =
            TcpStream::connect_timeout(&pmap_addr, rem).map_err(|e| map_socket_err(e, rem))?;
        let _ = pmap_stream.set_nodelay(true);

        let mut args = Vec::with_capacity(16);
        args.extend_from_slice(&prog.to_be_bytes());
        args.extend_from_slice(&vers.to_be_bytes());
        args.extend_from_slice(&6u32.to_be_bytes()); // TCP
        args.extend_from_slice(&0u32.to_be_bytes());

        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(TransportError::Timeout(connect_timeout));
        }
        let reply = send_rpc(
            &mut pmap_stream,
            1,
            PORTMAP_PROG,
            PORTMAP_VERS,
            PORTMAP_GETPORT,
            &args,
            rem,
        )?;
        if reply.len() < 4 {
            return Err(TransportError::Io("Portmapper reply too short".into()));
        }
        let port = u32::from_be_bytes(reply[0..4].try_into().unwrap());
        if port == 0 {
            return Err(TransportError::Io("Portmapper returned port 0".into()));
        }
        let target_port = u16::try_from(port)
            .map_err(|_| TransportError::Io(format!("Invalid RPC port {port}")))?;
        (host_string.as_str(), target_port)
            .to_socket_addrs()
            .map_err(|e| TransportError::Io(e.to_string()))?
            .next()
            .ok_or_else(|| TransportError::Io("No RPC target address".into()))?
    };
    Ok((host_string.to_ascii_lowercase(), addr.port(), addr))
}

fn resolve_core_endpoint(
    host: &str,
    pmap_port: u16,
    connect_timeout: Duration,
) -> Result<(String, u16, SocketAddr), TransportError> {
    resolve_rpc_endpoint(host, pmap_port, CORE_PROG, CORE_VERS, connect_timeout)
}

pub(crate) fn encode_rpc_reply(xid: u32, accept_stat: u32, payload: &[u8]) -> Vec<u8> {
    let mut reply = Vec::with_capacity(24 + payload.len());
    reply.extend_from_slice(&xid.to_be_bytes());
    reply.extend_from_slice(&1u32.to_be_bytes()); // REPLY
    reply.extend_from_slice(&0u32.to_be_bytes()); // MSG_ACCEPTED
    reply.extend_from_slice(&0u32.to_be_bytes()); // AUTH_NULL verf
    reply.extend_from_slice(&0u32.to_be_bytes());
    reply.extend_from_slice(&accept_stat.to_be_bytes());
    reply.extend_from_slice(payload);

    let header = 0x8000_0000u32 | (reply.len() as u32);
    let mut frame = Vec::with_capacity(4 + reply.len());
    frame.extend_from_slice(&header.to_be_bytes());
    frame.extend_from_slice(&reply);
    frame
}

fn handle_intr_callback_stream(
    mut stream: TcpStream,
    handles: &Mutex<HashMap<Vec<u8>, (u32, String)>>,
    srq_tx: &Sender<Vxi11SrqNotification>,
    shutdown: &AtomicBool,
) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
    while !shutdown.load(Ordering::Acquire) {
        let record = match read_rpc_record(&mut stream, Duration::from_millis(500)) {
            Ok(r) => r,
            Err(TransportError::Timeout(_)) => continue,
            Err(_) => break,
        };
        if record.len() < 24 {
            break;
        }
        let xid = u32::from_be_bytes(record[0..4].try_into().unwrap());
        let msg_type = u32::from_be_bytes(record[4..8].try_into().unwrap());
        let rpcvers = u32::from_be_bytes(record[8..12].try_into().unwrap());
        let prog = u32::from_be_bytes(record[12..16].try_into().unwrap());
        let vers = u32::from_be_bytes(record[16..20].try_into().unwrap());
        let proc = u32::from_be_bytes(record[20..24].try_into().unwrap());
        if msg_type != 0 || rpcvers != 2 {
            break;
        }

        // Skip cred (flavor + body) and verf (flavor + body).
        let mut off = 24usize;
        if off + 4 > record.len() {
            break;
        }
        off += 4; // cred flavor
        let Ok((_, next_off)) = read_xdr_string(&record, off) else {
            break;
        };
        off = next_off;
        if off + 4 > record.len() {
            break;
        }
        off += 4; // verf flavor
        let Ok((_, args_off)) = read_xdr_string(&record, off) else {
            break;
        };

        if prog != INTR_PROG {
            let _ = stream.write_all(&encode_rpc_reply(xid, 1, &[])); // PROG_UNAVAIL
            continue;
        }
        if vers != INTR_VERS {
            let _ = stream.write_all(&encode_rpc_reply(xid, 2, &1u32.to_be_bytes())); // PROG_MISMATCH
            continue;
        }

        match proc {
            PROC_NULL => {
                let _ = stream.write_all(&encode_rpc_reply(xid, 0, &[]));
            }
            DEVICE_INTR_SRQ => {
                let Ok((handle_slice, _)) = read_xdr_string(&record, args_off) else {
                    let _ = stream.write_all(&encode_rpc_reply(xid, 4, &[])); // GARBAGE_ARGS
                    continue;
                };
                let handle = handle_slice.to_vec();
                let meta = handles.lock().get(&handle).cloned();
                let (lid, target_name) = match meta {
                    Some((l, t)) => (Some(l), Some(t)),
                    None => (None, None),
                };
                let _ = srq_tx.send(Vxi11SrqNotification {
                    handle,
                    lid,
                    target_name,
                    received_at: chrono::Utc::now(),
                });
                let _ = stream.write_all(&encode_rpc_reply(xid, 0, &[]));
            }
            _ => {
                let _ = stream.write_all(&encode_rpc_reply(xid, 3, &[])); // PROC_UNAVAIL
            }
        }
    }
}

type SrqHandleMap = Arc<Mutex<HashMap<Vec<u8>, (u32, String)>>>;

struct Vxi11SrqServer {
    listen_addr: SocketAddr,
    host_ipv4: Ipv4Addr,
    shutdown: Arc<AtomicBool>,
    handles: SrqHandleMap,
    srq_rx: Receiver<Vxi11SrqNotification>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl Vxi11SrqServer {
    fn start(local_ip: Ipv4Addr) -> Result<Self, TransportError> {
        let bind_addr = SocketAddr::new(IpAddr::V4(local_ip), 0);
        let listener = TcpListener::bind(bind_addr).map_err(|e| {
            TransportError::Io(format!("Failed to bind VXI-11 SRQ callback server: {e}"))
        })?;
        let listen_addr = listener
            .local_addr()
            .map_err(|e| TransportError::Io(format!("Failed to inspect SRQ listener addr: {e}")))?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let handles = Arc::new(Mutex::new(HashMap::new()));
        let (srq_tx, srq_rx) = unbounded();

        let shutdown_bg = shutdown.clone();
        let handles_bg = handles.clone();
        let worker = thread::Builder::new()
            .name("vxi11-srq-0x0607b1".to_string())
            .spawn(move || {
                let mut conn_threads: Vec<JoinHandle<()>> = Vec::new();
                while !shutdown_bg.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if shutdown_bg.load(Ordering::Acquire) {
                                break;
                            }
                            let h = handles_bg.clone();
                            let tx = srq_tx.clone();
                            let sd = shutdown_bg.clone();
                            if let Ok(jh) = thread::Builder::new()
                                .name("vxi11-srq-conn".to_string())
                                .spawn(move || {
                                    handle_intr_callback_stream(stream, &h, &tx, &sd);
                                })
                            {
                                conn_threads.push(jh);
                            }
                        }
                        Err(_) => break,
                    }
                }
                for jh in conn_threads {
                    let _ = jh.join();
                }
            })
            .map_err(|e| TransportError::Io(format!("Failed to spawn VXI-11 SRQ server: {e}")))?;

        Ok(Self {
            listen_addr,
            host_ipv4: local_ip,
            shutdown,
            handles,
            srq_rx,
            worker: Mutex::new(Some(worker)),
        })
    }

    fn stop(&self) {
        if !self.shutdown.swap(true, Ordering::AcqRel) {
            let _ = TcpStream::connect_timeout(&self.listen_addr, Duration::from_millis(200));
        }
        if let Some(jh) = self.worker.lock().take() {
            let _ = jh.join();
        }
    }
}

impl Drop for Vxi11SrqServer {
    fn drop(&mut self) {
        self.stop();
    }
}

struct PooledStreamState {
    stream: Option<TcpStream>,
    broken: bool,
    xid: u32,
    active_links: usize,
    intr_server: Option<Arc<Vxi11SrqServer>>,
}

struct PooledCoreConnection {
    key: (String, u16),
    generation: u64,
    state: Mutex<PooledStreamState>,
}

struct HostPoolEntry {
    next_generation: u64,
    connections: Vec<Arc<PooledCoreConnection>>,
}

struct Vxi11PoolState {
    max_connections_per_host: usize,
    hosts: Mutex<HashMap<(String, u16), HostPoolEntry>>,
    next_handle_token: AtomicU64,
}

/// Bounded VXI-11 TCP core connection pool (`< 16` connections per gateway) with
/// connection-generation tracking so stale links are invalidated across reconnects.
#[derive(Clone)]
pub struct Vxi11ConnectionPool {
    inner: Arc<Vxi11PoolState>,
}

impl Default for Vxi11ConnectionPool {
    fn default() -> Self {
        Self::new()
    }
}

impl Vxi11ConnectionPool {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Vxi11PoolState {
                max_connections_per_host: MAX_VXI11_CONNECTIONS_PER_HOST,
                hosts: Mutex::new(HashMap::new()),
                next_handle_token: AtomicU64::new(1),
            }),
        }
    }

    /// Creates a bounded connection pool requiring `1 <= max_connections_per_host < 16`.
    pub fn with_max_connections_per_host(
        max_connections_per_host: usize,
    ) -> Result<Self, TransportError> {
        if max_connections_per_host == 0 || max_connections_per_host > VXI11_MAX_POOL_LIMIT {
            return Err(TransportError::Io(format!(
                "VXI-11 max_connections_per_host must be in 1..={VXI11_MAX_POOL_LIMIT} (< 16), got {max_connections_per_host}"
            )));
        }
        Ok(Self {
            inner: Arc::new(Vxi11PoolState {
                max_connections_per_host,
                hosts: Mutex::new(HashMap::new()),
                next_handle_token: AtomicU64::new(1),
            }),
        })
    }

    pub fn max_connections_per_host(&self) -> usize {
        self.inner.max_connections_per_host
    }

    /// Returns the number of currently active (non-broken) pooled TCP connections for `(host, port)`.
    pub fn active_connection_count(&self, host: &str, core_port: u16) -> usize {
        let key = (host.trim().to_ascii_lowercase(), core_port);
        let hosts = self.inner.hosts.lock();
        hosts.get(&key).map_or(0, |entry| {
            entry
                .connections
                .iter()
                .filter(|c| !c.state.lock().broken)
                .count()
        })
    }

    /// Returns the next generation counter for `(host, port)` (1 before any connection).
    pub fn current_generation(&self, host: &str, core_port: u16) -> u64 {
        let key = (host.trim().to_ascii_lowercase(), core_port);
        let hosts = self.inner.hosts.lock();
        hosts
            .get(&key)
            .map_or(0, |entry| entry.next_generation.saturating_sub(1))
    }

    /// Closes and invalidates all pooled TCP connections across every VXI-11 gateway.
    pub fn disconnect_all(&self) {
        let mut drained: Vec<Arc<PooledCoreConnection>> = Vec::new();
        {
            let mut hosts = self.inner.hosts.lock();
            for entry in hosts.values_mut() {
                drained.append(&mut entry.connections);
                entry.next_generation = entry.next_generation.saturating_add(1);
            }
        }
        for conn in drained {
            let mut st = conn.state.lock();
            st.broken = true;
            if let Some(stream) = st.stream.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
            if let Some(srv) = st.intr_server.take() {
                srv.stop();
            }
        }
    }

    fn acquire_connection(
        &self,
        key: (String, u16),
        addr: SocketAddr,
        connect_timeout: Duration,
        dedicated: bool,
    ) -> Result<Arc<PooledCoreConnection>, TransportError> {
        let conn_tmo = connect_timeout.max(Duration::from_millis(300));
        {
            let mut hosts = self.inner.hosts.lock();
            let entry = hosts.entry(key.clone()).or_insert_with(|| HostPoolEntry {
                next_generation: 1,
                connections: Vec::new(),
            });
            entry.connections.retain(|c| {
                let st = c.state.lock();
                !st.broken && st.stream.is_some()
            });

            if !dedicated {
                if let Some(existing) = entry.connections.first() {
                    let mut st = existing.state.lock();
                    if !st.broken && st.stream.is_some() {
                        st.active_links += 1;
                        return Ok(existing.clone());
                    }
                }
            }

            if entry.connections.len() >= self.inner.max_connections_per_host {
                return Err(TransportError::Io(format!(
                    "VXI-11 connection pool limit ({}) reached for {}:{}",
                    self.inner.max_connections_per_host, key.0, key.1
                )));
            }
        }

        // Connect outside the pool lock so other hosts are not blocked.
        let stream =
            TcpStream::connect_timeout(&addr, conn_tmo).map_err(|e| map_socket_err(e, conn_tmo))?;
        let _ = stream.set_nodelay(true);

        let mut hosts = self.inner.hosts.lock();
        let entry = hosts.entry(key.clone()).or_insert_with(|| HostPoolEntry {
            next_generation: 1,
            connections: Vec::new(),
        });
        entry.connections.retain(|c| {
            let st = c.state.lock();
            !st.broken && st.stream.is_some()
        });

        if !dedicated {
            if let Some(existing) = entry.connections.first() {
                let mut st = existing.state.lock();
                if !st.broken && st.stream.is_some() {
                    st.active_links += 1;
                    drop(st);
                    let _ = stream.shutdown(Shutdown::Both);
                    return Ok(existing.clone());
                }
            }
        }

        if entry.connections.len() >= self.inner.max_connections_per_host {
            let _ = stream.shutdown(Shutdown::Both);
            return Err(TransportError::Io(format!(
                "VXI-11 connection pool limit ({}) reached for {}:{}",
                self.inner.max_connections_per_host, key.0, key.1
            )));
        }

        let generation = entry.next_generation;
        entry.next_generation = entry.next_generation.saturating_add(1);
        let conn = Arc::new(PooledCoreConnection {
            key,
            generation,
            state: Mutex::new(PooledStreamState {
                stream: Some(stream),
                broken: false,
                xid: 1,
                active_links: 1,
                intr_server: None,
            }),
        });
        entry.connections.push(conn.clone());
        Ok(conn)
    }

    fn invalidate_connection(&self, conn: &Arc<PooledCoreConnection>) {
        let srv_to_stop = {
            let mut st = conn.state.lock();
            st.broken = true;
            if let Some(stream) = st.stream.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
            st.intr_server.take()
        };
        if let Some(srv) = srv_to_stop {
            srv.stop();
        }
        let mut hosts = self.inner.hosts.lock();
        if let Some(entry) = hosts.get_mut(&conn.key) {
            entry.connections.retain(|c| !Arc::ptr_eq(c, conn));
            if entry.next_generation <= conn.generation {
                entry.next_generation = conn.generation.saturating_add(1);
            }
        }
    }

    fn next_srq_handle(&self, lid: u32) -> [u8; VXI11_SRQ_HANDLE_LEN] {
        let token = self
            .inner
            .next_handle_token
            .fetch_add(1, Ordering::Relaxed)
            .max(1);
        let mut handle = [0u8; VXI11_SRQ_HANDLE_LEN];
        handle[0..4].copy_from_slice(&lid.to_be_bytes());
        handle[4..8].copy_from_slice(&(token as u32).to_be_bytes());
        if handle.iter().all(|&b| b == 0) {
            handle[0] = 1;
        }
        handle
    }

    #[allow(clippy::too_many_arguments)]
    fn open_gateway_session_inner(
        &self,
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        sad: Option<u8>,
        connect_timeout: Duration,
        dedicated: bool,
        monitor: BusMonitor,
    ) -> Result<Vxi11Session, TransportError> {
        let (pad, norm_sad) = validate_gpib_address(pad, sad)?;
        let device = format_vxi11_device_name(interface, pad, norm_sad)?;
        let (host_string, _) = split_vxi11_host_port(host)?;
        let endpoint = EndpointConfig::Vxi11Lan {
            host: host_string,
            interface: interface.trim().to_string(),
            pad,
            sad: norm_sad,
        };
        Vxi11Session::connect_internal(
            target_name,
            host,
            &device,
            endpoint,
            111,
            connect_timeout,
            Vxi11IoOptions::default(),
            Vxi11MaxRecvPolicy::default(),
            self.clone(),
            dedicated,
            monitor,
        )
    }

    /// Opens a pooled `Vxi11Session` to a GPIB instrument behind a VXI-11 LAN gateway.
    #[allow(clippy::too_many_arguments)]
    pub fn open_gateway_session(
        &self,
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        sad: Option<u8>,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Vxi11Session, TransportError> {
        self.open_gateway_session_inner(
            target_name,
            host,
            interface,
            pad,
            sad,
            connect_timeout,
            false,
            monitor,
        )
    }

    /// Opens a pooled `Vxi11Session` directly to an LXI VXI-11 instrument (`inst0`).
    pub fn open_direct_lxi_session(
        &self,
        target_name: &str,
        host: &str,
        device: &str,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Vxi11Session, TransportError> {
        let (host_string, _) = split_vxi11_host_port(host)?;
        let dev = {
            let trimmed = device.trim();
            if trimmed.is_empty() {
                "inst0"
            } else {
                trimmed
            }
        };
        let endpoint = EndpointConfig::LxiVxi11 {
            host: host_string,
            device: dev.to_string(),
        };
        Vxi11Session::connect_internal(
            target_name,
            host,
            dev,
            endpoint,
            111,
            connect_timeout,
            Vxi11IoOptions::default(),
            Vxi11MaxRecvPolicy::default(),
            self.clone(),
            false,
            monitor,
        )
    }

    /// Opens a dedicated (non-multiplexed) `Vxi11Session` to test or isolate pool capacity.
    #[allow(clippy::too_many_arguments)]
    pub fn open_dedicated_gateway_session(
        &self,
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        sad: Option<u8>,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Vxi11Session, TransportError> {
        self.open_gateway_session_inner(
            target_name,
            host,
            interface,
            pad,
            sad,
            connect_timeout,
            true,
            monitor,
        )
    }

    /// Opens a `Vxi11InterfaceSession` targeting a VXI-11.2 GPIB interface device (e.g. `"gpib0"`).
    pub fn open_interface_session(
        &self,
        host: &str,
        interface: &str,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Vxi11InterfaceSession, TransportError> {
        Vxi11InterfaceSession::connect_with_pool(
            host,
            interface,
            111,
            connect_timeout,
            self.clone(),
            monitor,
        )
    }
}

/// Shared VXI-11 RPC link lifecycle core used by both `Vxi11Session` (instrument) and
/// `Vxi11InterfaceSession` (GPIB interface).
struct Vxi11LinkCore {
    pool: Vxi11ConnectionPool,
    conn: Arc<PooledCoreConnection>,
    conn_generation: u64,
    conn_key: (String, u16),
    core_addr: SocketAddr,
    device_name: String,
    host_ip: IpAddr,
    abort_port: u16,
    abort_capability: Vxi11AbortCapability,
    lid: u32,
    has_active_link: bool,
    max_recv_size: u32,
    raw_max_recv_size: u32,
    max_recv_warning: Option<String>,
    max_recv_policy: Vxi11MaxRecvPolicy,
    srq_handle: Option<[u8; VXI11_SRQ_HANDLE_LEN]>,
    io_broken: bool,
    target_name: String,
}

impl Vxi11LinkCore {
    #[allow(clippy::too_many_arguments)]
    fn establish(
        target_name: &str,
        host: &str,
        device_name: &str,
        pmap_port: u16,
        connect_timeout: Duration,
        max_recv_policy: Vxi11MaxRecvPolicy,
        pool: Vxi11ConnectionPool,
        dedicated: bool,
    ) -> Result<Self, TransportError> {
        let (norm_host, core_port, core_addr) =
            resolve_core_endpoint(host, pmap_port, connect_timeout)?;
        let conn_key = (norm_host, core_port);
        let conn =
            pool.acquire_connection(conn_key.clone(), core_addr, connect_timeout, dedicated)?;
        let conn_generation = conn.generation;

        let mut core = Self {
            pool,
            conn,
            conn_generation,
            conn_key,
            core_addr,
            device_name: device_name.to_string(),
            host_ip: core_addr.ip(),
            abort_port: 0,
            abort_capability: Vxi11AbortCapability::Unavailable,
            lid: 0,
            has_active_link: false,
            max_recv_size: 1024,
            raw_max_recv_size: 1024,
            max_recv_warning: None,
            max_recv_policy,
            srq_handle: None,
            io_broken: false,
            target_name: target_name.to_string(),
        };
        core.send_create_link(connect_timeout)?;
        Ok(core)
    }

    fn send_create_link(&mut self, connect_timeout: Duration) -> Result<(), TransportError> {
        let conn_tmo = connect_timeout.max(Duration::from_millis(300));
        let mut args = Vec::with_capacity(16 + self.device_name.len());
        args.extend_from_slice(&1u32.to_be_bytes()); // client_id
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_device = false
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout = 0
        args.extend_from_slice(&xdr_string(self.device_name.as_bytes()));

        let reply = self.rpc_call(CREATE_LINK, &args, conn_tmo)?;
        if reply.len() < 16 {
            return Err(TransportError::Io("create_link reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            return Err(TransportError::Vxi11 {
                op: "create_link".into(),
                code,
            });
        }
        self.lid = u32::from_be_bytes(reply[4..8].try_into().unwrap());
        self.has_active_link = true;
        self.abort_port = u32::from_be_bytes(reply[8..12].try_into().unwrap()) as u16;
        self.abort_capability = if self.abort_port == 0 {
            Vxi11AbortCapability::Unavailable
        } else {
            Vxi11AbortCapability::StandardDefined {
                abort_port: self.abort_port,
            }
        };
        let raw_max_recv = u32::from_be_bytes(reply[12..16].try_into().unwrap());
        let (validated, warning) = validate_max_recv_size(raw_max_recv, self.max_recv_policy)?;
        self.raw_max_recv_size = raw_max_recv;
        self.max_recv_size = validated;
        self.max_recv_warning = warning;
        Ok(())
    }

    fn is_link_stale(&self) -> bool {
        if self.io_broken {
            return true;
        }
        let st = self.conn.state.lock();
        st.broken || st.stream.is_none() || self.conn.generation != self.conn_generation
    }

    fn rpc_call(
        &mut self,
        proc: u32,
        args: &[u8],
        socket_timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let result = {
            let mut st = self.conn.state.lock();
            if st.broken || st.stream.is_none() || self.conn.generation != self.conn_generation {
                self.io_broken = true;
                return Err(TransportError::DesyncSuspected);
            }
            st.xid = st.xid.wrapping_add(1).max(1);
            let xid = st.xid;
            let stream = st.stream.as_mut().unwrap();
            send_rpc(
                stream,
                xid,
                CORE_PROG,
                CORE_VERS,
                proc,
                args,
                socket_timeout,
            )
        };

        match result {
            Ok(bytes) => Ok(bytes),
            // Complete RPC reply with non-zero accept_stat preserves TCP record framing.
            Err(err @ TransportError::RpcProcUnavailable(_)) => Err(err),
            Err(err) => {
                self.io_broken = true;
                self.pool.invalidate_connection(&self.conn);
                Err(err)
            }
        }
    }

    /// Attempts a VXI-11.2 bridge-level Interface Clear (`IFC`, `device_docmd 0x20010`) on the
    /// parent GPIB interface (e.g. `"gpib0"`) before re-opening or clearing an instrument link.
    ///
    /// Returns `Ok(true)` if the bridge executed `IFC`, `Ok(false)` if the bridge does not support
    /// VXI-11.2 interface links or `IFC` (graceful fallback), or `Err(e)` if the bridge itself
    /// timed out or could not be reached.
    fn try_clear_bridge_interface(
        &self,
        iface_name: &str,
        timeout: Duration,
        monitor: &BusMonitor,
    ) -> Result<bool, TransportError> {
        let start = Instant::now();
        let conn =
            self.pool
                .acquire_connection(self.conn_key.clone(), self.core_addr, timeout, false)?;
        let rpc_tmo = rpc_socket_timeout(timeout);

        let send_on_conn =
            |proc: u32, args: &[u8], sock_tmo: Duration| -> Result<Vec<u8>, TransportError> {
                let result = {
                    let mut st = conn.state.lock();
                    if st.broken || st.stream.is_none() {
                        return Err(TransportError::DesyncSuspected);
                    }
                    st.xid = st.xid.wrapping_add(1).max(1);
                    let xid = st.xid;
                    let stream = st.stream.as_mut().unwrap();
                    send_rpc(stream, xid, CORE_PROG, CORE_VERS, proc, args, sock_tmo)
                };
                match result {
                    Ok(bytes) => Ok(bytes),
                    Err(err @ TransportError::RpcProcUnavailable(_)) => Err(err),
                    Err(err) => {
                        self.pool.invalidate_connection(&conn);
                        Err(err)
                    }
                }
            };

        let mut create_args = Vec::with_capacity(32);
        create_args.extend_from_slice(&0i32.to_be_bytes());
        create_args.extend_from_slice(&0u32.to_be_bytes());
        create_args.extend_from_slice(&0u32.to_be_bytes());
        create_args.extend_from_slice(&xdr_string(iface_name.as_bytes()));

        let create_reply = match send_on_conn(CREATE_LINK, &create_args, rpc_tmo) {
            Ok(r) => r,
            Err(TransportError::RpcProcUnavailable(_)) => {
                let mut st = conn.state.lock();
                st.active_links = st.active_links.saturating_sub(1);
                return Ok(false);
            }
            Err(e) => {
                let mut st = conn.state.lock();
                st.active_links = st.active_links.saturating_sub(1);
                return Err(e);
            }
        };
        if create_reply.len() < 16 {
            let mut st = conn.state.lock();
            st.active_links = st.active_links.saturating_sub(1);
            return Ok(false);
        }
        let create_code =
            Vxi11ErrorCode::from_i32(i32::from_be_bytes(create_reply[0..4].try_into().unwrap()));
        if !create_code.is_ok() {
            let mut st = conn.state.lock();
            st.active_links = st.active_links.saturating_sub(1);
            return match create_code {
                Vxi11ErrorCode::OperationNotSupported
                | Vxi11ErrorCode::DeviceNotAccessible
                | Vxi11ErrorCode::InvalidAddress
                | Vxi11ErrorCode::InvalidLinkIdentifier
                | Vxi11ErrorCode::ParameterError => Ok(false),
                _ => Err(TransportError::Vxi11 {
                    op: "bridge_create_link".into(),
                    code: create_code,
                }),
            };
        }
        let iface_lid = u32::from_be_bytes(create_reply[4..8].try_into().unwrap());

        let tmo_spec = compute_vxi11_timeout(timeout, Duration::ZERO, Some(1000));
        let mut docmd_args = Vec::with_capacity(32);
        docmd_args.extend_from_slice(&iface_lid.to_be_bytes());
        docmd_args.extend_from_slice(&0u32.to_be_bytes()); // flags
        docmd_args.extend_from_slice(&tmo_spec.wire_io_ms.to_be_bytes());
        docmd_args.extend_from_slice(&tmo_spec.requested_lock_ms.to_be_bytes());
        docmd_args.extend_from_slice(&VXI11_DOCMD_IFC.to_be_bytes());
        docmd_args.extend_from_slice(&0u32.to_be_bytes()); // network_order = big-endian
        docmd_args.extend_from_slice(&0i32.to_be_bytes()); // datasize = 0
        docmd_args.extend_from_slice(&xdr_string(&[])); // data_in = empty

        let docmd_outcome =
            match send_on_conn(DEVICE_DOCMD, &docmd_args, tmo_spec.effective_rpc_timeout) {
                Ok(reply) if reply.len() >= 4 => {
                    let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(
                        reply[0..4].try_into().unwrap(),
                    ));
                    if code.is_ok() {
                        monitor.broadcast(BusEvent {
                            seq: 0,
                            timestamp: chrono::Utc::now(),
                            backend: "vxi11".into(),
                            target: self.target_name.clone(),
                            direction: BusDirection::Clear,
                            payload: format!("Bridge IFC ({iface_name})"),
                            eoi: true,
                            stb: None,
                            elapsed_us: start.elapsed().as_micros() as u64,
                        });
                        Ok(true)
                    } else {
                        match code {
                            Vxi11ErrorCode::OperationNotSupported
                            | Vxi11ErrorCode::ParameterError
                            | Vxi11ErrorCode::InvalidAddress => Ok(false),
                            _ => Err(TransportError::Vxi11 {
                                op: "bridge_ifc".into(),
                                code,
                            }),
                        }
                    }
                }
                Ok(_) => Ok(false),
                Err(TransportError::RpcProcUnavailable(_)) => Ok(false),
                Err(e) => Err(e),
            };

        if iface_lid != self.lid {
            let _ = send_on_conn(
                DESTROY_LINK,
                &iface_lid.to_be_bytes(),
                Duration::from_millis(1000),
            );
        }
        {
            let mut st = conn.state.lock();
            st.active_links = st.active_links.saturating_sub(1);
        }

        docmd_outcome
    }

    fn reconnect_link(&mut self, connect_timeout: Duration) -> Result<(), TransportError> {
        let old_lid = if self.has_active_link {
            Some(self.lid)
        } else {
            None
        };

        // Release our reference count on the old connection cleanly.
        {
            let mut st = self.conn.state.lock();
            st.active_links = st.active_links.saturating_sub(1);
            if let Some(handle) = self.srq_handle.take() {
                if let Some(srv) = &st.intr_server {
                    srv.handles.lock().remove(&handle.to_vec());
                }
            }
        }

        let new_conn = self.pool.acquire_connection(
            self.conn_key.clone(),
            self.core_addr,
            connect_timeout,
            false,
        )?;
        self.conn = new_conn;
        self.conn_generation = self.conn.generation;
        self.io_broken = false;

        // Best-effort cleanup of the previous server-side link ID on the fresh TCP connection so
        // gateways with fixed link tables do not leak links across timeout-triggered reconnects.
        if let Some(prev_lid) = old_lid {
            let destroy_args = prev_lid.to_be_bytes();
            let _ = self.rpc_call(
                DESTROY_LINK,
                &destroy_args,
                connect_timeout.min(Duration::from_millis(1500)),
            );
            self.has_active_link = false;
            if self.io_broken {
                let retry_conn = self.pool.acquire_connection(
                    self.conn_key.clone(),
                    self.core_addr,
                    connect_timeout,
                    false,
                )?;
                self.conn = retry_conn;
                self.conn_generation = self.conn.generation;
                self.io_broken = false;
            }
        }

        self.send_create_link(connect_timeout)
    }

    fn device_abort(&mut self) -> Result<Vxi11ErrorCode, TransportError> {
        if self.abort_port == 0 {
            self.abort_capability = Vxi11AbortCapability::Unavailable;
            return Err(TransportError::Io(
                "VXI-11 gateway advertised abortPort=0 (abort channel unavailable)".into(),
            ));
        }
        let abort_addr = SocketAddr::new(self.host_ip, self.abort_port);
        let abort_tmo = Duration::from_millis(1200);
        let mut abort_stream = match TcpStream::connect_timeout(&abort_addr, abort_tmo) {
            Ok(s) => s,
            Err(err) => {
                self.abort_capability = Vxi11AbortCapability::Degraded {
                    abort_port: self.abort_port,
                };
                return Err(map_socket_err(err, abort_tmo));
            }
        };
        let _ = abort_stream.set_nodelay(true);
        let xid = {
            let mut st = self.conn.state.lock();
            st.xid = st.xid.wrapping_add(1).max(1);
            st.xid
        };
        let args = self.lid.to_be_bytes();
        let reply = match send_rpc(
            &mut abort_stream,
            xid,
            ABORT_PROG,
            ABORT_VERS,
            DEVICE_ABORT,
            &args,
            abort_tmo,
        ) {
            Ok(r) => r,
            Err(err) => {
                self.abort_capability = Vxi11AbortCapability::Degraded {
                    abort_port: self.abort_port,
                };
                return Err(err);
            }
        };
        if reply.len() < 4 {
            self.abort_capability = Vxi11AbortCapability::Degraded {
                abort_port: self.abort_port,
            };
            return Err(TransportError::Io("device_abort reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            self.abort_capability = Vxi11AbortCapability::Degraded {
                abort_port: self.abort_port,
            };
            return Err(TransportError::Vxi11 {
                op: "device_abort".into(),
                code,
            });
        }
        self.abort_capability = Vxi11AbortCapability::StandardDefined {
            abort_port: self.abort_port,
        };
        Ok(code)
    }

    fn ping_null(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let tmo = compute_vxi11_timeout(timeout, Duration::ZERO, Some(50));
        let reply = self.rpc_call(PROC_NULL, &[], tmo.effective_rpc_timeout)?;
        if !reply.is_empty() {
            return Err(TransportError::Io(
                "VXI-11 NULL procedure returned unexpected payload".into(),
            ));
        }
        Ok(())
    }

    fn generic_cmd(
        &mut self,
        proc: u32,
        op_name: &str,
        flags: u32,
        lock_timeout: Duration,
        io_timeout: Duration,
    ) -> Result<(), TransportError> {
        let tmo = compute_vxi11_timeout(io_timeout, lock_timeout, None);
        let mut args = Vec::with_capacity(16);
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&flags.to_be_bytes());
        args.extend_from_slice(&tmo.requested_lock_ms.to_be_bytes());
        args.extend_from_slice(&tmo.wire_io_ms.to_be_bytes());

        let reply = self.rpc_call(proc, &args, tmo.effective_rpc_timeout)?;
        if reply.len() < 4 {
            return Err(TransportError::Io(format!("{op_name} reply too short")));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            if code == Vxi11ErrorCode::IoTimeout {
                return Err(TransportError::Timeout(io_timeout));
            }
            return Err(TransportError::Vxi11 {
                op: op_name.to_string(),
                code,
            });
        }
        Ok(())
    }

    fn lock(&mut self, wait_lock: bool, lock_timeout: Duration) -> Result<(), TransportError> {
        let tmo = compute_vxi11_timeout(Duration::ZERO, lock_timeout, None);
        let flags = if wait_lock { 0x01u32 } else { 0u32 };
        let mut args = Vec::with_capacity(12);
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&flags.to_be_bytes());
        args.extend_from_slice(&tmo.requested_lock_ms.to_be_bytes());
        let reply = self.rpc_call(DEVICE_LOCK, &args, tmo.effective_rpc_timeout)?;
        if reply.len() < 4 {
            return Err(TransportError::Io("device_lock reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            if code == Vxi11ErrorCode::IoTimeout {
                return Err(TransportError::Timeout(lock_timeout));
            }
            return Err(TransportError::Vxi11 {
                op: "device_lock".into(),
                code,
            });
        }
        Ok(())
    }

    fn unlock(&mut self) -> Result<(), TransportError> {
        let args = self.lid.to_be_bytes();
        let reply = self.rpc_call(DEVICE_UNLOCK, &args, Duration::from_secs(2))?;
        if reply.len() < 4 {
            return Err(TransportError::Io("device_unlock reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            return Err(TransportError::Vxi11 {
                op: "device_unlock".into(),
                code,
            });
        }
        Ok(())
    }

    fn create_intr_chan(&mut self, timeout: Duration) -> Result<SocketAddr, TransportError> {
        let tmo = compute_vxi11_timeout(timeout, Duration::ZERO, Some(1000));
        let (local_v4, existing_srv) = {
            let st = self.conn.state.lock();
            if st.broken || st.stream.is_none() || self.conn.generation != self.conn_generation {
                return Err(TransportError::DesyncSuspected);
            }
            let local_ip = st
                .stream
                .as_ref()
                .unwrap()
                .local_addr()
                .map_err(|e| TransportError::Io(e.to_string()))?
                .ip();
            let v4 = match local_ip {
                IpAddr::V4(v4) => v4,
                IpAddr::V6(v6) if v6.is_loopback() => Ipv4Addr::LOCALHOST,
                IpAddr::V6(_) => {
                    return Err(TransportError::Io(
                        "VXI-11 create_intr_chan requires an IPv4 local endpoint".into(),
                    ))
                }
            };
            (v4, st.intr_server.clone())
        };

        let (srv, created_here) = if let Some(existing) = existing_srv {
            (existing, false)
        } else {
            (Arc::new(Vxi11SrqServer::start(local_v4)?), true)
        };

        let host_addr_u32 = u32::from(srv.host_ipv4);
        let host_port_u32 = u32::from(srv.listen_addr.port());
        let mut args = Vec::with_capacity(20);
        args.extend_from_slice(&host_addr_u32.to_be_bytes());
        args.extend_from_slice(&host_port_u32.to_be_bytes());
        args.extend_from_slice(&INTR_PROG.to_be_bytes());
        args.extend_from_slice(&INTR_VERS.to_be_bytes());
        args.extend_from_slice(&DEVICE_TCP_FAMILY.to_be_bytes());

        let reply = match self.rpc_call(CREATE_INTR_CHAN, &args, tmo.effective_rpc_timeout) {
            Ok(r) => r,
            Err(e) => {
                if created_here {
                    srv.stop();
                }
                return Err(e);
            }
        };
        if reply.len() < 4 {
            if created_here {
                srv.stop();
            }
            return Err(TransportError::Io(
                "create_intr_chan reply too short".into(),
            ));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            if created_here {
                srv.stop();
            }
            return Err(TransportError::Vxi11 {
                op: "create_intr_chan".into(),
                code,
            });
        }
        if created_here {
            let mut st = self.conn.state.lock();
            st.intr_server = Some(srv.clone());
        }
        Ok(srv.listen_addr)
    }

    fn destroy_intr_chan(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let tmo = compute_vxi11_timeout(timeout, Duration::ZERO, Some(1000));
        let reply = self.rpc_call(DESTROY_INTR_CHAN, &[], tmo.effective_rpc_timeout)?;
        if reply.len() < 4 {
            return Err(TransportError::Io(
                "destroy_intr_chan reply too short".into(),
            ));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        let srv_to_stop = {
            let mut st = self.conn.state.lock();
            st.intr_server.take()
        };
        if let Some(srv) = srv_to_stop {
            srv.handles.lock().clear();
            srv.stop();
        }
        self.srq_handle = None;
        if !code.is_ok() {
            return Err(TransportError::Vxi11 {
                op: "destroy_intr_chan".into(),
                code,
            });
        }
        Ok(())
    }

    fn enable_srq(
        &mut self,
        enable: bool,
    ) -> Result<Option<[u8; VXI11_SRQ_HANDLE_LEN]>, TransportError> {
        let handle = if enable {
            let h = self
                .srq_handle
                .unwrap_or_else(|| self.pool.next_srq_handle(self.lid));
            debug_assert!(!h.is_empty() && h.len() <= VXI11_MAX_OPAQUE_HANDLE_LEN);
            h
        } else {
            self.srq_handle.unwrap_or([0u8; VXI11_SRQ_HANDLE_LEN])
        };

        let mut args = Vec::with_capacity(16 + handle.len());
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&(u32::from(enable)).to_be_bytes());
        if enable || self.srq_handle.is_some() {
            args.extend_from_slice(&xdr_string(&handle));
        } else {
            args.extend_from_slice(&xdr_string(&[]));
        }

        let reply = self.rpc_call(DEVICE_ENABLE_SRQ, &args, Duration::from_secs(2))?;
        if reply.len() < 4 {
            return Err(TransportError::Io(
                "device_enable_srq reply too short".into(),
            ));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            return Err(TransportError::Vxi11 {
                op: "device_enable_srq".into(),
                code,
            });
        }

        let srv = { self.conn.state.lock().intr_server.clone() };
        if enable {
            self.srq_handle = Some(handle);
            if let Some(s) = srv {
                s.handles
                    .lock()
                    .insert(handle.to_vec(), (self.lid, self.target_name.clone()));
            }
            Ok(Some(handle))
        } else {
            if let Some(prev) = self.srq_handle.take() {
                if let Some(s) = srv {
                    s.handles.lock().remove(&prev.to_vec());
                }
            }
            Ok(None)
        }
    }

    fn try_recv_srq(&self) -> Option<Vxi11SrqNotification> {
        let srv = self.conn.state.lock().intr_server.clone()?;
        srv.srq_rx.try_recv().ok()
    }

    fn recv_srq_timeout(&self, timeout: Duration) -> Option<Vxi11SrqNotification> {
        let srv = self.conn.state.lock().intr_server.clone()?;
        srv.srq_rx.recv_timeout(timeout).ok()
    }

    fn device_docmd(
        &mut self,
        cmd: i32,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let tmo = compute_vxi11_timeout(timeout, Duration::ZERO, None);
        let mut args = Vec::with_capacity(32 + data_in.len());
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags = 0 (portable VXI-11)
        args.extend_from_slice(&tmo.wire_io_ms.to_be_bytes());
        args.extend_from_slice(&tmo.requested_lock_ms.to_be_bytes());
        args.extend_from_slice(&cmd.to_be_bytes());
        args.extend_from_slice(&1u32.to_be_bytes()); // network_order = true
        args.extend_from_slice(&datasize.to_be_bytes());
        args.extend_from_slice(&xdr_string(data_in));

        let reply = self.rpc_call(DEVICE_DOCMD, &args, tmo.effective_rpc_timeout)?;
        if reply.len() < 8 {
            return Err(TransportError::Io("device_docmd reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        let (data_out, _) = read_xdr_string(&reply, 4)?;
        if !code.is_ok() {
            if code == Vxi11ErrorCode::IoTimeout {
                return Err(TransportError::Timeout(timeout));
            }
            return Err(TransportError::Vxi11 {
                op: format!("device_docmd(0x{cmd:x})"),
                code,
            });
        }
        Ok(data_out.to_vec())
    }
}

impl Drop for Vxi11LinkCore {
    fn drop(&mut self) {
        let should_destroy = {
            let mut st = self.conn.state.lock();
            if let Some(handle) = self.srq_handle.take() {
                if let Some(srv) = &st.intr_server {
                    srv.handles.lock().remove(&handle.to_vec());
                }
            }
            st.active_links = st.active_links.saturating_sub(1);
            self.has_active_link
                && !self.io_broken
                && !st.broken
                && st.stream.is_some()
                && self.conn.generation == self.conn_generation
        };
        if should_destroy {
            let args = self.lid.to_be_bytes();
            let _ = self.rpc_call(DESTROY_LINK, &args, Duration::from_millis(1500));
            self.has_active_link = false;
        }
    }
}

/// VXI-11 GPIB instrument session (`gpib0,<pad>[,<sad>]` or direct LXI `inst0`).
pub struct Vxi11Session {
    endpoint: EndpointConfig,
    target_name: String,
    gate_mode: WriteGateMode,
    desync_suspected: bool,
    last_tx: String,
    monitor: BusMonitor,
    core: Vxi11LinkCore,
    io_options: Vxi11IoOptions,
    stb_timeout: Duration,
    last_partial_read: Option<Vxi11PartialRead>,
    last_partial_write: Option<Vxi11PartialWrite>,
    post_timeout_mav_guard_until: Option<Instant>,
}

impl Vxi11Session {
    pub fn new(
        host: &str,
        interface: &str,
        pad: u8,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let default_target = format!("VXI11_{}_{}", interface, pad);
        Self::new_for_target(&default_target, host, interface, pad, monitor)
    }

    pub fn new_for_target(
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Self::new_for_target_with_timeout(
            target_name,
            host,
            interface,
            pad,
            Duration::from_secs(5),
            monitor,
        )
    }

    pub fn new_for_target_with_timeout(
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Self::new_for_target_with_sad_timeout(
            target_name,
            host,
            interface,
            pad,
            None,
            connect_timeout,
            monitor,
        )
    }

    pub fn new_for_target_with_sad_timeout(
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        sad: Option<u8>,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Vxi11ConnectionPool::new().open_gateway_session(
            target_name,
            host,
            interface,
            pad,
            sad,
            connect_timeout,
            monitor,
        )
    }

    /// Connects directly to an LXI instrument's VXI-11 RPC endpoint using the raw device name
    /// (default `"inst0"`) instead of a LAN/GPIB gateway `"{interface},{pad}"` string.
    pub fn new_direct_lxi(
        target_name: &str,
        host: &str,
        device: &str,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Self::new_direct_lxi_with_timeout(
            target_name,
            host,
            device,
            Duration::from_secs(5),
            monitor,
        )
    }

    /// Connects directly to an LXI instrument's VXI-11 RPC endpoint with a bounded connect
    /// timeout using the raw device name (`"inst0"` when empty).
    pub fn new_direct_lxi_with_timeout(
        target_name: &str,
        host: &str,
        device: &str,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Vxi11ConnectionPool::new().open_direct_lxi_session(
            target_name,
            host,
            device,
            connect_timeout,
            monitor,
        )
    }

    pub fn connect_with_portmapper_port(
        host: &str,
        interface: &str,
        pad: u8,
        pmap_port: u16,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let (pad, norm_sad) = validate_gpib_address(pad, None)?;
        let (host_string, _) = split_vxi11_host_port(host)?;
        let device = format_vxi11_device_name(interface, pad, norm_sad)?;
        let target_name = format!("VXI11_{}_{}", interface, pad);
        let endpoint = EndpointConfig::Vxi11Lan {
            host: host_string,
            interface: interface.trim().to_string(),
            pad,
            sad: norm_sad,
        };
        Self::connect_internal(
            &target_name,
            host,
            &device,
            endpoint,
            pmap_port,
            Duration::from_secs(5),
            Vxi11IoOptions::default(),
            Vxi11MaxRecvPolicy::default(),
            Vxi11ConnectionPool::new(),
            false,
            monitor,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn connect_with_options(
        target_name: &str,
        host: &str,
        interface: &str,
        pad: u8,
        sad: Option<u8>,
        connect_timeout: Duration,
        io_options: Vxi11IoOptions,
        max_recv_policy: Vxi11MaxRecvPolicy,
        pool: Vxi11ConnectionPool,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let (pad, norm_sad) = validate_gpib_address(pad, sad)?;
        let (host_string, _) = split_vxi11_host_port(host)?;
        let device = format_vxi11_device_name(interface, pad, norm_sad)?;
        let endpoint = EndpointConfig::Vxi11Lan {
            host: host_string,
            interface: interface.trim().to_string(),
            pad,
            sad: norm_sad,
        };
        Self::connect_internal(
            target_name,
            host,
            &device,
            endpoint,
            111,
            connect_timeout,
            io_options,
            max_recv_policy,
            pool,
            false,
            monitor,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_internal(
        target_name: &str,
        host: &str,
        device: &str,
        endpoint: EndpointConfig,
        pmap_port: u16,
        connect_timeout: Duration,
        io_options: Vxi11IoOptions,
        max_recv_policy: Vxi11MaxRecvPolicy,
        pool: Vxi11ConnectionPool,
        dedicated: bool,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let core = Vxi11LinkCore::establish(
            target_name,
            host,
            device,
            pmap_port,
            connect_timeout,
            max_recv_policy,
            pool,
            dedicated,
        )?;
        Ok(Self {
            endpoint,
            target_name: target_name.to_string(),
            gate_mode: WriteGateMode::ReadOnly,
            desync_suspected: false,
            last_tx: String::new(),
            monitor,
            core,
            io_options,
            stb_timeout: connect_timeout.max(Duration::from_millis(150)),
            last_partial_read: None,
            last_partial_write: None,
            post_timeout_mav_guard_until: None,
        })
    }

    pub fn lid(&self) -> u32 {
        self.core.lid
    }

    pub fn connection_generation(&self) -> u64 {
        self.core.conn_generation
    }

    pub fn is_link_stale(&self) -> bool {
        self.core.is_link_stale()
    }

    pub fn abort_port(&self) -> u16 {
        self.core.abort_port
    }

    pub fn abort_capability(&self) -> Vxi11AbortCapability {
        self.core.abort_capability
    }

    pub fn max_recv_size(&self) -> u32 {
        self.core.max_recv_size
    }

    pub fn raw_max_recv_size(&self) -> u32 {
        self.core.raw_max_recv_size
    }

    pub fn max_recv_size_nonconforming(&self) -> bool {
        self.core.raw_max_recv_size < 1024
    }

    pub fn max_recv_size_warning(&self) -> Option<&str> {
        self.core.max_recv_warning.as_deref()
    }

    pub fn io_options(&self) -> Vxi11IoOptions {
        self.io_options
    }

    pub fn set_io_options(&mut self, options: Vxi11IoOptions) {
        self.io_options = options;
    }

    pub fn last_partial_read(&self) -> Option<&Vxi11PartialRead> {
        self.last_partial_read.as_ref()
    }

    pub fn take_last_partial_read(&mut self) -> Option<Vxi11PartialRead> {
        self.last_partial_read.take()
    }

    pub fn last_partial_write(&self) -> Option<&Vxi11PartialWrite> {
        self.last_partial_write.as_ref()
    }

    pub fn ping_null(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.core.ping_null(timeout)
    }

    pub fn trigger(&mut self, timeout: Duration) -> Result<(), TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core
            .generic_cmd(DEVICE_TRIGGER, "device_trigger", 0, Duration::ZERO, timeout)
    }

    pub fn remote(&mut self, timeout: Duration) -> Result<(), TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core
            .generic_cmd(DEVICE_REMOTE, "device_remote", 0, Duration::ZERO, timeout)
    }

    pub fn lock(&mut self, wait_lock: bool, lock_timeout: Duration) -> Result<(), TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core.lock(wait_lock, lock_timeout)
    }

    pub fn unlock(&mut self) -> Result<(), TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core.unlock()
    }

    pub fn device_abort(&mut self) -> Result<Vxi11ErrorCode, TransportError> {
        self.core.device_abort()
    }

    pub fn create_intr_chan(&mut self, timeout: Duration) -> Result<SocketAddr, TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core.create_intr_chan(timeout)
    }

    pub fn destroy_intr_chan(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.core.destroy_intr_chan(timeout)
    }

    pub fn enable_srq(
        &mut self,
        enable: bool,
    ) -> Result<Option<[u8; VXI11_SRQ_HANDLE_LEN]>, TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core.enable_srq(enable)
    }

    pub fn srq_handle(&self) -> Option<[u8; VXI11_SRQ_HANDLE_LEN]> {
        self.core.srq_handle
    }

    pub fn try_recv_srq(&self) -> Option<Vxi11SrqNotification> {
        self.core.try_recv_srq()
    }

    pub fn recv_srq_timeout(&self, timeout: Duration) -> Option<Vxi11SrqNotification> {
        self.core.recv_srq_timeout(timeout)
    }

    /// Executes a standard VXI-11 `device_docmd` (proc 22) with `flags = 0` and `network_order = true`.
    pub fn device_docmd(
        &mut self,
        cmd: i32,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core.device_docmd(cmd, datasize, data_in, timeout)
    }

    /// Best-effort VXI-11 `device_readstb` probe used by the post-timeout MAV guard.
    /// Never modifies `desync_suspected` if the server does not support `device_readstb`.
    fn probe_stb_mav(&mut self) -> Option<u8> {
        let mut args = Vec::with_capacity(16);
        args.extend_from_slice(&self.core.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        args.extend_from_slice(&500u32.to_be_bytes()); // io_timeout (500 ms)

        let reply = self
            .core
            .rpc_call(DEVICE_READSTB, &args, Duration::from_millis(1000))
            .ok()?;
        if reply.len() < 8 {
            return None;
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            return None;
        }
        Some(u32::from_be_bytes(reply[4..8].try_into().unwrap()) as u8)
    }

    /// Reads and discards one stale VXI-11 message while MAV (`0x10`) is asserted.
    fn drain_one_mav_reply(&mut self) -> Option<usize> {
        let (read_flags, term_char) = match self.io_options.term_char {
            Some(ch) => (0x80u32, u32::from(ch)),
            None => (0u32, 0u32),
        };
        let mut total = 0usize;
        for _ in 0..16 {
            let mut args = Vec::with_capacity(24);
            args.extend_from_slice(&self.core.lid.to_be_bytes());
            args.extend_from_slice(&self.core.max_recv_size.to_be_bytes());
            args.extend_from_slice(&300u32.to_be_bytes()); // io_timeout (300 ms)
            args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
            args.extend_from_slice(&read_flags.to_be_bytes());
            args.extend_from_slice(&term_char.to_be_bytes());

            let reply = self
                .core
                .rpc_call(DEVICE_READ, &args, Duration::from_millis(1000))
                .ok()?;
            if reply.len() < 8 {
                return None;
            }
            let code =
                Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
            let reason = i32::from_be_bytes(reply[4..8].try_into().unwrap());
            let chunk_len = read_xdr_string(&reply, 8)
                .map(|(c, _)| c.len())
                .unwrap_or(0);
            total += chunk_len;
            if !code.is_ok() {
                return (total > 0).then_some(total);
            }
            if (reason & 0x04) != 0 || (reason & 0x02) != 0 || chunk_len == 0 {
                return Some(total);
            }
        }
        Some(total)
    }

    /// After a timeout + `clear()`, checks IEEE-488.2 STB MAV (`0x10`) before transmitting a
    /// command so a late reply retained across `DEVICE_CLEAR` by a non-standard instrument is
    /// discarded rather than returned as a later query's reply.
    fn drain_pending_mav_if_guarded(&mut self) {
        const IEEE488_STB_MAV: u8 = 0x10;
        const MAX_MAV_DRAIN_READS: usize = 4;

        let Some(until) = self.post_timeout_mav_guard_until else {
            return;
        };
        if Instant::now() >= until {
            self.post_timeout_mav_guard_until = None;
            return;
        }
        if self.desync_suspected || self.is_link_stale() {
            return;
        }

        for _ in 0..MAX_MAV_DRAIN_READS {
            let Some(stb) = self.probe_stb_mav() else {
                self.post_timeout_mav_guard_until = None;
                return;
            };
            if (stb & IEEE488_STB_MAV) == 0 {
                return;
            }
            let Some(discarded) = self.drain_one_mav_reply() else {
                return;
            };
            self.emit(
                BusDirection::Clear,
                &format!("MAV drain: discarded stale post-timeout reply ({discarded} bytes)"),
                Duration::ZERO,
            );
        }
    }

    fn prepare_write_and_gate(&mut self, cmd_text: &str) -> Result<(), TransportError> {
        let is_emergency = crate::gate::is_emergency_safe_command(cmd_text);
        if (self.desync_suspected || self.is_link_stale()) && !is_emergency {
            return Err(TransportError::DesyncSuspected);
        }
        if (self.desync_suspected || self.is_link_stale()) && is_emergency {
            self.clear()?;
        }
        if let Err(e) = check_gate(cmd_text, self.gate_mode) {
            self.emit(BusDirection::GateRefused, cmd_text, Duration::ZERO);
            return Err(e);
        }
        if !is_emergency {
            self.drain_pending_mav_if_guarded();
        }
        Ok(())
    }

    /// Binary-safe raw write (subject to `WriteGateMode` validation on the decoded command text).
    pub fn write_raw(&mut self, payload: &[u8], timeout: Duration) -> Result<(), TransportError> {
        let cmd_text = String::from_utf8_lossy(payload);
        self.prepare_write_and_gate(&cmd_text)?;
        self.write_payload_internal(payload, &cmd_text, timeout)
    }

    fn write_payload_internal(
        &mut self,
        payload: &[u8],
        display_cmd: &str,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.last_partial_write = None;
        let start = Instant::now();
        let tmo = compute_vxi11_timeout(timeout, Duration::ZERO, None);
        let overall_deadline = start + tmo.effective_rpc_timeout.max(Duration::from_millis(50));

        if payload.is_empty() {
            let mut args = Vec::with_capacity(20);
            args.extend_from_slice(&self.core.lid.to_be_bytes());
            args.extend_from_slice(&tmo.wire_io_ms.to_be_bytes());
            args.extend_from_slice(&tmo.requested_lock_ms.to_be_bytes());
            args.extend_from_slice(&0x08u32.to_be_bytes());
            args.extend_from_slice(&xdr_string(b""));

            let reply = match self
                .core
                .rpc_call(DEVICE_WRITE, &args, tmo.effective_rpc_timeout)
            {
                Ok(r) => r,
                Err(TransportError::Timeout(_)) => {
                    self.desync_suspected = true;
                    self.emit(BusDirection::Error, display_cmd, start.elapsed());
                    return Err(TransportError::Timeout(timeout));
                }
                Err(e) => {
                    self.desync_suspected = true;
                    self.emit(
                        BusDirection::Error,
                        &format!("write `{}` failed: {e}", display_cmd.trim()),
                        start.elapsed(),
                    );
                    return Err(e);
                }
            };
            if reply.len() < 8 {
                self.desync_suspected = true;
                self.emit(BusDirection::Error, display_cmd, start.elapsed());
                return Err(TransportError::Io("device_write reply too short".into()));
            }
            let code =
                Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
            if !code.is_ok() {
                if code == Vxi11ErrorCode::IoTimeout {
                    self.desync_suspected = true;
                    self.emit(BusDirection::Error, display_cmd, start.elapsed());
                    return Err(TransportError::Timeout(timeout));
                }
                self.emit(BusDirection::Error, display_cmd, start.elapsed());
                return Err(TransportError::Vxi11 {
                    op: "device_write".into(),
                    code,
                });
            }
            self.last_tx = display_cmd.trim().to_string();
            self.emit(BusDirection::Tx, display_cmd, start.elapsed());
            return Ok(());
        }

        let mut offset = 0usize;
        while offset < payload.len() {
            let now = Instant::now();
            if now >= overall_deadline {
                self.desync_suspected = true;
                self.last_partial_write = Some(Vxi11PartialWrite {
                    bytes_written: offset,
                    total_bytes: payload.len(),
                    error_code: Some(Vxi11ErrorCode::IoTimeout),
                    stalled: false,
                });
                self.emit(
                    BusDirection::Error,
                    &format!(
                        "write overall deadline exceeded after {offset}/{} bytes",
                        payload.len()
                    ),
                    start.elapsed(),
                );
                return Err(TransportError::Timeout(timeout));
            }
            let remaining_rpc = overall_deadline
                .saturating_duration_since(now)
                .min(tmo.effective_rpc_timeout);

            let chunk_size =
                std::cmp::min(self.core.max_recv_size as usize, payload.len() - offset);
            let is_last = offset + chunk_size == payload.len();
            let flags = if is_last { 0x08u32 } else { 0u32 };

            let mut args = Vec::with_capacity(20 + chunk_size);
            args.extend_from_slice(&self.core.lid.to_be_bytes());
            args.extend_from_slice(&tmo.wire_io_ms.to_be_bytes());
            args.extend_from_slice(&tmo.requested_lock_ms.to_be_bytes());
            args.extend_from_slice(&flags.to_be_bytes());
            args.extend_from_slice(&xdr_string(&payload[offset..offset + chunk_size]));

            let reply = match self.core.rpc_call(DEVICE_WRITE, &args, remaining_rpc) {
                Ok(r) => r,
                Err(TransportError::Timeout(_)) => {
                    self.desync_suspected = true;
                    self.last_partial_write = Some(Vxi11PartialWrite {
                        bytes_written: offset,
                        total_bytes: payload.len(),
                        error_code: None,
                        stalled: false,
                    });
                    self.emit(
                        BusDirection::Error,
                        &format!(
                            "write timeout after {offset}/{} bytes (`{}`)",
                            payload.len(),
                            display_cmd.trim()
                        ),
                        start.elapsed(),
                    );
                    return Err(TransportError::Timeout(timeout));
                }
                Err(e) => {
                    self.desync_suspected = true;
                    self.last_partial_write = Some(Vxi11PartialWrite {
                        bytes_written: offset,
                        total_bytes: payload.len(),
                        error_code: None,
                        stalled: false,
                    });
                    self.emit(
                        BusDirection::Error,
                        &format!(
                            "write `{}` failed after {offset}/{} bytes: {e}",
                            display_cmd.trim(),
                            payload.len()
                        ),
                        start.elapsed(),
                    );
                    return Err(e);
                }
            };
            if reply.len() < 8 {
                self.desync_suspected = true;
                self.last_partial_write = Some(Vxi11PartialWrite {
                    bytes_written: offset,
                    total_bytes: payload.len(),
                    error_code: None,
                    stalled: false,
                });
                self.emit(BusDirection::Error, display_cmd, start.elapsed());
                return Err(TransportError::Io("device_write reply too short".into()));
            }

            let code =
                Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
            let reported_size = u32::from_be_bytes(reply[4..8].try_into().unwrap()) as usize;

            if !code.is_ok() {
                let accepted = reported_size.min(chunk_size);
                let total_written = offset + accepted;
                self.last_partial_write = Some(Vxi11PartialWrite {
                    bytes_written: total_written,
                    total_bytes: payload.len(),
                    error_code: Some(code),
                    stalled: false,
                });
                if code == Vxi11ErrorCode::IoTimeout {
                    self.desync_suspected = true;
                    self.emit(
                        BusDirection::Error,
                        &format!(
                            "device_write timeout after {total_written}/{} bytes",
                            payload.len()
                        ),
                        start.elapsed(),
                    );
                    return Err(TransportError::Timeout(timeout));
                }
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!(
                        "device_write {code} after {total_written}/{} bytes",
                        payload.len()
                    ),
                    start.elapsed(),
                );
                return Err(TransportError::Vxi11 {
                    op: "device_write".into(),
                    code,
                });
            }

            if reported_size == 0 {
                self.desync_suspected = true;
                self.last_partial_write = Some(Vxi11PartialWrite {
                    bytes_written: offset,
                    total_bytes: payload.len(),
                    error_code: Some(code),
                    stalled: true,
                });
                let msg = format!(
                    "VXI-11 device_write zero-progress stall at {offset}/{} bytes",
                    payload.len()
                );
                self.emit(BusDirection::Error, &msg, start.elapsed());
                return Err(TransportError::Io(msg));
            }
            if reported_size > chunk_size {
                self.desync_suspected = true;
                self.last_partial_write = Some(Vxi11PartialWrite {
                    bytes_written: offset,
                    total_bytes: payload.len(),
                    error_code: Some(code),
                    stalled: false,
                });
                let msg = format!(
                    "VXI-11 device_write reported {reported_size} bytes > chunk size {chunk_size} at {offset}/{}",
                    payload.len()
                );
                self.emit(BusDirection::Error, &msg, start.elapsed());
                return Err(TransportError::Io(msg));
            }

            offset += reported_size;
        }

        self.last_tx = display_cmd.trim().to_string();
        self.emit(BusDirection::Tx, display_cmd, start.elapsed());
        Ok(())
    }

    fn emit(&self, dir: BusDirection, payload: &str, elapsed: Duration) {
        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: chrono::Utc::now(),
            backend: "vxi11".into(),
            target: self.target_name.clone(),
            direction: dir,
            payload: payload.to_string(),
            eoi: true,
            stb: None,
            elapsed_us: elapsed.as_micros() as u64,
        });
    }
}

impl GpibSession for Vxi11Session {
    fn target_name(&self) -> &str {
        &self.target_name
    }

    fn endpoint(&self) -> &EndpointConfig {
        &self.endpoint
    }

    fn gate_mode(&self) -> WriteGateMode {
        self.gate_mode
    }

    fn set_gate_mode(&mut self, mode: WriteGateMode) {
        self.gate_mode = mode;
    }

    fn is_desync_suspected(&self) -> bool {
        self.desync_suspected || self.is_link_stale()
    }

    fn write(&mut self, cmd: &str, timeout: Duration) -> Result<(), TransportError> {
        self.prepare_write_and_gate(cmd)?;
        let mut wire = cmd.as_bytes().to_vec();
        if let Some(eol) = self.io_options.append_eol {
            if !wire.is_empty() && wire.last().copied() != Some(eol) {
                wire.push(eol);
            }
        }
        self.write_payload_internal(&wire, cmd, timeout)
    }

    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }

        self.last_partial_read = None;
        let start = Instant::now();
        let mut data_out = Vec::new();
        let mut last_reason = 0i32;
        let tmo = compute_vxi11_timeout(timeout, Duration::ZERO, None);

        let (read_flags, term_char) = match self.io_options.term_char {
            Some(ch) => (0x80u32, u32::from(ch)),
            None => (0u32, 0u32),
        };

        let ctx_cmd = if self.last_tx.is_empty() {
            "none".to_string()
        } else {
            self.last_tx.clone()
        };

        const MAX_READ_BYTES: usize = 16 * 1024 * 1024;
        const MAX_CONSECUTIVE_EMPTY_CHUNKS: usize = 8;
        let mut consecutive_empty = 0usize;
        let overall_deadline = start + tmo.effective_rpc_timeout.max(Duration::from_millis(50));

        loop {
            let now = Instant::now();
            if now >= overall_deadline {
                self.desync_suspected = true;
                let partial_len = data_out.len();
                if !data_out.is_empty() {
                    self.last_partial_read = Some(Vxi11PartialRead {
                        data: data_out,
                        last_reason,
                        error_code: Some(Vxi11ErrorCode::IoTimeout),
                        timed_out: true,
                    });
                }
                self.emit(
                    BusDirection::Error,
                    &format!(
                        "read_to_eoi overall deadline exceeded waiting for reply to `{ctx_cmd}` (preserved {partial_len} partial bytes)"
                    ),
                    start.elapsed(),
                );
                return Err(TransportError::Timeout(timeout));
            }
            let remaining_rpc = overall_deadline
                .saturating_duration_since(now)
                .min(tmo.effective_rpc_timeout);

            let mut args = Vec::with_capacity(24);
            args.extend_from_slice(&self.core.lid.to_be_bytes());
            args.extend_from_slice(&self.core.max_recv_size.to_be_bytes()); // request_size
            args.extend_from_slice(&tmo.wire_io_ms.to_be_bytes()); // io_timeout
            args.extend_from_slice(&tmo.requested_lock_ms.to_be_bytes()); // lock_timeout
            args.extend_from_slice(&read_flags.to_be_bytes()); // flags
            args.extend_from_slice(&term_char.to_be_bytes()); // term_char

            let reply = match self.core.rpc_call(DEVICE_READ, &args, remaining_rpc) {
                Ok(r) => r,
                Err(TransportError::Timeout(_)) => {
                    self.desync_suspected = true;
                    let elapsed = start.elapsed();
                    let partial_len = data_out.len();
                    if !data_out.is_empty() {
                        self.last_partial_read = Some(Vxi11PartialRead {
                            data: data_out,
                            last_reason,
                            error_code: None,
                            timed_out: true,
                        });
                    }
                    let detail = format!(
                        "read_to_eoi socket timeout after {:.2}s waiting for reply to `{ctx_cmd}` (preserved {partial_len} partial bytes)",
                        elapsed.as_secs_f64()
                    );
                    self.emit(BusDirection::Error, &detail, elapsed);
                    return Err(TransportError::Timeout(timeout));
                }
                Err(e) => {
                    self.desync_suspected = true;
                    if !data_out.is_empty() {
                        self.last_partial_read = Some(Vxi11PartialRead {
                            data: data_out,
                            last_reason,
                            error_code: None,
                            timed_out: false,
                        });
                    }
                    self.emit(
                        BusDirection::Error,
                        &format!("read_to_eoi failed (after TX `{ctx_cmd}`): {e}"),
                        start.elapsed(),
                    );
                    return Err(e);
                }
            };

            if reply.len() < 8 {
                self.desync_suspected = true;
                if !data_out.is_empty() {
                    self.last_partial_read = Some(Vxi11PartialRead {
                        data: data_out,
                        last_reason,
                        error_code: None,
                        timed_out: false,
                    });
                }
                self.emit(
                    BusDirection::Error,
                    &format!("read_to_eoi short reply (after TX `{ctx_cmd}`)"),
                    start.elapsed(),
                );
                return Err(TransportError::Io(format!(
                    "VXI-11 device_read reply too short on {} after `{ctx_cmd}`",
                    self.endpoint.bus_summary()
                )));
            }

            let code =
                Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
            last_reason = i32::from_be_bytes(reply[4..8].try_into().unwrap());

            if reply.len() >= 12 {
                let chunk = match read_xdr_string(&reply, 8) {
                    Ok((c, _)) => c,
                    Err(e) => {
                        self.desync_suspected = true;
                        if !data_out.is_empty() {
                            self.last_partial_read = Some(Vxi11PartialRead {
                                data: data_out,
                                last_reason,
                                error_code: Some(code),
                                timed_out: false,
                            });
                        }
                        return Err(e);
                    }
                };
                if data_out.len().saturating_add(chunk.len()) > MAX_READ_BYTES {
                    self.desync_suspected = true;
                    if !data_out.is_empty() {
                        self.last_partial_read = Some(Vxi11PartialRead {
                            data: data_out,
                            last_reason,
                            error_code: Some(code),
                            timed_out: false,
                        });
                    }
                    return Err(TransportError::Io(format!(
                        "VXI-11 device_read exceeded maximum response size ({MAX_READ_BYTES} bytes) on {}",
                        self.endpoint.bus_summary()
                    )));
                }
                data_out.extend_from_slice(chunk);
                if chunk.is_empty() && code.is_ok() {
                    consecutive_empty += 1;
                } else if !chunk.is_empty() {
                    consecutive_empty = 0;
                }
            } else if code.is_ok() {
                self.desync_suspected = true;
                if !data_out.is_empty() {
                    self.last_partial_read = Some(Vxi11PartialRead {
                        data: data_out,
                        last_reason,
                        error_code: Some(code),
                        timed_out: false,
                    });
                }
                return Err(TransportError::Io(
                    "VXI-11 device_read reply missing XDR data length".into(),
                ));
            }

            if !code.is_ok() {
                let elapsed = start.elapsed();
                let partial_len = data_out.len();
                if !data_out.is_empty() {
                    self.last_partial_read = Some(Vxi11PartialRead {
                        data: data_out,
                        last_reason,
                        error_code: Some(code),
                        timed_out: code == Vxi11ErrorCode::IoTimeout,
                    });
                }
                if code == Vxi11ErrorCode::IoTimeout {
                    self.desync_suspected = true;
                    let detail = format!(
                        "read_to_eoi timeout after {:.2}s waiting for reply to `{ctx_cmd}` (preserved {partial_len} partial bytes)",
                        elapsed.as_secs_f64()
                    );
                    self.emit(BusDirection::Error, &detail, elapsed);
                    return Err(TransportError::Timeout(timeout));
                }
                if matches!(code, Vxi11ErrorCode::Abort | Vxi11ErrorCode::IoError) {
                    self.desync_suspected = true;
                }
                let detail = format!(
                    "device_read {code} (after TX `{ctx_cmd}`, preserved {partial_len} partial bytes)"
                );
                self.emit(BusDirection::Error, &detail, elapsed);
                return Err(TransportError::Vxi11 {
                    op: "device_read".into(),
                    code,
                });
            }

            if (last_reason & 0x04) != 0 || (last_reason & 0x02) != 0 {
                break;
            }
            if consecutive_empty >= MAX_CONSECUTIVE_EMPTY_CHUNKS {
                self.desync_suspected = true;
                if !data_out.is_empty() {
                    self.last_partial_read = Some(Vxi11PartialRead {
                        data: data_out,
                        last_reason,
                        error_code: None,
                        timed_out: false,
                    });
                }
                return Err(TransportError::Io(format!(
                    "VXI-11 device_read returned {consecutive_empty} consecutive empty chunks without EOI on {}",
                    self.endpoint.bus_summary()
                )));
            }
        }

        let s = String::from_utf8_lossy(&data_out).to_string();
        self.emit(BusDirection::Rx, &s, start.elapsed());
        Ok(data_out)
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        let bytes = self.read_bytes_to_eoi(timeout)?;
        let mut s = String::from_utf8_lossy(&bytes).into_owned();
        if self.io_options.strip_trailing_eol {
            while s.ends_with('\r') || s.ends_with('\n') {
                s.pop();
            }
        }
        Ok(s)
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        self.read_stb_with_timeout(self.stb_timeout)
    }

    fn read_stb_with_timeout(&mut self, timeout: Duration) -> Result<u8, TransportError> {
        if self.desync_suspected || self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        let start = Instant::now();
        let mut args = Vec::with_capacity(16);
        args.extend_from_slice(&self.core.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        let stb_tmo = timeout.max(Duration::from_millis(150));
        let stb_io_ms = stb_tmo.as_millis().min(u32::MAX as u128) as u32;
        args.extend_from_slice(&stb_io_ms.to_be_bytes()); // io_timeout
                                                          // Give the gateway slightly longer than io_timeout to return a clean RPC IoTimeout reply
                                                          // before the client TCP socket times out.
        let rpc_tmo = stb_tmo.saturating_add(Duration::from_millis(1000));

        let reply = match self.core.rpc_call(DEVICE_READSTB, &args, rpc_tmo) {
            Ok(r) => r,
            Err(TransportError::Timeout(_)) => {
                self.desync_suspected = true;
                self.emit(BusDirection::Error, "read_stb", start.elapsed());
                return Err(TransportError::Timeout(stb_tmo));
            }
            Err(e) => {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!("read_stb failed: {e}"),
                    start.elapsed(),
                );
                return Err(e);
            }
        };
        if reply.len() < 8 {
            self.emit(BusDirection::Error, "read_stb", start.elapsed());
            return Err(TransportError::Io("device_readstb reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            if code == Vxi11ErrorCode::IoTimeout {
                // The VXI-11 gateway returned a complete RPC reply (no TCP framing desync);
                // keep `desync_suspected` false so long SPOLL loops sharing a gateway can retry
                // cleanly without issuing a destructive bus-wide IFC clear.
                self.emit(BusDirection::Error, "read_stb", start.elapsed());
                return Err(TransportError::Timeout(stb_tmo));
            }
            self.emit(BusDirection::Error, "read_stb", start.elapsed());
            return Err(TransportError::Vxi11 {
                op: "device_readstb".into(),
                code,
            });
        }

        let stb = u32::from_be_bytes(reply[4..8].try_into().unwrap()) as u8;

        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: chrono::Utc::now(),
            backend: "vxi11".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Spoll,
            payload: format!("STB: {}", stb),
            eoi: true,
            stb: Some(stb),
            elapsed_us: start.elapsed().as_micros() as u64,
        });

        Ok(stb)
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        let was_desync = self.desync_suspected || self.is_link_stale();
        let start = Instant::now();
        if self.core.abort_port != 0 {
            let _ = self.core.device_abort();
        }

        // Ordered bridge-first recovery on desynced/stale VXI-11 gateway sessions:
        // 1) device_abort (above), 2) VXI-11.2 bridge IFC (0x20010 on e.g. "gpib0", with graceful
        // fallback if unsupported), 3) clean link reconnect, 4) instrument DEVICE_CLEAR (SDC).
        if was_desync {
            if let Some(iface_name) =
                vxi11_bridge_interface_name(&self.core.device_name).map(str::to_string)
            {
                if self.is_link_stale() {
                    self.core.pool.invalidate_connection(&self.core.conn);
                }
                if let Err(err) = self.core.try_clear_bridge_interface(
                    &iface_name,
                    Duration::from_secs(3),
                    &self.monitor,
                ) {
                    self.desync_suspected = true;
                    self.emit(
                        BusDirection::Error,
                        &format!("bridge IFC ({iface_name}) failed: {err}"),
                        start.elapsed(),
                    );
                    return Err(err);
                }
            }
        }

        if self.is_link_stale() {
            if let Err(err) = self.core.reconnect_link(Duration::from_secs(5)) {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!("clear reconnect failed: {err}"),
                    start.elapsed(),
                );
                return Err(err);
            }
        }

        let mut args = Vec::with_capacity(16);
        args.extend_from_slice(&self.core.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        args.extend_from_slice(&5000u32.to_be_bytes()); // io_timeout

        let reply = match self
            .core
            .rpc_call(DEVICE_CLEAR, &args, Duration::from_secs(7))
        {
            Ok(r) => r,
            Err(err) => {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!("clear failed: {err}"),
                    start.elapsed(),
                );
                return Err(err);
            }
        };
        if reply.len() < 4 {
            self.desync_suspected = true;
            self.emit(BusDirection::Error, "clear", start.elapsed());
            return Err(TransportError::Io("device_clear reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            self.desync_suspected = true;
            self.emit(BusDirection::Error, "clear", start.elapsed());
            return Err(TransportError::Vxi11 {
                op: "device_clear".into(),
                code,
            });
        }

        self.desync_suspected = false;
        self.emit(BusDirection::Clear, "DCL / Clear", start.elapsed());
        if was_desync {
            self.post_timeout_mav_guard_until = Some(Instant::now() + Duration::from_secs(10));
            self.drain_pending_mav_if_guarded();
        }
        Ok(())
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        let mut args = Vec::with_capacity(16);
        args.extend_from_slice(&self.core.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        args.extend_from_slice(&3000u32.to_be_bytes()); // io_timeout

        let reply = match self
            .core
            .rpc_call(DEVICE_LOCAL, &args, Duration::from_secs(4))
        {
            Ok(r) => r,
            Err(e) => {
                self.emit(
                    BusDirection::Error,
                    &format!("go_local failed: {e}"),
                    start.elapsed(),
                );
                return Err(e);
            }
        };
        if reply.len() < 4 {
            self.emit(BusDirection::Error, "go_local", start.elapsed());
            return Err(TransportError::Io("device_local reply too short".into()));
        }
        let code = Vxi11ErrorCode::from_i32(i32::from_be_bytes(reply[0..4].try_into().unwrap()));
        if !code.is_ok() {
            self.emit(BusDirection::Error, "go_local", start.elapsed());
            return Err(TransportError::Vxi11 {
                op: "device_local".into(),
                code,
            });
        }
        self.emit(BusDirection::Local, "GTL", start.elapsed());
        Ok(())
    }
}

/// Distinct VXI-11.2 GPIB Interface Session (e.g. `"gpib0"` without `,pad` device suffix)
/// supporting typed Table B.1 `device_docmd` operations and NDAC listener discovery.
pub struct Vxi11InterfaceSession {
    interface_name: String,
    monitor: BusMonitor,
    core: Vxi11LinkCore,
}

impl Vxi11InterfaceSession {
    pub fn connect(
        host: &str,
        interface: &str,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Self::connect_with_pool(
            host,
            interface,
            111,
            connect_timeout,
            Vxi11ConnectionPool::new(),
            monitor,
        )
    }

    pub fn connect_with_pool(
        host: &str,
        interface: &str,
        pmap_port: u16,
        connect_timeout: Duration,
        pool: Vxi11ConnectionPool,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let intf = interface.trim();
        if intf.is_empty() || intf.contains(',') {
            return Err(TransportError::Io(format!(
                "VXI-11 GPIB interface name `{interface}` must be non-empty and must not include a `,pad` instrument address"
            )));
        }
        let target_name = format!("VXI11_IF_{intf}");
        let core = Vxi11LinkCore::establish(
            &target_name,
            host,
            intf,
            pmap_port,
            connect_timeout,
            Vxi11MaxRecvPolicy::default(),
            pool,
            false,
        )?;
        Ok(Self {
            interface_name: intf.to_string(),
            monitor,
            core,
        })
    }

    pub fn interface_name(&self) -> &str {
        &self.interface_name
    }

    pub fn lid(&self) -> u32 {
        self.core.lid
    }

    pub fn connection_generation(&self) -> u64 {
        self.core.conn_generation
    }

    pub fn is_link_stale(&self) -> bool {
        self.core.is_link_stale()
    }

    pub fn abort_capability(&self) -> Vxi11AbortCapability {
        self.core.abort_capability
    }

    pub fn ping_null(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.core.ping_null(timeout)
    }

    pub fn lock(&mut self, wait_lock: bool, lock_timeout: Duration) -> Result<(), TransportError> {
        self.core.lock(wait_lock, lock_timeout)
    }

    pub fn unlock(&mut self) -> Result<(), TransportError> {
        self.core.unlock()
    }

    pub fn device_abort(&mut self) -> Result<Vxi11ErrorCode, TransportError> {
        self.core.device_abort()
    }

    pub fn create_intr_chan(&mut self, timeout: Duration) -> Result<SocketAddr, TransportError> {
        self.core.create_intr_chan(timeout)
    }

    pub fn destroy_intr_chan(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.core.destroy_intr_chan(timeout)
    }

    pub fn enable_srq(
        &mut self,
        enable: bool,
    ) -> Result<Option<[u8; VXI11_SRQ_HANDLE_LEN]>, TransportError> {
        self.core.enable_srq(enable)
    }

    pub fn try_recv_srq(&self) -> Option<Vxi11SrqNotification> {
        self.core.try_recv_srq()
    }

    pub fn recv_srq_timeout(&self, timeout: Duration) -> Option<Vxi11SrqNotification> {
        self.core.recv_srq_timeout(timeout)
    }

    /// Executes a portable VXI-11 `device_docmd` (proc 22) with `flags = 0` and `network_order = true`.
    pub fn device_docmd(
        &mut self,
        cmd: i32,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        if self.is_link_stale() {
            return Err(TransportError::DesyncSuspected);
        }
        self.core.device_docmd(cmd, datasize, data_in, timeout)
    }

    /// VXI-11.2 `0x20000` (`Send Command`): transmits raw IEEE-488.1 multiline command bytes with ATN asserted.
    pub fn send_command(
        &mut self,
        commands: &[u8],
        timeout: Duration,
    ) -> Result<(), TransportError> {
        if commands.is_empty() {
            return Err(TransportError::Io(
                "VXI-11.2 Send Command (0x20000) requires at least 1 command byte".into(),
            ));
        }
        let data_out = self.device_docmd(VXI11_DOCMD_SEND_COMMAND, 1, commands, timeout)?;
        if !data_out.is_empty() {
            return Err(TransportError::Io(format!(
                "VXI-11.2 Send Command expected empty data_out, got {} bytes",
                data_out.len()
            )));
        }
        Ok(())
    }

    /// VXI-11.2 `0x20001` (`Bus Status`): queries GPIB bus status selectors `1..=8`.
    pub fn bus_status(
        &mut self,
        selector: Vxi11BusStatusSelector,
        timeout: Duration,
    ) -> Result<i16, TransportError> {
        let payload = selector.as_u16().to_be_bytes();
        let data_out = self.device_docmd(VXI11_DOCMD_BUS_STATUS, 2, &payload, timeout)?;
        if data_out.len() != 2 {
            return Err(TransportError::Io(format!(
                "VXI-11.2 Bus Status (0x20001) expected 2-byte reply, got {} bytes",
                data_out.len()
            )));
        }
        Ok(i16::from_be_bytes([data_out[0], data_out[1]]))
    }

    /// VXI-11.2 `0x20002` (`ATN`): asserts (`true`) or unasserts (`false`) the GPIB ATN line.
    pub fn set_atn(&mut self, assert: bool, timeout: Duration) -> Result<(), TransportError> {
        let val: u16 = u16::from(assert);
        let data_out = self.device_docmd(VXI11_DOCMD_ATN, 2, &val.to_be_bytes(), timeout)?;
        if !data_out.is_empty() {
            return Err(TransportError::Io(format!(
                "VXI-11.2 ATN (0x20002) expected empty data_out, got {} bytes",
                data_out.len()
            )));
        }
        Ok(())
    }

    /// VXI-11.2 `0x20003` (`REN`): asserts (`true`) or unasserts (`false`) the GPIB REN line.
    pub fn set_ren(&mut self, assert: bool, timeout: Duration) -> Result<(), TransportError> {
        let val: u16 = u16::from(assert);
        let data_out = self.device_docmd(VXI11_DOCMD_REN, 2, &val.to_be_bytes(), timeout)?;
        if !data_out.is_empty() {
            return Err(TransportError::Io(format!(
                "VXI-11.2 REN (0x20003) expected empty data_out, got {} bytes",
                data_out.len()
            )));
        }
        Ok(())
    }

    /// VXI-11.2 `0x20004` (`Pass Control`): passes GPIB Controller-in-Charge to `pad` (`0..=30`).
    pub fn pass_control(&mut self, pad: u8, timeout: Duration) -> Result<(), TransportError> {
        let (pad, _) = validate_gpib_address(pad, None)?;
        let payload = u32::from(pad).to_be_bytes();
        let data_out = self.device_docmd(VXI11_DOCMD_PASS_CONTROL, 4, &payload, timeout)?;
        if !data_out.is_empty() {
            return Err(TransportError::Io(format!(
                "VXI-11.2 Pass Control (0x20004) expected empty data_out, got {} bytes",
                data_out.len()
            )));
        }
        Ok(())
    }

    /// VXI-11.2 `0x2000a` (`Bus Address`): configures the interface controller's GPIB primary address (`0..=30`).
    pub fn set_bus_address(&mut self, pad: u8, timeout: Duration) -> Result<(), TransportError> {
        let (pad, _) = validate_gpib_address(pad, None)?;
        let payload = u32::from(pad).to_be_bytes();
        let data_out = self.device_docmd(VXI11_DOCMD_BUS_ADDRESS, 4, &payload, timeout)?;
        if !data_out.is_empty() {
            return Err(TransportError::Io(format!(
                "VXI-11.2 Bus Address (0x2000a) expected empty data_out, got {} bytes",
                data_out.len()
            )));
        }
        Ok(())
    }

    /// VXI-11.2 `0x20010` (`IFC`): asserts IEEE-488 Interface Clear (explicit caller operation).
    pub fn ifc(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let start = Instant::now();
        let data_out = self.device_docmd(VXI11_DOCMD_IFC, 0, &[], timeout)?;
        if !data_out.is_empty() {
            return Err(TransportError::Io(format!(
                "VXI-11.2 IFC (0x20010) expected empty data_out, got {} bytes",
                data_out.len()
            )));
        }
        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: chrono::Utc::now(),
            backend: "vxi11".into(),
            target: self.core.target_name.clone(),
            direction: BusDirection::Clear,
            payload: format!("IFC ({})", self.interface_name),
            eoi: true,
            stb: None,
            elapsed_us: start.elapsed().as_micros() as u64,
        });
        Ok(())
    }

    /// Discovers responding IEEE-488.1 GPIB listeners via NDAC handshake probing (`0x20000` + `0x20001` selector 3)
    /// without issuing `*IDN?` or altering instrument measurement state.
    pub fn discover_listeners_ndac(
        &mut self,
        candidate_pads: &[u8],
        controller_pad: Option<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        const UNL: u8 = 0x3F;
        const MLA_BASE: u8 = 0x20;

        for &pad in candidate_pads {
            validate_gpib_address(pad, None)?;
        }
        if let Some(cpad) = controller_pad {
            validate_gpib_address(cpad, None)?;
        }

        let detected_ctrl_pad = match controller_pad {
            Some(p) => Some(p),
            None => match self.bus_status(Vxi11BusStatusSelector::BusAddress, timeout) {
                Ok(addr) if (0..=30).contains(&addr) => Some(addr as u8),
                _ => None,
            },
        };

        self.set_atn(true, timeout)?;
        let mut listeners = Vec::new();
        for &pad in candidate_pads {
            if detected_ctrl_pad == Some(pad) {
                continue;
            }
            let cmd = [UNL, MLA_BASE + pad];
            self.send_command(&cmd, timeout)?;
            let ndac = self.bus_status(Vxi11BusStatusSelector::Ndac, timeout)?;
            if ndac != 0 {
                listeners.push(pad);
            }
        }
        let _ = self.send_command(&[UNL], timeout);
        let _ = self.set_atn(false, timeout);
        Ok(listeners)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::AtomicU32;
    use std::thread;

    fn make_rpc_reply(xid: u32, payload: &[u8]) -> Vec<u8> {
        make_rpc_reply_with_verifier(xid, 0, &[], 0, payload)
    }

    fn make_rpc_reply_with_verifier(
        xid: u32,
        verf_flavor: u32,
        verf_body: &[u8],
        accept_stat: u32,
        payload: &[u8],
    ) -> Vec<u8> {
        let mut reply = Vec::new();
        reply.extend_from_slice(&xid.to_be_bytes());
        reply.extend_from_slice(&1u32.to_be_bytes()); // REPLY
        reply.extend_from_slice(&0u32.to_be_bytes()); // MSG_ACCEPTED
        reply.extend_from_slice(&verf_flavor.to_be_bytes());
        reply.extend_from_slice(&xdr_string(verf_body));
        reply.extend_from_slice(&accept_stat.to_be_bytes());
        reply.extend_from_slice(payload);

        let header = 0x8000_0000u32 | (reply.len() as u32);
        let mut frame = Vec::new();
        frame.extend_from_slice(&header.to_be_bytes());
        frame.extend_from_slice(&reply);
        frame
    }

    fn make_fragmented_rpc_reply(
        xid: u32,
        verf_body: &[u8],
        payload: &[u8],
        frag_size: usize,
    ) -> Vec<u8> {
        let mut full = Vec::new();
        full.extend_from_slice(&xid.to_be_bytes());
        full.extend_from_slice(&1u32.to_be_bytes());
        full.extend_from_slice(&0u32.to_be_bytes());
        full.extend_from_slice(&1u32.to_be_bytes()); // AUTH_UNIX flavor
        full.extend_from_slice(&xdr_string(verf_body));
        full.extend_from_slice(&0u32.to_be_bytes()); // SUCCESS
        full.extend_from_slice(payload);

        let mut out = Vec::new();
        let step = frag_size.max(1);
        let mut off = 0;
        while off < full.len() {
            let end = (off + step).min(full.len());
            let is_last = end == full.len();
            let header = (if is_last { 0x8000_0000u32 } else { 0u32 }) | ((end - off) as u32);
            out.extend_from_slice(&header.to_be_bytes());
            out.extend_from_slice(&full[off..end]);
            off = end;
        }
        out
    }

    #[test]
    fn test_vxi11() {
        let pmap_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pmap_port = pmap_listener.local_addr().unwrap().port();

        let core_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let core_port = core_listener.local_addr().unwrap().port();

        thread::spawn(move || {
            let (mut stream, _) = pmap_listener.accept().unwrap();
            let mut len_buf = [0u8; 4];
            stream.read_exact(&mut len_buf).unwrap();
            let frag_len = u32::from_be_bytes(len_buf) & 0x7FFFFFFF;
            let mut frag = vec![0u8; frag_len as usize];
            stream.read_exact(&mut frag).unwrap();

            let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
            let mut payload = Vec::new();
            payload.extend_from_slice(&(core_port as u32).to_be_bytes());
            let reply = make_rpc_reply(xid, &payload);
            stream.write_all(&reply).unwrap();
        });

        let clear_count = std::sync::Arc::new(AtomicU32::new(0));
        let clear_count_srv = clear_count.clone();

        thread::spawn(move || {
            let (mut stream, _) = core_listener.accept().unwrap();
            let mut destroyed = false;
            let mut read_count = 0u32;

            while !destroyed {
                let mut len_buf = [0u8; 4];
                if stream.read_exact(&mut len_buf).is_err() {
                    break;
                }
                let frag_len = u32::from_be_bytes(len_buf) & 0x7FFFFFFF;
                let mut frag = vec![0u8; frag_len as usize];
                stream.read_exact(&mut frag).unwrap();

                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());

                let reply_payload = match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes()); // error
                        p.extend_from_slice(&42u32.to_be_bytes()); // lid
                        p.extend_from_slice(&0u32.to_be_bytes()); // abort_port
                        p.extend_from_slice(&1024u32.to_be_bytes()); // max_recv_size
                        p
                    }
                    DEVICE_WRITE => {
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes()); // error
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes()); // actual size
                        p
                    }
                    DEVICE_READ => {
                        read_count += 1;
                        let mut p = Vec::new();
                        if read_count == 1 {
                            p.extend_from_slice(&0u32.to_be_bytes()); // error
                            p.extend_from_slice(&0u32.to_be_bytes()); // reason
                            p.extend_from_slice(&xdr_string(b"CAL_"));
                        } else if read_count == 2 {
                            p.extend_from_slice(&0u32.to_be_bytes()); // error
                            p.extend_from_slice(&4u32.to_be_bytes()); // reason (EOI)
                            p.extend_from_slice(&xdr_string(b"CLST?"));
                        } else if read_count == 3 {
                            // simulate timeout
                            p.extend_from_slice(&15u32.to_be_bytes()); // error timeout
                            p.extend_from_slice(&0u32.to_be_bytes()); // reason
                            p.extend_from_slice(&xdr_string(b""));
                        } else {
                            // recovered read after explicit DEVICE_CLEAR
                            p.extend_from_slice(&0u32.to_be_bytes()); // error
                            p.extend_from_slice(&4u32.to_be_bytes()); // reason (EOI)
                            p.extend_from_slice(&xdr_string(b"FLUKE,5720A,0000100,1.4\n"));
                        }
                        p
                    }
                    DEVICE_READSTB => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes()); // error
                        p.extend_from_slice(&8u32.to_be_bytes()); // stb
                        p
                    }
                    DEVICE_CLEAR => {
                        clear_count_srv.fetch_add(1, Ordering::SeqCst);
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes()); // error
                        p
                    }
                    DESTROY_LINK => {
                        destroyed = true;
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes()); // error
                        p
                    }
                    _ => vec![],
                };

                let reply = make_rpc_reply(xid, &reply_payload);
                stream.write_all(&reply).unwrap();
            }
        });

        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let mut session =
            Vxi11Session::connect_with_portmapper_port("127.0.0.1", "gpib0", 9, pmap_port, monitor)
                .unwrap();

        // Output blocked by gate
        let res = session.write("OUT 10V", Duration::from_millis(100));
        assert!(matches!(res, Err(TransportError::GateRefused { .. })));

        // Write allowed
        session.write("*IDN?", Duration::from_millis(100)).unwrap();

        // Multi-chunk device_read preserving EOI
        let res = session.read_to_eoi(Duration::from_millis(100)).unwrap();
        assert_eq!(res, "CAL_CLST?");

        // STB
        let stb = session.read_stb().unwrap();
        assert_eq!(stb, 8);

        // Timeout (`error == 15`) must NOT silently send hidden DEVICE_CLEAR; caller clears explicitly.
        while rx.try_recv().is_ok() {}
        let res = session.read_to_eoi(Duration::from_millis(100));
        assert!(matches!(res, Err(TransportError::Timeout(_))));
        assert_eq!(
            clear_count.load(Ordering::SeqCst),
            0,
            "VXI-11 timeout must not send hidden automatic DEVICE_CLEAR"
        );
        assert!(session.is_desync_suspected());

        // Subsequent non-clear reads fail with DesyncSuspected until explicit clear().
        assert!(matches!(
            session.read_to_eoi(Duration::from_millis(100)),
            Err(TransportError::DesyncSuspected)
        ));

        session.clear().unwrap();
        assert_eq!(clear_count.load(Ordering::SeqCst), 1);
        assert!(!session.is_desync_suspected());

        let mut dirs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            dirs.push(ev.direction);
        }
        assert_eq!(dirs, vec![BusDirection::Error, BusDirection::Clear]);

        let recovered = session.query("*IDN?", Duration::from_millis(100)).unwrap();
        assert_eq!(recovered, "FLUKE,5720A,0000100,1.4");
    }

    #[test]
    fn vxi11_u32_max_timeout_conversion_and_abort_plus_clear_recovery() {
        let max_u32_dur = Duration::from_millis(u32::MAX as u64);
        assert_eq!(duration_to_wire_ms(max_u32_dur), u32::MAX);
        assert_eq!(
            duration_to_wire_ms(Duration::from_secs(5_000_000)),
            u32::MAX
        );
        assert_eq!(
            rpc_socket_timeout(max_u32_dur),
            Duration::from_millis(u32::MAX as u64 + 1500)
        );
        assert_eq!(
            rpc_socket_timeout(Duration::from_millis(100)),
            Duration::from_millis(350)
        );
        assert_eq!(
            rpc_socket_timeout(Duration::from_millis(400)),
            Duration::from_millis(800)
        );
        assert_eq!(
            rpc_socket_timeout(Duration::from_millis(900)),
            Duration::from_millis(1800)
        );
        assert_eq!(
            rpc_socket_timeout(Duration::from_secs(5)),
            Duration::from_millis(6500)
        );
        assert_eq!(rpc_socket_timeout(Duration::MAX), Duration::MAX);

        let abort_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let abort_port = abort_listener.local_addr().unwrap().port();
        let abort_count = std::sync::Arc::new(AtomicU32::new(0));
        let abort_count_srv = abort_count.clone();

        thread::spawn(move || {
            if let Ok((mut stream, _)) = abort_listener.accept() {
                let mut len_buf = [0u8; 4];
                if stream.read_exact(&mut len_buf).is_ok() {
                    let frag_len = u32::from_be_bytes(len_buf) & 0x7FFFFFFF;
                    let mut frag = vec![0u8; frag_len as usize];
                    if stream.read_exact(&mut frag).is_ok() {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let prog = u32::from_be_bytes(frag[12..16].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        if prog == ABORT_PROG && proc == DEVICE_ABORT && lid == 77 {
                            abort_count_srv.fetch_add(1, Ordering::SeqCst);
                        }
                        let reply = make_rpc_reply(xid, &0u32.to_be_bytes());
                        let _ = stream.write_all(&reply);
                    }
                }
            }
        });

        let core_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let core_port = core_listener.local_addr().unwrap().port();
        let clear_count = std::sync::Arc::new(AtomicU32::new(0));
        let clear_count_srv = clear_count.clone();
        let seen_write_tmo = std::sync::Arc::new(AtomicU32::new(0));
        let seen_write_tmo_srv = seen_write_tmo.clone();

        thread::spawn(move || {
            let (mut stream, _) = core_listener.accept().unwrap();
            let mut destroyed = false;
            let mut read_step = 0u32;

            while !destroyed {
                let mut len_buf = [0u8; 4];
                if stream.read_exact(&mut len_buf).is_err() {
                    break;
                }
                let frag_len = u32::from_be_bytes(len_buf) & 0x7FFFFFFF;
                let mut frag = vec![0u8; frag_len as usize];
                stream.read_exact(&mut frag).unwrap();

                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());

                let reply_payload = match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&77u32.to_be_bytes()); // lid
                        p.extend_from_slice(&(abort_port as u32).to_be_bytes()); // abort_port
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        p
                    }
                    DEVICE_WRITE => {
                        let io_tmo = u32::from_be_bytes(frag[44..48].try_into().unwrap());
                        seen_write_tmo_srv.store(io_tmo, Ordering::SeqCst);
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        p
                    }
                    DEVICE_READ => {
                        read_step += 1;
                        let mut p = Vec::new();
                        if read_step == 1 {
                            p.extend_from_slice(&15u32.to_be_bytes()); // VXI-11 I/O timeout
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&xdr_string(b""));
                        } else {
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&4u32.to_be_bytes());
                            p.extend_from_slice(&xdr_string(b"FLUKE,5790A,0000200,1.7,1.2\n"));
                        }
                        p
                    }
                    DEVICE_CLEAR => {
                        clear_count_srv.fetch_add(1, Ordering::SeqCst);
                        0u32.to_be_bytes().to_vec()
                    }
                    DESTROY_LINK => {
                        destroyed = true;
                        0u32.to_be_bytes().to_vec()
                    }
                    _ => vec![],
                };
                let reply = make_rpc_reply(xid, &reply_payload);
                stream.write_all(&reply).unwrap();
            }
        });

        let monitor = BusMonitor::new();
        let host_port = format!("127.0.0.1:{core_port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "fluke5790a",
            &host_port,
            "gpib0",
            6,
            Duration::from_secs(2),
            monitor,
        )
        .unwrap();
        assert_eq!(
            sess.abort_capability(),
            Vxi11AbortCapability::StandardDefined { abort_port }
        );

        sess.write("*IDN?", max_u32_dur).unwrap();
        assert_eq!(seen_write_tmo.load(Ordering::SeqCst), u32::MAX);

        // First read times out -> no hidden DEVICE_CLEAR -> explicit clear() aborts + clears -> next query succeeds
        assert!(matches!(
            sess.read_to_eoi(Duration::from_millis(100)),
            Err(TransportError::Timeout(_))
        ));
        assert_eq!(abort_count.load(Ordering::SeqCst), 0);
        assert_eq!(clear_count.load(Ordering::SeqCst), 0);
        assert!(sess.is_desync_suspected());

        sess.clear().unwrap();
        assert_eq!(abort_count.load(Ordering::SeqCst), 1);
        assert_eq!(clear_count.load(Ordering::SeqCst), 1);
        assert!(!sess.is_desync_suspected());

        let idn = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(idn, "FLUKE,5790A,0000200,1.7,1.2");
    }

    #[test]
    fn vxi11_blackhole_gateway_times_out_and_drops_without_hanging() {
        let blackhole = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = blackhole.local_addr().unwrap().port();
        let _holder = thread::spawn(move || {
            if let Ok((_sock, _)) = blackhole.accept() {
                thread::sleep(Duration::from_secs(5));
            }
        });

        let start = Instant::now();
        let monitor = BusMonitor::new();
        let host_port = format!("127.0.0.1:{port}");
        let res = Vxi11Session::new_for_target_with_timeout(
            "3458A_test",
            &host_port,
            "gpib0",
            11,
            Duration::from_millis(400),
            monitor,
        );
        assert!(matches!(res, Err(TransportError::Timeout(_))));
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "VXI-11 socket read timeout must abort promptly without hanging"
        );
    }

    #[test]
    fn vxi11_direct_lxi_create_link_uses_raw_device_name_vs_gateway_gpib_pair() {
        fn spawn_create_link_capture_server(
        ) -> (u16, std::sync::Arc<parking_lot::Mutex<Vec<String>>>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let captured = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
            let captured_srv = captured.clone();

            thread::spawn(move || {
                while let Ok((mut stream, _)) = listener.accept() {
                    let captured_conn = captured_srv.clone();
                    thread::spawn(move || loop {
                        let mut len_buf = [0u8; 4];
                        if stream.read_exact(&mut len_buf).is_err() {
                            break;
                        }
                        let frag_len = u32::from_be_bytes(len_buf) & 0x7FFF_FFFF;
                        let mut frag = vec![0u8; frag_len as usize];
                        if stream.read_exact(&mut frag).is_err() {
                            break;
                        }
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        match proc {
                            CREATE_LINK => {
                                let (dev_bytes, _) = read_xdr_string(&frag, 52).unwrap();
                                captured_conn
                                    .lock()
                                    .push(String::from_utf8_lossy(dev_bytes).into_owned());
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&99u32.to_be_bytes());
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&1024u32.to_be_bytes());
                                let reply = make_rpc_reply(xid, &p);
                                let _ = stream.write_all(&reply);
                            }
                            DESTROY_LINK => {
                                let reply = make_rpc_reply(xid, &0u32.to_be_bytes());
                                let _ = stream.write_all(&reply);
                                break;
                            }
                            _ => {
                                let reply = make_rpc_reply(xid, &0u32.to_be_bytes());
                                let _ = stream.write_all(&reply);
                            }
                        }
                    });
                }
            });

            (port, captured)
        }

        let (port, captured) = spawn_create_link_capture_server();
        let host_port = format!("127.0.0.1:{port}");
        let monitor = BusMonitor::new();

        let s_default = Vxi11Session::new_direct_lxi_with_timeout(
            "34465A_inst0",
            &host_port,
            "",
            Duration::from_secs(2),
            monitor.clone(),
        )
        .unwrap();
        assert_eq!(
            s_default.endpoint(),
            &EndpointConfig::LxiVxi11 {
                host: "127.0.0.1".to_string(),
                device: "inst0".to_string(),
            }
        );
        drop(s_default);

        let s_custom = Vxi11Session::new_direct_lxi_with_timeout(
            "custom_lxi",
            &host_port,
            "inst2",
            Duration::from_secs(2),
            monitor.clone(),
        )
        .unwrap();
        assert_eq!(
            s_custom.endpoint(),
            &EndpointConfig::LxiVxi11 {
                host: "127.0.0.1".to_string(),
                device: "inst2".to_string(),
            }
        );
        drop(s_custom);

        let s_gw = Vxi11Session::new_for_target_with_timeout(
            "3458A_gw",
            &host_port,
            "gpib0",
            22,
            Duration::from_secs(2),
            monitor,
        )
        .unwrap();
        assert_eq!(
            s_gw.endpoint(),
            &EndpointConfig::Vxi11Lan {
                host: "127.0.0.1".to_string(),
                interface: "gpib0".to_string(),
                pad: 22,
                sad: None,
            }
        );
        drop(s_gw);

        assert_eq!(
            captured.lock().clone(),
            vec![
                "inst0".to_string(),
                "inst2".to_string(),
                "gpib0,22".to_string(),
            ]
        );
    }

    #[test]
    fn vxi11_honours_max_recv_size_below_1024_bytes() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let chunk_sizes = std::sync::Arc::new(parking_lot::Mutex::new(Vec::<usize>::new()));
        let chunk_sizes_srv = chunk_sizes.clone();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            loop {
                let mut len_buf = [0u8; 4];
                if stream.read_exact(&mut len_buf).is_err() {
                    break;
                }
                let frag_len = u32::from_be_bytes(len_buf) & 0x7FFF_FFFF;
                let mut frag = vec![0u8; frag_len as usize];
                if stream.read_exact(&mut frag).is_err() {
                    break;
                }
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                let reply_payload = match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&42u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&256u32.to_be_bytes()); // advertise maxRecvSize = 256
                        p
                    }
                    DEVICE_WRITE => {
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        chunk_sizes_srv.lock().push(data.len());
                        let err_code = if data.len() > 256 { 5i32 } else { 0i32 };
                        let mut p = Vec::new();
                        p.extend_from_slice(&err_code.to_be_bytes());
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        p
                    }
                    DESTROY_LINK => {
                        let reply = make_rpc_reply(xid, &0u32.to_be_bytes());
                        let _ = stream.write_all(&reply);
                        break;
                    }
                    _ => 0u32.to_be_bytes().to_vec(),
                };
                let reply = make_rpc_reply(xid, &reply_payload);
                stream.write_all(&reply).unwrap();
            }
        });

        let monitor = BusMonitor::new();
        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "small_recv",
            &host_port,
            "gpib0",
            9,
            Duration::from_secs(2),
            monitor,
        )
        .unwrap();
        assert_eq!(sess.max_recv_size(), 256);
        assert!(sess.max_recv_size_nonconforming());
        assert!(sess.max_recv_size_warning().is_some());

        let cmd = format!("{} ", vec!["*IDN?"; 100].join(";"));
        assert_eq!(cmd.len() + 1, 601);
        sess.write(&cmd, Duration::from_secs(1)).unwrap();
        assert_eq!(chunk_sizes.lock().clone(), vec![256, 256, 89]);
    }

    #[test]
    fn vxi11_silent_server_timeout_honours_caller_bound_and_disconnect_emits_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut len_buf = [0u8; 4];
                if stream.read_exact(&mut len_buf).is_ok() {
                    let frag_len = u32::from_be_bytes(len_buf) & 0x7FFFFFFF;
                    let mut frag = vec![0u8; frag_len as usize];
                    if stream.read_exact(&mut frag).is_ok() {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&55u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = stream.write_all(&make_rpc_reply(xid, &p));
                        thread::sleep(Duration::from_secs(3));
                    }
                }
            }
        });

        let monitor = BusMonitor::new();
        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "silent_srv",
            &host_port,
            "gpib0",
            9,
            Duration::from_secs(2),
            monitor,
        )
        .unwrap();

        let t0 = Instant::now();
        let res = sess.read_to_eoi(Duration::from_millis(400));
        let elapsed = t0.elapsed();
        assert!(matches!(res, Err(TransportError::Timeout(_))));
        assert!(
            elapsed < Duration::from_millis(1200),
            "400 ms VXI-11 timeout took {elapsed:?}, expected well under 1.2 s"
        );

        let disc_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let disc_port = disc_listener.local_addr().unwrap().port();
        thread::spawn(move || {
            if let Ok((mut stream, _)) = disc_listener.accept() {
                for step in 0..3 {
                    let mut len_buf = [0u8; 4];
                    if stream.read_exact(&mut len_buf).is_err() {
                        break;
                    }
                    let frag_len = u32::from_be_bytes(len_buf) & 0x7FFF_FFFF;
                    let mut frag = vec![0u8; frag_len as usize];
                    if stream.read_exact(&mut frag).is_err() {
                        break;
                    }
                    let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                    let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                    if step == 0 && proc == CREATE_LINK {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&88u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = stream.write_all(&make_rpc_reply(xid, &p));
                    } else if step == 1 && proc == DEVICE_WRITE {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&6u32.to_be_bytes());
                        let _ = stream.write_all(&make_rpc_reply(xid, &p));
                    } else {
                        drop(stream);
                        break;
                    }
                }
            }
        });

        let disc_mon = BusMonitor::new();
        let rx = disc_mon.subscribe();
        let disc_host = format!("127.0.0.1:{disc_port}");
        let mut disc_sess = Vxi11Session::new_for_target_with_timeout(
            "disc_srv",
            &disc_host,
            "gpib0",
            9,
            Duration::from_secs(2),
            disc_mon,
        )
        .unwrap();
        let err = disc_sess.query("TEMP?", Duration::from_secs(1));
        assert!(err.is_err());
        let mut dirs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            dirs.push(ev.direction);
        }
        assert!(
            dirs.contains(&BusDirection::Error),
            "expected BusDirection::Error in VXI-11 bus log on disconnect, got {dirs:?}"
        );
    }

    #[test]
    fn vxi11_dynamic_rpc_verifier_padding_and_fragmented_records() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(2)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                let wire = match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&12u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        // Non-empty 5-byte verifier (3 bytes XDR padding!) + fragmented into 7-byte records
                        make_fragmented_rpc_reply(xid, b"VERF5", &p, 7)
                    }
                    DEVICE_WRITE => {
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        // Non-empty 3-byte verifier (1 byte XDR padding)
                        make_rpc_reply_with_verifier(xid, 2, b"ABC", 0, &p)
                    }
                    DEVICE_READ => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&4u32.to_be_bytes());
                        p.extend_from_slice(&xdr_string(b"OK_FRAG\n"));
                        make_fragmented_rpc_reply(xid, b"1234567", &p, 5)
                    }
                    DESTROY_LINK => {
                        let r = make_rpc_reply(xid, &0u32.to_be_bytes());
                        let _ = stream.write_all(&r);
                        break;
                    }
                    _ => make_rpc_reply(xid, &0u32.to_be_bytes()),
                };
                let _ = stream.write_all(&wire);
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "frag_verf",
            &host_port,
            "gpib0",
            5,
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();
        let reply = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(reply, "OK_FRAG");

        // Verify truncated verifier is cleanly rejected rather than panicking or mis-slicing.
        let mut bad = Vec::new();
        bad.extend_from_slice(&1u32.to_be_bytes());
        bad.extend_from_slice(&1u32.to_be_bytes());
        bad.extend_from_slice(&0u32.to_be_bytes());
        bad.extend_from_slice(&1u32.to_be_bytes());
        bad.extend_from_slice(&12u32.to_be_bytes());
        bad.extend_from_slice(&[0u8; 8]);
        assert!(parse_rpc_reply(&bad, 1).is_err());
    }

    #[test]
    fn vxi11_partial_write_byte_counts_and_stall_detection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let writes_seen = Arc::new(Mutex::new(Vec::<Vec<u8>>::new()));
        let writes_srv = writes_seen.clone();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut step = 0u32;
            while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(2)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                let p = match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&21u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        p
                    }
                    DEVICE_WRITE => {
                        step += 1;
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        writes_srv.lock().push(data.to_vec());
                        match step {
                            // Accept only first 4 bytes of "CAL_CLST?\n"
                            1 => {
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&4u32.to_be_bytes());
                                p
                            }
                            // Accept remaining 6 bytes ("CLST?\n")
                            2 => {
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                                p
                            }
                            // Next write: accept 2 bytes, then stall (0 bytes)
                            3 => {
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&2u32.to_be_bytes());
                                p
                            }
                            _ => {
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p
                            }
                        }
                    }
                    DEVICE_CLEAR => 0u32.to_be_bytes().to_vec(),
                    DESTROY_LINK => {
                        let _ = stream.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        break;
                    }
                    _ => 0u32.to_be_bytes().to_vec(),
                };
                let _ = stream.write_all(&make_rpc_reply(xid, &p));
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "partial_w",
            &host_port,
            "gpib0",
            9,
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        sess.write("*IDN?;*OPC?", Duration::from_secs(1)).unwrap();
        assert_eq!(
            writes_seen.lock().clone(),
            vec![b"*IDN?;*OPC?\n".to_vec(), b"?;*OPC?\n".to_vec()]
        );

        let err = sess.write("*IDN?", Duration::from_secs(1)).unwrap_err();
        assert!(matches!(err, TransportError::Io(_)));
        let progress = sess.last_partial_write().unwrap();
        assert_eq!(progress.bytes_written, 2);
        assert_eq!(progress.total_bytes, 6);
        assert!(progress.stalled);
        assert!(sess.is_desync_suspected());
    }

    #[test]
    fn vxi11_partial_read_preservation_and_binary_safe_without_3458_heuristic() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_flags = Arc::new(Mutex::new(Vec::<(u32, u32)>::new()));
        let seen_flags_srv = seen_flags.clone();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut step = 0u32;
            while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(2)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                let p = match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&31u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        p
                    }
                    DEVICE_READ => {
                        step += 1;
                        let flags = u32::from_be_bytes(frag[56..60].try_into().unwrap());
                        let term = u32::from_be_bytes(frag[60..64].try_into().unwrap());
                        seen_flags_srv.lock().push((flags, term));
                        let mut p = Vec::new();
                        match step {
                            // First chunk with reason == 0 (contains embedded 0x0A binary byte)
                            1 => {
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(b"\x01\x0a\x02"));
                            }
                            // Second chunk with EOI completes binary read
                            2 => {
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&4u32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(b"\x03\x04"));
                            }
                            // Next read: chunk 1 succeeds, chunk 2 returns error 15 with partial bytes!
                            3 => {
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(b"PART1_"));
                            }
                            _ => {
                                p.extend_from_slice(&15u32.to_be_bytes());
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(b"PART2"));
                            }
                        }
                        p
                    }
                    DEVICE_CLEAR => 0u32.to_be_bytes().to_vec(),
                    DESTROY_LINK => {
                        let _ = stream.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        break;
                    }
                    _ => 0u32.to_be_bytes().to_vec(),
                };
                let _ = stream.write_all(&make_rpc_reply(xid, &p));
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        // Deliberately name target "HP3458A" to prove NO implicit "3458" TERMCHRSET heuristic runs!
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "HP3458A",
            &host_port,
            "gpib0",
            22,
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        let bin = sess.read_bytes_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(bin, b"\x01\x0a\x02\x03\x04");
        assert_eq!(seen_flags.lock()[0], (0, 0));

        // Explicit LF termination option enables TERMCHRSET (0x80, '\n').
        sess.set_io_options(Vxi11IoOptions::with_lf_termination());
        let err = sess.read_bytes_to_eoi(Duration::from_secs(1)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert_eq!(seen_flags.lock()[2], (0x80, u32::from(b'\n')));
        let partial = sess.take_last_partial_read().unwrap();
        assert_eq!(partial.data, b"PART1_PART2");
        assert_eq!(partial.error_code, Some(Vxi11ErrorCode::IoTimeout));
        assert!(partial.timed_out);
    }

    #[test]
    fn vxi11_max_recv_size_boundary_rejects_zero_and_strict_below_1024() {
        assert!(
            validate_max_recv_size(0, Vxi11MaxRecvPolicy::RespectAdvertisedWithWarning).is_err()
        );
        assert!(validate_max_recv_size(0, Vxi11MaxRecvPolicy::StrictMin1024).is_err());

        let (sz, warn) =
            validate_max_recv_size(512, Vxi11MaxRecvPolicy::RespectAdvertisedWithWarning).unwrap();
        assert_eq!(sz, 512);
        assert!(warn.is_some());
        assert!(validate_max_recv_size(512, Vxi11MaxRecvPolicy::StrictMin1024).is_err());

        let (sz_ok, warn_ok) =
            validate_max_recv_size(1024, Vxi11MaxRecvPolicy::StrictMin1024).unwrap();
        assert_eq!(sz_ok, 1024);
        assert!(warn_ok.is_none());
    }

    #[test]
    fn vxi11_connection_pool_multiplexes_enforces_bound_and_invalidates_stale_generations() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted_conns = Arc::new(AtomicU32::new(0));
        let accepted_srv = accepted_conns.clone();
        let next_lid = Arc::new(AtomicU32::new(100));
        let next_lid_srv = next_lid.clone();

        thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let conn_idx = accepted_srv.fetch_add(1, Ordering::SeqCst) + 1;
                let lid_gen = next_lid_srv.clone();
                thread::spawn(move || {
                    while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        match proc {
                            CREATE_LINK => {
                                let lid = lid_gen.fetch_add(1, Ordering::SeqCst);
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&lid.to_be_bytes());
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&1024u32.to_be_bytes());
                                let _ = stream.write_all(&make_rpc_reply(xid, &p));
                            }
                            DEVICE_WRITE => {
                                let (data, _) = read_xdr_string(&frag, 56).unwrap();
                                // Force a TCP framing drop on the first connection when writing "*OPC?"
                                if conn_idx == 1 && data.starts_with(b"*OPC?") {
                                    drop(stream);
                                    break;
                                }
                                let mut p = Vec::new();
                                p.extend_from_slice(&0u32.to_be_bytes());
                                p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                                let _ = stream.write_all(&make_rpc_reply(xid, &p));
                            }
                            DEVICE_CLEAR | DESTROY_LINK => {
                                let _ = stream.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                            }
                            _ => {
                                let _ = stream.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                            }
                        }
                    }
                });
            }
        });

        // Pool capacity bounds strictly < 16.
        assert!(Vxi11ConnectionPool::with_max_connections_per_host(0).is_err());
        assert!(Vxi11ConnectionPool::with_max_connections_per_host(16).is_err());
        let pool = Vxi11ConnectionPool::with_max_connections_per_host(3).unwrap();
        let host_port = format!("127.0.0.1:{port}");
        let monitor = BusMonitor::new();

        // Two instrument sessions share ONE TCP stream (multiplexed).
        let mut s1 = pool
            .open_gateway_session(
                "inst1",
                &host_port,
                "gpib0",
                4,
                None,
                Duration::from_secs(2),
                monitor.clone(),
            )
            .unwrap();
        let mut s2 = pool
            .open_gateway_session(
                "inst2",
                &host_port,
                "gpib0",
                22,
                None,
                Duration::from_secs(2),
                monitor.clone(),
            )
            .unwrap();

        assert_eq!(pool.active_connection_count("127.0.0.1", port), 1);
        assert_eq!(s1.connection_generation(), 1);
        assert_eq!(s2.connection_generation(), 1);
        assert_ne!(s1.lid(), s2.lid());
        let old_lid_s1 = s1.lid();
        let old_lid_s2 = s2.lid();

        // Trigger I/O failure on s1 -> closes & invalidates generation 1, making s2 stale too!
        assert!(s1.write("*OPC?", Duration::from_millis(500)).is_err());
        assert!(s1.is_link_stale());
        assert!(s2.is_link_stale());
        assert_eq!(pool.active_connection_count("127.0.0.1", port), 0);
        assert!(matches!(
            s2.write("*IDN?", Duration::from_millis(500)),
            Err(TransportError::DesyncSuspected)
        ));

        // Explicit clear() reconnects on generation 2 with brand-new link IDs.
        s1.clear().unwrap();
        s2.clear().unwrap();
        assert_eq!(s1.connection_generation(), 2);
        assert_eq!(s2.connection_generation(), 2);
        assert_ne!(s1.lid(), old_lid_s1);
        assert_ne!(s2.lid(), old_lid_s2);
        assert_eq!(pool.active_connection_count("127.0.0.1", port), 1);

        // Dedicated connections enforce max_connections_per_host (3) cleanly.
        let _d1 = pool
            .open_dedicated_gateway_session(
                "ded1",
                &host_port,
                "gpib0",
                5,
                None,
                Duration::from_secs(2),
                monitor.clone(),
            )
            .unwrap();
        let _d2 = pool
            .open_dedicated_gateway_session(
                "ded2",
                &host_port,
                "gpib0",
                6,
                None,
                Duration::from_secs(2),
                monitor.clone(),
            )
            .unwrap();
        assert_eq!(pool.active_connection_count("127.0.0.1", port), 3);
        let over_limit = pool.open_dedicated_gateway_session(
            "ded3",
            &host_port,
            "gpib0",
            7,
            None,
            Duration::from_secs(2),
            monitor,
        );
        assert!(over_limit.is_err());
    }

    #[test]
    fn vxi11_sad_address_validation_error_codes_and_timeouts() {
        assert_eq!(
            format_vxi11_device_name("gpib0", 22, None).unwrap(),
            "gpib0,22"
        );
        assert_eq!(
            format_vxi11_device_name("gpib0", 22, Some(0)).unwrap(),
            "gpib0,22,0"
        );
        assert_eq!(
            format_vxi11_device_name("gpib0", 22, Some(96)).unwrap(),
            "gpib0,22,0"
        );
        assert_eq!(
            format_vxi11_device_name("gpib0", 30, Some(126)).unwrap(),
            "gpib0,30,30"
        );
        assert!(validate_gpib_address(31, None).is_err());
        assert!(validate_gpib_address(22, Some(31)).is_err());
        assert!(validate_gpib_address(22, Some(95)).is_err());
        assert!(validate_gpib_address(22, Some(127)).is_err());

        assert!(check_gpib_target_vs_controller(0, None, 0, None).is_some());
        assert!(check_gpib_target_vs_controller(22, None, 0, None).is_none());

        let expected_codes = [
            (0, Vxi11ErrorCode::NoError),
            (1, Vxi11ErrorCode::SyntaxError),
            (3, Vxi11ErrorCode::DeviceNotAccessible),
            (4, Vxi11ErrorCode::InvalidLinkIdentifier),
            (5, Vxi11ErrorCode::ParameterError),
            (6, Vxi11ErrorCode::ChannelNotEstablished),
            (8, Vxi11ErrorCode::OperationNotSupported),
            (9, Vxi11ErrorCode::OutOfResources),
            (11, Vxi11ErrorCode::DeviceLockedByAnotherLink),
            (12, Vxi11ErrorCode::NoLockHeldByThisLink),
            (15, Vxi11ErrorCode::IoTimeout),
            (17, Vxi11ErrorCode::IoError),
            (21, Vxi11ErrorCode::InvalidAddress),
            (23, Vxi11ErrorCode::Abort),
            (29, Vxi11ErrorCode::ChannelAlreadyEstablished),
            (999, Vxi11ErrorCode::Unknown(999)),
        ];
        for (raw, variant) in expected_codes {
            assert_eq!(Vxi11ErrorCode::from_i32(raw), variant);
            assert_eq!(variant.as_i32(), raw);
        }

        let t0 = compute_vxi11_timeout(Duration::ZERO, Duration::ZERO, None);
        assert_eq!(t0.wire_io_ms, 0);
        assert_eq!(t0.effective_gateway_ms, 1);
        assert!(!t0.zero_io_substituted);

        let t_sub = compute_vxi11_timeout(Duration::ZERO, Duration::from_millis(250), Some(100));
        assert_eq!(t_sub.wire_io_ms, 100);
        assert_eq!(t_sub.effective_gateway_ms, 250);
        assert!(t_sub.zero_io_substituted);
    }

    #[test]
    fn vxi11_standard_procedures_null_trigger_remote_lock_unlock_and_srq() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_procs = Arc::new(Mutex::new(Vec::<u32>::new()));
        let seen_procs_srv = seen_procs.clone();
        let seen_handle = Arc::new(Mutex::new(Vec::<u8>::new()));
        let seen_handle_srv = seen_handle.clone();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut intr_addr: Option<SocketAddr> = None;
            while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                seen_procs_srv.lock().push(proc);
                let reply = match proc {
                    PROC_NULL => make_rpc_reply(xid, &[]),
                    CREATE_LINK => {
                        let (dev, _) = read_xdr_string(&frag, 52).unwrap();
                        assert_eq!(dev, b"gpib0,14,3");
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&50u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        make_rpc_reply(xid, &p)
                    }
                    DEVICE_TRIGGER | DEVICE_REMOTE | DEVICE_LOCK | DEVICE_UNLOCK => {
                        make_rpc_reply(xid, &0u32.to_be_bytes())
                    }
                    CREATE_INTR_CHAN => {
                        let host_u32 = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        let host_port = u32::from_be_bytes(frag[44..48].try_into().unwrap()) as u16;
                        let prog = u32::from_be_bytes(frag[48..52].try_into().unwrap());
                        let vers = u32::from_be_bytes(frag[52..56].try_into().unwrap());
                        let fam = u32::from_be_bytes(frag[56..60].try_into().unwrap());
                        assert_eq!(prog, INTR_PROG);
                        assert_eq!(vers, INTR_VERS);
                        assert_eq!(fam, DEVICE_TCP_FAMILY);
                        intr_addr = Some(SocketAddr::new(
                            IpAddr::V4(Ipv4Addr::from(host_u32)),
                            host_port,
                        ));
                        make_rpc_reply(xid, &0u32.to_be_bytes())
                    }
                    DEVICE_ENABLE_SRQ => {
                        let enable = u32::from_be_bytes(frag[44..48].try_into().unwrap()) != 0;
                        let (handle, _) = read_xdr_string(&frag, 48).unwrap();
                        if enable {
                            assert!(!handle.is_empty());
                            *seen_handle_srv.lock() = handle.to_vec();
                            let reply = make_rpc_reply(xid, &0u32.to_be_bytes());
                            let _ = stream.write_all(&reply);

                            // Fire SRQ callback over 0x0607b1 proc 30!
                            let cb_addr = intr_addr.unwrap();
                            let mut cb_stream = TcpStream::connect(cb_addr).unwrap();
                            let cb_args = xdr_string(handle);
                            send_rpc(
                                &mut cb_stream,
                                777,
                                INTR_PROG,
                                INTR_VERS,
                                DEVICE_INTR_SRQ,
                                &cb_args,
                                Duration::from_secs(2),
                            )
                            .unwrap();
                            continue;
                        }
                        make_rpc_reply(xid, &0u32.to_be_bytes())
                    }
                    DESTROY_INTR_CHAN => make_rpc_reply(xid, &0u32.to_be_bytes()),
                    DESTROY_LINK => {
                        let _ = stream.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        break;
                    }
                    _ => make_rpc_reply(xid, &0u32.to_be_bytes()),
                };
                let _ = stream.write_all(&reply);
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_sad_timeout(
            "sad_inst",
            &host_port,
            "gpib0",
            14,
            Some(99), // normalizes to SAD 3
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        sess.ping_null(Duration::from_secs(1)).unwrap();
        sess.trigger(Duration::from_secs(1)).unwrap();
        sess.remote(Duration::from_secs(1)).unwrap();
        sess.lock(true, Duration::from_secs(1)).unwrap();
        sess.unlock().unwrap();

        let _cb_addr = sess.create_intr_chan(Duration::from_secs(2)).unwrap();
        let handle = sess.enable_srq(true).unwrap().unwrap();
        assert_eq!(handle.len(), VXI11_SRQ_HANDLE_LEN);

        let srq = sess.recv_srq_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(srq.handle, handle.to_vec());
        assert_eq!(srq.lid, Some(50));
        assert_eq!(srq.target_name.as_deref(), Some("sad_inst"));

        sess.enable_srq(false).unwrap();
        sess.destroy_intr_chan(Duration::from_secs(1)).unwrap();
        drop(sess);

        let procs = seen_procs.lock().clone();
        for expected in [
            CREATE_LINK,
            PROC_NULL,
            DEVICE_TRIGGER,
            DEVICE_REMOTE,
            DEVICE_LOCK,
            DEVICE_UNLOCK,
            CREATE_INTR_CHAN,
            DEVICE_ENABLE_SRQ,
            DESTROY_INTR_CHAN,
        ] {
            assert!(
                procs.contains(&expected),
                "missing proc {expected} in {procs:?}"
            );
        }
    }

    #[test]
    fn vxi11_2_interface_session_docmd_and_ndac_listener_discovery() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let recorded_docmds = Arc::new(Mutex::new(Vec::<(i32, bool, i32, Vec<u8>)>::new()));
        let recorded_srv = recorded_docmds.clone();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut current_addressed_pad: Option<u8> = None;
            while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                let reply = match proc {
                    CREATE_LINK => {
                        let (dev, _) = read_xdr_string(&frag, 52).unwrap();
                        assert_eq!(dev, b"gpib0");
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&60u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        make_rpc_reply(xid, &p)
                    }
                    DEVICE_DOCMD => {
                        let flags = u32::from_be_bytes(frag[44..48].try_into().unwrap());
                        assert_eq!(flags, 0);
                        let cmd = i32::from_be_bytes(frag[56..60].try_into().unwrap());
                        let net_order = u32::from_be_bytes(frag[60..64].try_into().unwrap()) != 0;
                        let datasize = i32::from_be_bytes(frag[64..68].try_into().unwrap());
                        let (data_in, _) = read_xdr_string(&frag, 68).unwrap();
                        recorded_srv
                            .lock()
                            .push((cmd, net_order, datasize, data_in.to_vec()));

                        let data_out: Vec<u8> = match cmd {
                            VXI11_DOCMD_SEND_COMMAND => {
                                current_addressed_pad = data_in
                                    .iter()
                                    .copied()
                                    .rfind(|&b| (0x20..=0x3E).contains(&b))
                                    .map(|b| b - 0x20);
                                Vec::new()
                            }
                            VXI11_DOCMD_BUS_STATUS => {
                                let sel = u16::from_be_bytes([data_in[0], data_in[1]]);
                                let val: i16 = match sel {
                                    3 => {
                                        if matches!(current_addressed_pad, Some(4 | 22)) {
                                            1
                                        } else {
                                            0
                                        }
                                    }
                                    8 => 0, // controller PAD = 0
                                    1..=7 => 1,
                                    _ => 0,
                                };
                                val.to_be_bytes().to_vec()
                            }
                            _ => Vec::new(),
                        };

                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&xdr_string(&data_out));
                        make_rpc_reply(xid, &p)
                    }
                    DESTROY_LINK => {
                        let _ = stream.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        break;
                    }
                    _ => make_rpc_reply(xid, &0u32.to_be_bytes()),
                };
                let _ = stream.write_all(&reply);
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        // Interface session rejects `,pad` suffix.
        assert!(Vxi11InterfaceSession::connect(
            &host_port,
            "gpib0,22",
            Duration::from_secs(1),
            BusMonitor::new(),
        )
        .is_err());

        let mut iface = Vxi11InterfaceSession::connect(
            &host_port,
            "gpib0",
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        iface.ifc(Duration::from_secs(1)).unwrap();
        iface.set_ren(true, Duration::from_secs(1)).unwrap();
        iface.set_atn(true, Duration::from_secs(1)).unwrap();
        iface
            .send_command(&[0x3F, 0x24], Duration::from_secs(1))
            .unwrap();
        iface.pass_control(5, Duration::from_secs(1)).unwrap();
        iface.set_bus_address(0, Duration::from_secs(1)).unwrap();

        for sel_raw in 1..=8u16 {
            let sel = Vxi11BusStatusSelector::from_u16(sel_raw).unwrap();
            let _ = iface.bus_status(sel, Duration::from_secs(1)).unwrap();
        }
        assert!(Vxi11BusStatusSelector::from_u16(9).is_err());

        let found = iface
            .discover_listeners_ndac(&[0, 4, 16, 22, 23], None, Duration::from_secs(1))
            .unwrap();
        assert_eq!(found, vec![4, 22]);

        let cmds = recorded_docmds.lock();
        assert!(cmds
            .iter()
            .any(|(c, no, ds, d)| *c == VXI11_DOCMD_IFC && *no && *ds == 0 && d.is_empty()));
        assert!(cmds
            .iter()
            .any(|(c, no, ds, d)| *c == VXI11_DOCMD_REN && *no && *ds == 2 && d == &[0, 1]));
        assert!(cmds
            .iter()
            .any(|(c, no, ds, d)| *c == VXI11_DOCMD_ATN && *no && *ds == 2 && d == &[0, 1]));
        assert!(cmds
            .iter()
            .any(|(c, no, ds, d)| *c == VXI11_DOCMD_PASS_CONTROL
                && *no
                && *ds == 4
                && d == &[0, 0, 0, 5]));
        assert!(cmds
            .iter()
            .any(|(c, no, ds, d)| *c == VXI11_DOCMD_BUS_ADDRESS
                && *no
                && *ds == 4
                && d == &[0, 0, 0, 0]));
    }

    #[test]
    fn vxi11_timeout_reconnect_destroys_old_link_and_local_error_8_surfaces() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let created_lids = Arc::new(Mutex::new(Vec::<u32>::new()));
        let destroyed_lids = Arc::new(Mutex::new(Vec::<u32>::new()));
        let created_srv = created_lids.clone();
        let destroyed_srv = destroyed_lids.clone();

        let srv_handle = thread::spawn(move || {
            let mut next_lid = 100u32;
            // Connection 1: create_link(100), device_local -> Error 8, device_write -> drop socket on read timeout.
            if let Ok((mut s1, _)) = listener.accept() {
                let mut reader = std::io::BufReader::new(s1.try_clone().unwrap());
                loop {
                    let mut hdr = [0u8; 4];
                    if reader.read_exact(&mut hdr).is_err() {
                        break;
                    }
                    let len = (u32::from_be_bytes(hdr) & 0x7FFF_FFFF) as usize;
                    let mut frag = vec![0u8; len];
                    if reader.read_exact(&mut frag).is_err() {
                        break;
                    }
                    let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                    let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                    match proc {
                        CREATE_LINK => {
                            let lid = next_lid;
                            next_lid += 1;
                            created_srv.lock().push(lid);
                            let mut p = Vec::new();
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&lid.to_be_bytes());
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&1024u32.to_be_bytes());
                            let _ = s1.write_all(&make_rpc_reply(xid, &p));
                        }
                        DEVICE_LOCAL => {
                            // Return VXI-11 Error 8 (operation not supported).
                            let _ = s1.write_all(&make_rpc_reply(xid, &8u32.to_be_bytes()));
                        }
                        DEVICE_WRITE => {
                            let (data, _) = read_xdr_string(&frag, 56).unwrap();
                            let mut p = Vec::new();
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                            let _ = s1.write_all(&make_rpc_reply(xid, &p));
                        }
                        DEVICE_READ => {
                            // Stay silent past client RPC timeout so the connection breaks.
                            thread::sleep(Duration::from_millis(600));
                            break;
                        }
                        _ => {
                            let _ = s1.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        }
                    }
                }
            }

            // Connection 2: clear() reconnect must destroy old lid (100), create new lid (101), clear, and later destroy 101.
            if let Ok((mut s2, _)) = listener.accept() {
                let mut reader = std::io::BufReader::new(s2.try_clone().unwrap());
                loop {
                    let mut hdr = [0u8; 4];
                    if reader.read_exact(&mut hdr).is_err() {
                        break;
                    }
                    let len = (u32::from_be_bytes(hdr) & 0x7FFF_FFFF) as usize;
                    let mut frag = vec![0u8; len];
                    if reader.read_exact(&mut frag).is_err() {
                        break;
                    }
                    let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                    let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                    match proc {
                        DESTROY_LINK => {
                            let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                            destroyed_srv.lock().push(lid);
                            let _ = s2.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                            if lid == 101 {
                                break;
                            }
                        }
                        CREATE_LINK => {
                            let lid = next_lid;
                            next_lid += 1;
                            created_srv.lock().push(lid);
                            let mut p = Vec::new();
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&lid.to_be_bytes());
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&1024u32.to_be_bytes());
                            let _ = s2.write_all(&make_rpc_reply(xid, &p));
                        }
                        DEVICE_CLEAR => {
                            let _ = s2.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        }
                        _ => {
                            let _ = s2.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        }
                    }
                }
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_direct_lxi_with_timeout(
            "TEST_LXI",
            &host_port,
            "inst0",
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        // Error 8 (operation not supported) from device_local must NOT be treated as success.
        let local_err = sess.go_local().unwrap_err();
        assert!(matches!(
            local_err,
            TransportError::Vxi11 {
                code: Vxi11ErrorCode::OperationNotSupported,
                ..
            }
        ));

        // Force a socket-level timeout on device_read so the link breaks.
        sess.write("*IDN?", Duration::from_millis(200)).unwrap();
        let read_err = sess.read_to_eoi(Duration::from_millis(100)).unwrap_err();
        assert!(matches!(read_err, TransportError::Timeout(_)));
        assert!(sess.is_link_stale());

        // clear() reconnects, destroys old lid 100, creates new lid 101, and issues device_clear.
        sess.clear().unwrap();
        assert_eq!(sess.lid(), 101);
        drop(sess);
        srv_handle.join().unwrap();

        assert_eq!(*created_lids.lock(), vec![100, 101]);
        assert_eq!(*destroyed_lids.lock(), vec![100, 101]);
    }

    #[test]
    fn vxi11_direct_lxi_timeout_refuses_next_query_until_clear() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
            let mut read_count = 0usize;
            loop {
                let mut hdr = [0u8; 4];
                if reader.read_exact(&mut hdr).is_err() {
                    break;
                }
                let len = (u32::from_be_bytes(hdr) & 0x7FFF_FFFF) as usize;
                let mut frag = vec![0u8; len];
                if reader.read_exact(&mut frag).is_err() {
                    break;
                }
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&42u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_WRITE => {
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_READ => {
                        read_count += 1;
                        let mut p = Vec::new();
                        if read_count == 1 {
                            // First read times out with VXI-11 error 15 (IoTimeout).
                            p.extend_from_slice(&15u32.to_be_bytes());
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&xdr_string(b""));
                        } else {
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&4u32.to_be_bytes());
                            p.extend_from_slice(&xdr_string(b"FRESH_LXI_REPLY\n"));
                        }
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_CLEAR | DESTROY_LINK => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        if proc == DESTROY_LINK {
                            break;
                        }
                    }
                    _ => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                    }
                }
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_direct_lxi_with_timeout(
            "TEST_LXI_VXI11",
            &host_port,
            "inst0",
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        let err = sess.query("*IDN?", Duration::from_millis(100)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(sess.is_desync_suspected());

        // Subsequent query without clear() MUST be refused with DesyncSuspected.
        let refused = sess.query("*IDN?", Duration::from_secs(1)).unwrap_err();
        assert!(matches!(refused, TransportError::DesyncSuspected));

        // Explicit clear() clears desync and allows the next query cleanly.
        sess.clear().unwrap();
        assert!(!sess.is_desync_suspected());
        let reply = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(reply, "FRESH_LXI_REPLY");

        drop(sess);
        srv.join().unwrap();
    }

    #[test]
    fn vxi11_post_timeout_mav_drain_discards_late_reply_retained_across_clear() {
        use std::collections::VecDeque;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let queue: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        let q_srv = queue.clone();

        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
            loop {
                let mut hdr = [0u8; 4];
                if reader.read_exact(&mut hdr).is_err() {
                    break;
                }
                let len = (u32::from_be_bytes(hdr) & 0x7FFF_FFFF) as usize;
                let mut frag = vec![0u8; len];
                if reader.read_exact(&mut frag).is_err() {
                    break;
                }
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                match proc {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&42u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_WRITE => {
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        let cmd = String::from_utf8_lossy(data).trim().to_string();
                        if cmd == "*IDN?" {
                            // Non-standard instrument: Q1 times out without producing an immediate
                            // reply; the late reply is injected deterministically after Q2 below.
                        } else if cmd == "MEAS?" {
                            q_srv.lock().push_back("REPLY_A\n".into());
                        } else if cmd == "TEMP?" {
                            q_srv.lock().push_back("REPLY_B\n".into());
                        }
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_READSTB => {
                        let has_data = !q_srv.lock().is_empty();
                        let stb: u32 = if has_data { 0x10 } else { 0x00 };
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&stb.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_READ => {
                        let next = q_srv.lock().pop_front();
                        let mut p = Vec::new();
                        if let Some(msg) = next {
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&4u32.to_be_bytes());
                            p.extend_from_slice(&xdr_string(msg.as_bytes()));
                        } else {
                            p.extend_from_slice(&15u32.to_be_bytes());
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&xdr_string(b""));
                        }
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_CLEAR | DESTROY_LINK => {
                        // Non-standard instrument: ignores DEVICE_CLEAR and retains late reply.
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        if proc == DESTROY_LINK {
                            break;
                        }
                    }
                    _ => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                    }
                }
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_direct_lxi_with_timeout(
            "LEGACY_VXI11",
            &host_port,
            "inst0",
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        let err = sess.query("*IDN?", Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        sess.clear().unwrap();

        let r2 = sess.query("MEAS?", Duration::from_secs(1)).unwrap();
        assert_eq!(r2, "REPLY_A");

        // Deterministically inject STALE_Q1_REPLY into the instrument output queue (setting MAV)
        // after Q2 completes, avoiding wall-clock races on loaded CI runners.
        queue.lock().push_back("STALE_Q1_REPLY\n".into());

        // Q3 must probe MAV, discard STALE_Q1_REPLY, and return REPLY_B.
        let r3 = sess.query("TEMP?", Duration::from_secs(1)).unwrap();
        assert_eq!(r3, "REPLY_B");
        assert!(queue.lock().is_empty());

        drop(sess);
        srv.join().unwrap();
    }

    #[test]
    fn vxi11_desync_clear_issues_bridge_ifc_before_device_clear() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let order = Arc::new(Mutex::new(Vec::<String>::new()));
        let order_srv = order.clone();

        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
            let mut next_lid = 100u32;
            loop {
                let mut hdr = [0u8; 4];
                if reader.read_exact(&mut hdr).is_err() {
                    break;
                }
                let len = (u32::from_be_bytes(hdr) & 0x7FFF_FFFF) as usize;
                let mut frag = vec![0u8; len];
                if reader.read_exact(&mut frag).is_err() {
                    break;
                }
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                match proc {
                    CREATE_LINK => {
                        let (dev, _) = read_xdr_string(&frag, 52).unwrap();
                        let dev_str = String::from_utf8_lossy(dev).to_string();
                        let lid = next_lid;
                        next_lid += 1;
                        order_srv
                            .lock()
                            .push(format!("CREATE_LINK:{dev_str}:{lid}"));
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&lid.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_WRITE => {
                        let (data, _) = read_xdr_string(&frag, 56).unwrap();
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_READ => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&15u32.to_be_bytes()); // IoTimeout -> desync_suspected
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&xdr_string(b""));
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_DOCMD => {
                        let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        let cmd = u32::from_be_bytes(frag[56..60].try_into().unwrap());
                        order_srv.lock().push(format!("DOCMD:{lid}:0x{cmd:x}"));
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&xdr_string(&[]));
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_CLEAR => {
                        let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        order_srv.lock().push(format!("CLEAR:{lid}"));
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                    }
                    DESTROY_LINK => {
                        let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        order_srv.lock().push(format!("DESTROY:{lid}"));
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        if lid == 100 {
                            break;
                        }
                    }
                    _ => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                    }
                }
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "DATRON_4808",
            &host_port,
            "gpib0",
            14,
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        let err = sess.query("*IDN?", Duration::from_millis(100)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(sess.is_desync_suspected());

        sess.clear().unwrap();
        assert!(!sess.is_desync_suspected());
        drop(sess);
        srv.join().unwrap();

        let seq = order.lock().clone();
        let ifc_pos = seq
            .iter()
            .position(|e| e == "DOCMD:101:0x20010")
            .expect("bridge IFC (0x20010) must be issued on gpib0 interface link");
        let clear_pos = seq
            .iter()
            .position(|e| e == "CLEAR:100")
            .expect("instrument DEVICE_CLEAR must follow bridge IFC");
        assert!(
            ifc_pos < clear_pos,
            "VXI-11.2 bridge IFC must precede instrument DEVICE_CLEAR: {seq:?}"
        );
        assert!(
            seq.iter().any(|e| e == "DESTROY:101"),
            "temporary bridge interface link must be destroyed cleanly: {seq:?}"
        );
    }

    #[test]
    fn vxi11_emergency_write_returns_error_when_bridge_clear_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let writes_seen = Arc::new(AtomicU32::new(0));
        let writes_seen_srv = writes_seen.clone();

        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut reader = std::io::BufReader::new(s.try_clone().unwrap());
            let mut next_lid = 200u32;
            loop {
                let mut hdr = [0u8; 4];
                if reader.read_exact(&mut hdr).is_err() {
                    break;
                }
                let len = (u32::from_be_bytes(hdr) & 0x7FFF_FFFF) as usize;
                let mut frag = vec![0u8; len];
                if reader.read_exact(&mut frag).is_err() {
                    break;
                }
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                match proc {
                    CREATE_LINK => {
                        let lid = next_lid;
                        next_lid += 1;
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&lid.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_WRITE => {
                        writes_seen_srv.fetch_add(1, Ordering::SeqCst);
                        // Simulate write timeout -> desync_suspected
                        let mut p = Vec::new();
                        p.extend_from_slice(&15u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_DOCMD => {
                        // Simulate wedged bridge returning IoTimeout (15) on IFC
                        let mut p = Vec::new();
                        p.extend_from_slice(&15u32.to_be_bytes());
                        p.extend_from_slice(&xdr_string(&[]));
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DESTROY_LINK => {
                        let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        if lid == 200 {
                            break;
                        }
                    }
                    _ => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                    }
                }
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "DATRON_4808",
            &host_port,
            "gpib0",
            14,
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();
        sess.set_gate_mode(WriteGateMode::VerificationOutput {
            allow_hv_above_42v: false,
        });

        // Initial O1= times out -> desync_suspected = true (writes_seen == 1).
        assert!(matches!(
            sess.write("O1=", Duration::from_millis(100)),
            Err(TransportError::Timeout(_))
        ));
        assert_eq!(writes_seen.load(Ordering::SeqCst), 1);

        // Emergency O0= must attempt bridge clear, propagate the clear error, and NOT send O0=
        // onto the wedged bridge (writes_seen must remain 1).
        let emerg_res = sess.write("O0=", Duration::from_millis(100));
        assert!(
            emerg_res.is_err(),
            "emergency write must fail when bridge recovery fails"
        );
        assert_eq!(
            writes_seen.load(Ordering::SeqCst),
            1,
            "failed clear() must prevent sending emergency command onto wedged bridge"
        );

        drop(sess);
        srv.join().unwrap();
    }

    #[test]
    fn vxi11_read_stb_with_timeout_honours_long_timeout_and_preserves_sync_on_io_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_io_tmo_ms = Arc::new(AtomicU32::new(0));
        let seen_io_tmo_srv = Arc::clone(&seen_io_tmo_ms);
        let calls = Arc::new(AtomicU32::new(0));
        let calls_srv = Arc::clone(&calls);

        let srv = thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            while let Ok(frag) = read_rpc_record(&mut s, Duration::from_secs(5)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc_num = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                match proc_num {
                    CREATE_LINK => {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&77u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DEVICE_READSTB => {
                        // Args start at offset 40: lid(4), flags(4), lock_timeout(4), io_timeout(4)
                        let io_tmo = u32::from_be_bytes(frag[52..56].try_into().unwrap());
                        seen_io_tmo_srv.store(io_tmo, Ordering::SeqCst);
                        let n = calls_srv.fetch_add(1, Ordering::SeqCst);
                        let mut p = Vec::new();
                        if n == 0 {
                            // First poll returns clean RPC VXI-11 IoTimeout (15)
                            p.extend_from_slice(&15u32.to_be_bytes());
                            p.extend_from_slice(&0u32.to_be_bytes());
                        } else {
                            // Second poll succeeds with ESB (0x20)
                            p.extend_from_slice(&0u32.to_be_bytes());
                            p.extend_from_slice(&0x20u32.to_be_bytes());
                        }
                        let _ = s.write_all(&make_rpc_reply(xid, &p));
                    }
                    DESTROY_LINK => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                        break;
                    }
                    _ => {
                        let _ = s.write_all(&make_rpc_reply(xid, &0u32.to_be_bytes()));
                    }
                }
            }
        });

        let host_port = format!("127.0.0.1:{port}");
        let mut sess = Vxi11Session::new_for_target_with_timeout(
            "FLUKE_5720A",
            &host_port,
            "gpib0",
            20,
            Duration::from_secs(2),
            BusMonitor::new(),
        )
        .unwrap();

        // Request a 45 s STB timeout (must NOT be clamped to 15_000 ms).
        let first = sess.read_stb_with_timeout(Duration::from_secs(45));
        assert!(matches!(first, Err(TransportError::Timeout(d)) if d == Duration::from_secs(45)));
        assert_eq!(seen_io_tmo_ms.load(Ordering::SeqCst), 45_000);
        assert!(
            !sess.is_desync_suspected(),
            "clean VXI-11 IoTimeout reply on device_readstb must not poison link sync"
        );

        // Retry succeeds immediately without needing a destructive clear().
        let second = sess
            .read_stb_with_timeout(Duration::from_secs(45))
            .expect("second read_stb_with_timeout should succeed cleanly");
        assert_eq!(second, 0x20);

        drop(sess);
        srv.join().unwrap();
    }
}
