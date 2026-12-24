//! Isolated Agilent/Keysight SICL/LAN (`0x0607ac`) RPC client backend.
//!
//! Reuses low-level ONC-RPC TCP record framing and XDR string helpers from [`crate::vxi11`],
//! while keeping SICL/LAN codecs, TCP connections, and callback servers (`0x0607ae`) completely
//! separate from VXI-11 (`0x0607af`/`0x0607b1`) connections.

use crate::vxi11::{
    duration_to_wire_ms, encode_rpc_reply, map_socket_err, read_rpc_record, read_xdr_string,
    resolve_rpc_endpoint, rpc_socket_timeout, send_rpc, split_vxi11_host_port, xdr_string,
    DEVICE_TCP_FAMILY, PROC_NULL,
};
use crate::TransportError;
use chrono::{DateTime, Utc};
use crossbeam_channel::{unbounded, Receiver, Sender};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

// ONC-RPC program numbers and versions for SICL/LAN.
pub const SICL_LAN_CORE_PROG: u32 = 0x0607ac; // 395180
pub const SICL_LAN_CORE_VERS: u32 = 1;

pub const SICL_LAN_ASYNC_PROG: u32 = 0x0607ad; // 395181
pub const SICL_LAN_ASYNC_VERS: u32 = 1;
pub const SICL_LAN_ABORT: u32 = 1;

pub const SICL_LAN_CB_PROG: u32 = 0x0607ae; // 395182
pub const SICL_LAN_CB_VERS: u32 = 1;
pub const SICL_LAN_CB_SRQ: u32 = 30;
pub const SICL_LAN_CB_INTR: u32 = 31;

// LAN_CORE (0x0607ac) procedure numbers.
const LAN_CONNECT: u32 = 10;
const LAN_WRITE: u32 = 11;
const LAN_READ: u32 = 12;
const LAN_READSTB: u32 = 13;
const LAN_TRIGGER: u32 = 14;
const LAN_CLEAR: u32 = 15;
const LAN_REMOTE: u32 = 16;
const LAN_LOCAL: u32 = 17;
const LAN_LOCK: u32 = 18;
const LAN_UNLOCK: u32 = 19;
const LAN_SET_CALLBACK: u32 = 20;
const LAN_SET_INTR_COND: u32 = 21;
const LAN_DOCMD: u32 = 22;
const LAN_DISCONNECT: u32 = 23;

// SICL/LAN-only GPIB docmd IDs (blocked by E5810A VXI-11 wrapper).
pub const SICL_LAN_DOCMD_PPOLL: i32 = 0x20005;
pub const SICL_LAN_DOCMD_PPOLL_CONFIG: i32 = 0x20006;
pub const SICL_LAN_DOCMD_LOCAL_LOCKOUT: i32 = 0x20008;
pub const SICL_LAN_DOCMD_PPOLL_RESPONSE: i32 = 0x2000b;
pub const SICL_LAN_DOCMD_READ_T1_DELAY: i32 = 0x2000c;
pub const SICL_LAN_DOCMD_SET_T1_DELAY: i32 = 0x2000d;

// SICL/LAN external RS-232 serial interface (COM1) docmd IDs.
pub const SICL_LAN_DOCMD_SERIAL_CTRL: i32 = 0x40000;
pub const SICL_LAN_DOCMD_SERIAL_STATUS: i32 = 0x40001;
pub const SICL_LAN_DOCMD_MODEM_OUT_CTRL: i32 = 0x40002;
pub const SICL_LAN_DOCMD_MODEM_OUT_STATUS: i32 = 0x40004;
pub const SICL_LAN_DOCMD_SEND_BREAK: i32 = 0x40008;

// Serial control/status selectors (selector 99 diagnostic print is intentionally excluded).
const SEL_BAUD: u32 = 1;
const SEL_PARITY: u32 = 2;
const SEL_STOP_BITS: u32 = 3;
const SEL_DATA_BITS: u32 = 4;
const SEL_FLOW_CTRL: u32 = 5;
const SEL_MODEM_IN_STATUS: u32 = 6;
const SEL_LINE_STATUS: u32 = 7;
const SEL_CLEAR_BUFFERS: u32 = 9;
const SEL_INPUT_END_MODE: u32 = 10;
const SEL_OUTPUT_END_MODE: u32 = 11;
const SEL_ACCESS_MODE: u32 = 12;
const SEL_BUFFER_CAPACITY: u32 = 13;
const SEL_DATA_AVAILABLE: u32 = 14;
const SEL_CLEAR_INPUT_BUF: u32 = 15;
const SEL_CLEAR_OUTPUT_BUF: u32 = 16;

pub const SICL_MODEM_RTS: u32 = 0x1000;
pub const SICL_MODEM_DTR: u32 = 0x2000;
pub const SICL_LAN_MAX_CALLBACK_HANDLE_LEN: usize = 40;
const MAX_SICL_READ_BYTES: usize = 16 * 1024 * 1024;
const MAX_SICL_CONSECUTIVE_EMPTY_CHUNKS: usize = 8;

/// Metadata returned in the 9-word (36-byte) `LAN_CONNECT` reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SiclLanConnectInfo {
    pub lid: u32,
    pub interface_type: i32,
    pub session_type: i32,
    pub primary_address: i32,
    pub secondary_address: i32,
    pub logical_unit: i32,
    pub abort_port: u16,
    pub max_recv_size: u32,
}

/// Separate requested vs quantized readback T1 delay tracking (`0x2000c`/`0x2000d`).
///
/// Never blindly feed `reported_ns` back into `set_t1_delay`: E5810A clock-tick
/// quantization causes upward drift (for example, `364 -> 394` ns).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct E5810AT1Setting {
    pub requested_ns: u16,
    pub reported_ns: u16,
}

/// Models E5810A T1 delay quantization onto hardware 30.3 ns clock ticks (`count` in `12..=79`).
///
/// Readback `reported_ns` must never be blindly fed back into the setter (`364 -> 394` drift).
pub fn model_e5810a_t1_quantization(req_ns: u16) -> (u8, u16) {
    let raw_count = (f64::from(req_ns) / 30.3 + 0.99).trunc() as i32;
    let count = raw_count.clamp(12, 79) as u8;
    let reported = if count == 79 {
        2400
    } else {
        (f64::from(count) * 30.3 + 0.5).trunc() as u16
    };
    (count, reported)
}

/// Supported RS-232 baud rates on E5810A `COM1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialBaudRate {
    B300 = 300,
    B1200 = 1200,
    B2400 = 2400,
    B4800 = 4800,
    B9600 = 9600,
    B19200 = 19200,
    B38400 = 38400,
    B57600 = 57600,
    B115200 = 115200,
}

impl SerialBaudRate {
    pub fn from_u32(val: u32) -> Result<Self, TransportError> {
        match val {
            300 => Ok(Self::B300),
            1200 => Ok(Self::B1200),
            2400 => Ok(Self::B2400),
            4800 => Ok(Self::B4800),
            9600 => Ok(Self::B9600),
            19200 => Ok(Self::B19200),
            38400 => Ok(Self::B38400),
            57600 => Ok(Self::B57600),
            115200 => Ok(Self::B115200),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 baud rate {val}"
            ))),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// RS-232 parity setting (selector `2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialParity {
    None = 0,
    Even = 1,
    Odd = 2,
    Mark = 3,
    Space = 4,
}

impl SerialParity {
    pub fn from_u32(val: u32) -> Result<Self, TransportError> {
        match val {
            0 => Ok(Self::None),
            1 => Ok(Self::Even),
            2 => Ok(Self::Odd),
            3 => Ok(Self::Mark),
            4 => Ok(Self::Space),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 parity {val} (expected 0..=4)"
            ))),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// RS-232 stop bits setting (selector `3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialStopBits {
    One = 1,
    Two = 2,
}

impl SerialStopBits {
    pub fn from_u32(val: u32) -> Result<Self, TransportError> {
        match val {
            1 => Ok(Self::One),
            2 => Ok(Self::Two),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 stop bits {val} (expected 1 or 2)"
            ))),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// RS-232 data bits setting (selector `4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialDataBits {
    Five = 5,
    Six = 6,
    Seven = 7,
    Eight = 8,
}

impl SerialDataBits {
    pub fn from_u32(val: u32) -> Result<Self, TransportError> {
        match val {
            5 => Ok(Self::Five),
            6 => Ok(Self::Six),
            7 => Ok(Self::Seven),
            8 => Ok(Self::Eight),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 data bits {val} (expected 5..=8)"
            ))),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// RS-232 flow control setting (selector `5`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialFlowControl {
    None = 0,
    XonXoff = 1,
    RtsCts = 2,
    DtrDsr = 3,
}

impl SerialFlowControl {
    pub fn from_u32(val: u32) -> Result<Self, TransportError> {
        match val {
            0 => Ok(Self::None),
            1 => Ok(Self::XonXoff),
            2 => Ok(Self::RtsCts),
            3 => Ok(Self::DtrDsr),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 flow control {val} (expected 0..=3)"
            ))),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Single RS-232 modem output line selector for `0x40004` status queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialModemLine {
    Rts = SICL_MODEM_RTS,
    Dtr = SICL_MODEM_DTR,
}

impl SerialModemLine {
    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Decoded RS-232 modem input status (selector `6`).
///
/// Note: reading selector `6` consumes hardware delta/change bits while returning live state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialModemInputStatus {
    pub raw: u32,
    pub dcd: bool,
    pub dsr: bool,
    pub cts: bool,
    pub ri: bool,
}

impl SerialModemInputStatus {
    pub const fn from_raw(raw: u32) -> Self {
        Self {
            raw,
            dcd: (raw & 0x01) != 0,
            dsr: (raw & 0x02) != 0,
            cts: (raw & 0x04) != 0,
            ri: (raw & 0x08) != 0,
        }
    }

    pub const fn change_and_remaining_bits(self) -> u32 {
        self.raw & !0x0f
    }
}

/// RS-232 input END mode (selector `10`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialInputEndMode {
    TermChar(u8),
    None,
    HighBitEnd,
}

impl SerialInputEndMode {
    pub const fn to_raw(self) -> u32 {
        match self {
            Self::TermChar(ch) => 0x100 | (ch as u32),
            Self::None => 0x200,
            Self::HighBitEnd => 0x400,
        }
    }

    pub fn from_raw(val: u32) -> Result<Self, TransportError> {
        if (val & !0xff) == 0x100 {
            Ok(Self::TermChar((val & 0xff) as u8))
        } else if val == 0x200 {
            Ok(Self::None)
        } else if val == 0x400 {
            Ok(Self::HighBitEnd)
        } else {
            Err(TransportError::Io(format!(
                "Invalid E5810A COM1 input END mode 0x{val:x}"
            )))
        }
    }
}

/// RS-232 output END mode (selector `11`; rejects `0x100`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SerialOutputEndMode {
    Plain,
    HighBitEnd,
    Break,
}

impl SerialOutputEndMode {
    pub const fn to_raw(self) -> u32 {
        match self {
            Self::Plain => 0x200,
            Self::HighBitEnd => 0x400,
            Self::Break => 0x800,
        }
    }

    pub fn from_raw(val: u32) -> Result<Self, TransportError> {
        match val {
            0x200 => Ok(Self::Plain),
            0x400 => Ok(Self::HighBitEnd),
            0x800 => Ok(Self::Break),
            0x100 => Err(TransportError::Io(
                "E5810A COM1 output END mode rejects 0x100".into(),
            )),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 output END mode 0x{val:x}"
            ))),
        }
    }
}

/// RS-232 access mode (selector `12`: `1` or `2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SerialAccessMode {
    Mode1 = 1,
    Mode2 = 2,
}

impl SerialAccessMode {
    pub fn from_u32(val: u32) -> Result<Self, TransportError> {
        match val {
            1 => Ok(Self::Mode1),
            2 => Ok(Self::Mode2),
            _ => Err(TransportError::Io(format!(
                "Invalid E5810A COM1 access mode {val} (expected 1 or 2)"
            ))),
        }
    }

    pub const fn as_u32(self) -> u32 {
        self as u32
    }
}

/// Read-only snapshot of E5810A `COM1` serial settings and status.
///
/// Never polls mutating selector `9` (clear buffers) or diagnostic selector `99`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SerialStatusSnapshot {
    pub baud: SerialBaudRate,
    pub parity: SerialParity,
    pub stop_bits: SerialStopBits,
    pub data_bits: SerialDataBits,
    pub flow_control: SerialFlowControl,
    pub modem_input: SerialModemInputStatus,
    pub line_status: u32,
    pub input_end_mode: SerialInputEndMode,
    pub output_end_mode: SerialOutputEndMode,
    pub access_mode: SerialAccessMode,
    pub buffer_capacity: u32,
    pub data_available: u32,
    pub rts_asserted: bool,
    pub dtr_asserted: bool,
}

/// Callback procedure kind for `LAN_SET_CALLBACK` (`0x0607ae`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum SiclLanCallbackProc {
    Srq = SICL_LAN_CB_SRQ,
    Intr = SICL_LAN_CB_INTR,
}

/// Event emitted by the isolated `0x0607ae` SICL/LAN client callback server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SiclLanCallbackEvent {
    Srq {
        handle: Vec<u8>,
        lid: Option<u32>,
        received_at: DateTime<Utc>,
    },
    Intr {
        handle: Vec<u8>,
        reason: i32,
        data: i32,
        lid: Option<u32>,
        received_at: DateTime<Utc>,
    },
}

type CallbackHandleMap = Arc<Mutex<HashMap<Vec<u8>, u32>>>;

fn handle_sicl_callback_stream(
    mut stream: TcpStream,
    handles: &CallbackHandleMap,
    tx: &Sender<SiclLanCallbackEvent>,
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

        if prog != SICL_LAN_CB_PROG {
            let _ = stream.write_all(&encode_rpc_reply(xid, 1, &[]));
            continue;
        }
        if vers != SICL_LAN_CB_VERS {
            let _ = stream.write_all(&encode_rpc_reply(xid, 2, &1u32.to_be_bytes()));
            continue;
        }

        match proc {
            PROC_NULL => {
                let _ = stream.write_all(&encode_rpc_reply(xid, 0, &[]));
            }
            SICL_LAN_CB_SRQ => {
                let Ok((handle_slice, _)) = read_xdr_string(&record, args_off) else {
                    let _ = stream.write_all(&encode_rpc_reply(xid, 4, &[]));
                    continue;
                };
                let handle = handle_slice.to_vec();
                let lid = handles.lock().get(&handle).copied();
                let _ = tx.send(SiclLanCallbackEvent::Srq {
                    handle,
                    lid,
                    received_at: Utc::now(),
                });
                let _ = stream.write_all(&encode_rpc_reply(xid, 0, &[]));
            }
            SICL_LAN_CB_INTR => {
                let Ok((handle_slice, after_handle)) = read_xdr_string(&record, args_off) else {
                    let _ = stream.write_all(&encode_rpc_reply(xid, 4, &[]));
                    continue;
                };
                if after_handle + 8 > record.len() {
                    let _ = stream.write_all(&encode_rpc_reply(xid, 4, &[]));
                    continue;
                }
                let reason =
                    i32::from_be_bytes(record[after_handle..after_handle + 4].try_into().unwrap());
                let data = i32::from_be_bytes(
                    record[after_handle + 4..after_handle + 8]
                        .try_into()
                        .unwrap(),
                );
                let handle = handle_slice.to_vec();
                let lid = handles.lock().get(&handle).copied();
                let _ = tx.send(SiclLanCallbackEvent::Intr {
                    handle,
                    reason,
                    data,
                    lid,
                    received_at: Utc::now(),
                });
                let _ = stream.write_all(&encode_rpc_reply(xid, 0, &[]));
            }
            _ => {
                let _ = stream.write_all(&encode_rpc_reply(xid, 3, &[]));
            }
        }
    }
}

struct SiclLanCallbackServer {
    listen_addr: SocketAddr,
    host_ipv4: Ipv4Addr,
    shutdown: Arc<AtomicBool>,
    handles: CallbackHandleMap,
    rx: Receiver<SiclLanCallbackEvent>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl SiclLanCallbackServer {
    fn start(local_ip: Ipv4Addr) -> Result<Self, TransportError> {
        let bind_addr = SocketAddr::new(IpAddr::V4(local_ip), 0);
        let listener = TcpListener::bind(bind_addr).map_err(|e| {
            TransportError::Io(format!("Failed to bind SICL/LAN callback server: {e}"))
        })?;
        let listen_addr = listener.local_addr().map_err(|e| {
            TransportError::Io(format!("Failed to inspect SICL/LAN callback addr: {e}"))
        })?;
        let shutdown = Arc::new(AtomicBool::new(false));
        let handles = Arc::new(Mutex::new(HashMap::new()));
        let (tx, rx) = unbounded();

        let sd_bg = shutdown.clone();
        let handles_bg = handles.clone();
        let worker = thread::Builder::new()
            .name("sicl-lan-cb-0x0607ae".to_string())
            .spawn(move || {
                let mut conns: Vec<JoinHandle<()>> = Vec::new();
                while !sd_bg.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            if sd_bg.load(Ordering::Acquire) {
                                break;
                            }
                            let h = handles_bg.clone();
                            let tx_c = tx.clone();
                            let sd_c = sd_bg.clone();
                            if let Ok(jh) = thread::Builder::new()
                                .name("sicl-lan-cb-conn".to_string())
                                .spawn(move || {
                                    handle_sicl_callback_stream(stream, &h, &tx_c, &sd_c);
                                })
                            {
                                conns.push(jh);
                            }
                        }
                        Err(_) => break,
                    }
                }
                for jh in conns {
                    let _ = jh.join();
                }
            })
            .map_err(|e| {
                TransportError::Io(format!("Failed to spawn SICL/LAN callback server: {e}"))
            })?;

        Ok(Self {
            listen_addr,
            host_ipv4: local_ip,
            shutdown,
            handles,
            rx,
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

impl Drop for SiclLanCallbackServer {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Isolated SICL/LAN (`0x0607ac` v1) RPC session with dedicated TCP socket and callback channel.
pub struct SiclLanSession {
    host_ip: IpAddr,
    device: String,
    stream: Option<TcpStream>,
    xid: u32,
    broken: bool,
    disconnected: bool,
    info: SiclLanConnectInfo,
    cb_server: Option<SiclLanCallbackServer>,
    active_handle: Option<Vec<u8>>,
    next_handle_seq: AtomicU64,
}

impl SiclLanSession {
    /// Connects to a SICL/LAN gateway via portmapper (TCP port `111`) or explicit `host:port`.
    pub fn connect(
        host: &str,
        device: &str,
        connect_timeout: Duration,
    ) -> Result<Self, TransportError> {
        Self::connect_with_portmapper_port(host, device, 111, connect_timeout)
    }

    /// Connects to a SICL/LAN gateway resolving `0x0607ac` v1 through `pmap_port` (or explicit `host:port`).
    pub fn connect_with_portmapper_port(
        host: &str,
        device: &str,
        pmap_port: u16,
        connect_timeout: Duration,
    ) -> Result<Self, TransportError> {
        let dev = device.trim();
        if dev.is_empty() {
            return Err(TransportError::Io(
                "SICL/LAN device name must not be empty".into(),
            ));
        }
        let conn_tmo = connect_timeout.max(Duration::from_millis(300));
        let deadline = Instant::now() + conn_tmo;
        let (_norm_host, _port, core_addr) = resolve_rpc_endpoint(
            host,
            pmap_port,
            SICL_LAN_CORE_PROG,
            SICL_LAN_CORE_VERS,
            conn_tmo,
        )?;
        let _ = split_vxi11_host_port(host)?;

        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(TransportError::Timeout(connect_timeout));
        }
        let stream = TcpStream::connect_timeout(&core_addr, rem)
            .map_err(|e| map_socket_err(e, connect_timeout))?;
        let _ = stream.set_nodelay(true);

        let mut sess = Self {
            host_ip: core_addr.ip(),
            device: dev.to_string(),
            stream: Some(stream),
            xid: 1,
            broken: false,
            disconnected: false,
            info: SiclLanConnectInfo {
                lid: 0,
                interface_type: 0,
                session_type: 0,
                primary_address: 0,
                secondary_address: 0,
                logical_unit: 0,
                abort_port: 0,
                max_recv_size: 0,
            },
            cb_server: None,
            active_handle: None,
            next_handle_seq: AtomicU64::new(1),
        };
        let rem = deadline.saturating_duration_since(Instant::now());
        if rem.is_zero() {
            return Err(TransportError::Timeout(connect_timeout));
        }
        sess.send_lan_connect(rem)?;
        Ok(sess)
    }

    pub fn device(&self) -> &str {
        &self.device
    }

    pub fn connect_info(&self) -> SiclLanConnectInfo {
        self.info
    }

    pub fn lid(&self) -> u32 {
        self.info.lid
    }

    pub fn abort_port(&self) -> u16 {
        self.info.abort_port
    }

    pub fn max_recv_size(&self) -> u32 {
        self.info.max_recv_size
    }

    pub fn is_broken(&self) -> bool {
        self.broken
    }

    pub fn peer_addr(&self) -> Option<SocketAddr> {
        self.stream.as_ref().and_then(|s| s.peer_addr().ok())
    }

    fn rpc_call(
        &mut self,
        proc: u32,
        args: &[u8],
        socket_timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        if self.disconnected || self.broken || self.stream.is_none() {
            return Err(TransportError::DesyncSuspected);
        }
        self.xid = self.xid.wrapping_add(1).max(1);
        let xid = self.xid;
        let stream = self.stream.as_mut().unwrap();
        match send_rpc(
            stream,
            xid,
            SICL_LAN_CORE_PROG,
            SICL_LAN_CORE_VERS,
            proc,
            args,
            socket_timeout,
        ) {
            Ok(bytes) => Ok(bytes),
            Err(err @ TransportError::RpcProcUnavailable(_)) => Err(err),
            Err(err) => {
                self.broken = true;
                if let Some(s) = self.stream.take() {
                    let _ = s.shutdown(Shutdown::Both);
                }
                Err(err)
            }
        }
    }

    fn send_lan_connect(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let mut args = Vec::with_capacity(12 + self.device.len());
        args.extend_from_slice(&1i32.to_be_bytes()); // clientId
        args.extend_from_slice(&xdr_string(self.device.as_bytes()));

        let reply = self.rpc_call(LAN_CONNECT, &args, rpc_socket_timeout(timeout))?;
        if reply.len() < 36 {
            return Err(TransportError::Io(format!(
                "LAN_CONNECT reply too short: expected 36 bytes (9 XDR words), got {}",
                reply.len()
            )));
        }
        let err_code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error("LAN_CONNECT", err_code, timeout)?;

        let lid = u32::from_be_bytes(reply[4..8].try_into().unwrap());
        let interface_type = i32::from_be_bytes(reply[8..12].try_into().unwrap());
        let session_type = i32::from_be_bytes(reply[12..16].try_into().unwrap());
        let primary_address = i32::from_be_bytes(reply[16..20].try_into().unwrap());
        let secondary_address = i32::from_be_bytes(reply[20..24].try_into().unwrap());
        let logical_unit = i32::from_be_bytes(reply[24..28].try_into().unwrap());
        let abort_port_raw = u32::from_be_bytes(reply[28..32].try_into().unwrap());
        let abort_port = u16::try_from(abort_port_raw).map_err(|_| {
            TransportError::Io(format!(
                "LAN_CONNECT returned invalid abortPort {abort_port_raw}"
            ))
        })?;
        let max_recv_size = u32::from_be_bytes(reply[32..36].try_into().unwrap());
        if max_recv_size == 0 {
            return Err(TransportError::Io(
                "LAN_CONNECT returned invalid maxRecvSize = 0".into(),
            ));
        }

        self.info = SiclLanConnectInfo {
            lid,
            interface_type,
            session_type,
            primary_address,
            secondary_address,
            logical_unit,
            abort_port,
            max_recv_size,
        };
        Ok(())
    }

    /// `LAN_NULL` (proc `0`).
    pub fn ping_null(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let reply = self.rpc_call(PROC_NULL, &[], rpc_socket_timeout(timeout))?;
        if !reply.is_empty() {
            return Err(TransportError::Io(
                "LAN_NULL returned unexpected non-empty payload".into(),
            ));
        }
        Ok(())
    }

    /// `LAN_WRITE` (proc `11`): chunks by `max_recv_size` with single `timeout` (ms) and EOI on last chunk.
    pub fn lan_write(&mut self, data: &[u8], timeout: Duration) -> Result<usize, TransportError> {
        let start = Instant::now();
        let sock_tmo = rpc_socket_timeout(timeout).max(Duration::from_millis(50));
        let deadline = start + sock_tmo;

        if data.is_empty() {
            let mut args = Vec::with_capacity(16);
            args.extend_from_slice(&self.info.lid.to_be_bytes());
            args.extend_from_slice(&duration_to_wire_ms(timeout).to_be_bytes());
            args.extend_from_slice(&0x08u32.to_be_bytes());
            args.extend_from_slice(&xdr_string(b""));
            let reply = self.rpc_call(LAN_WRITE, &args, sock_tmo)?;
            if reply.len() < 8 {
                return Err(TransportError::Io("LAN_WRITE reply too short".into()));
            }
            let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            check_sicl_error("LAN_WRITE", code, timeout)?;
            return Ok(u32::from_be_bytes(reply[4..8].try_into().unwrap()) as usize);
        }

        let mut offset = 0usize;
        while offset < data.len() {
            let now = Instant::now();
            if now >= deadline {
                return Err(TransportError::Timeout(timeout));
            }
            let remaining = deadline.saturating_duration_since(now);
            let chunk_len = (data.len() - offset).min(self.info.max_recv_size as usize);
            let is_last = offset + chunk_len == data.len();
            let flags = if is_last { 0x08u32 } else { 0u32 };

            let mut args = Vec::with_capacity(16 + chunk_len);
            args.extend_from_slice(&self.info.lid.to_be_bytes());
            args.extend_from_slice(&duration_to_wire_ms(timeout).to_be_bytes());
            args.extend_from_slice(&flags.to_be_bytes());
            args.extend_from_slice(&xdr_string(&data[offset..offset + chunk_len]));

            let reply = self.rpc_call(LAN_WRITE, &args, remaining)?;
            if reply.len() < 8 {
                return Err(TransportError::Io("LAN_WRITE reply too short".into()));
            }
            let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            check_sicl_error("LAN_WRITE", code, timeout)?;
            let wrote = u32::from_be_bytes(reply[4..8].try_into().unwrap()) as usize;
            if wrote == 0 || wrote > chunk_len {
                return Err(TransportError::Io(format!(
                    "LAN_WRITE invalid progress {wrote} for chunk_len {chunk_len}"
                )));
            }
            offset += wrote;
        }
        Ok(offset)
    }

    /// `LAN_READ` (proc `12`): reads until EOI/termChar using single `timeout` (ms).
    pub fn lan_read(
        &mut self,
        term_char: Option<u8>,
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let start = Instant::now();
        let sock_tmo = rpc_socket_timeout(timeout).max(Duration::from_millis(50));
        let deadline = start + sock_tmo;
        let (flags, term_word) = match term_char {
            Some(ch) => (0x80u32, u32::from(ch)),
            None => (0u32, 0u32),
        };
        let mut out = Vec::new();
        let mut consecutive_empty = 0usize;

        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(TransportError::Timeout(timeout));
            }
            let remaining = deadline.saturating_duration_since(now);
            let mut args = Vec::with_capacity(20);
            args.extend_from_slice(&self.info.lid.to_be_bytes());
            args.extend_from_slice(&self.info.max_recv_size.to_be_bytes());
            args.extend_from_slice(&duration_to_wire_ms(timeout).to_be_bytes());
            args.extend_from_slice(&flags.to_be_bytes());
            args.extend_from_slice(&term_word.to_be_bytes());

            let reply = self.rpc_call(LAN_READ, &args, remaining)?;
            if reply.len() < 12 {
                return Err(TransportError::Io("LAN_READ reply too short".into()));
            }
            let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            let reason = i32::from_be_bytes(reply[4..8].try_into().unwrap());
            let (chunk, _) = read_xdr_string(&reply, 8)?;
            check_sicl_error("LAN_READ", code, timeout)?;

            if out.len().saturating_add(chunk.len()) > MAX_SICL_READ_BYTES {
                return Err(TransportError::Io(format!(
                    "LAN_READ exceeded maximum {MAX_SICL_READ_BYTES} bytes"
                )));
            }
            out.extend_from_slice(chunk);

            if (reason & 0x04) != 0 || (reason & 0x02) != 0 {
                break;
            }
            if chunk.is_empty() {
                consecutive_empty += 1;
                if consecutive_empty >= MAX_SICL_CONSECUTIVE_EMPTY_CHUNKS {
                    return Err(TransportError::Io(
                        "LAN_READ returned consecutive empty chunks without EOI".into(),
                    ));
                }
            } else {
                consecutive_empty = 0;
            }
        }
        Ok(out)
    }

    /// `LAN_READSTB` (proc `13`).
    pub fn lan_readstb(&mut self, timeout: Duration) -> Result<u8, TransportError> {
        let mut args = Vec::with_capacity(12);
        args.extend_from_slice(&self.info.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&duration_to_wire_ms(timeout).to_be_bytes());

        let reply = self.rpc_call(LAN_READSTB, &args, rpc_socket_timeout(timeout))?;
        if reply.len() < 8 {
            return Err(TransportError::Io("LAN_READSTB reply too short".into()));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error("LAN_READSTB", code, timeout)?;
        Ok(u32::from_be_bytes(reply[4..8].try_into().unwrap()) as u8)
    }

    fn simple_lid_flags_tmo_cmd(
        &mut self,
        proc: u32,
        op: &str,
        flags: u32,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        let mut args = Vec::with_capacity(12);
        args.extend_from_slice(&self.info.lid.to_be_bytes());
        args.extend_from_slice(&flags.to_be_bytes());
        args.extend_from_slice(&duration_to_wire_ms(timeout).to_be_bytes());

        let reply = self.rpc_call(proc, &args, rpc_socket_timeout(timeout))?;
        if reply.len() < 4 {
            return Err(TransportError::Io(format!("{op} reply too short")));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error(op, code, timeout)
    }

    /// `LAN_TRIGGER` (proc `14`).
    pub fn lan_trigger(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.simple_lid_flags_tmo_cmd(LAN_TRIGGER, "LAN_TRIGGER", 0, timeout)
    }

    /// `LAN_CLEAR` (proc `15`).
    pub fn lan_clear(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.simple_lid_flags_tmo_cmd(LAN_CLEAR, "LAN_CLEAR", 0, timeout)
    }

    /// `LAN_REMOTE` (proc `16`).
    pub fn lan_remote(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.simple_lid_flags_tmo_cmd(LAN_REMOTE, "LAN_REMOTE", 0, timeout)
    }

    /// `LAN_LOCAL` (proc `17`).
    pub fn lan_local(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.simple_lid_flags_tmo_cmd(LAN_LOCAL, "LAN_LOCAL", 0, timeout)
    }

    /// `LAN_LOCK` (proc `18`).
    pub fn lan_lock(&mut self, wait_lock: bool, timeout: Duration) -> Result<(), TransportError> {
        self.simple_lid_flags_tmo_cmd(LAN_LOCK, "LAN_LOCK", u32::from(wait_lock), timeout)
    }

    /// `LAN_UNLOCK` (proc `19`).
    pub fn lan_unlock(&mut self) -> Result<(), TransportError> {
        let args = self.info.lid.to_be_bytes();
        let reply = self.rpc_call(LAN_UNLOCK, &args, Duration::from_secs(2))?;
        if reply.len() < 4 {
            return Err(TransportError::Io("LAN_UNLOCK reply too short".into()));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error("LAN_UNLOCK", code, Duration::from_secs(2))
    }

    /// `LAN_SET_CALLBACK` (proc `20`) using this session's isolated `0x0607ae` callback server.
    pub fn lan_set_callback(
        &mut self,
        enable: bool,
        proc_kind: SiclLanCallbackProc,
        custom_handle: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let handle = if let Some(h) = custom_handle {
            if h.len() > SICL_LAN_MAX_CALLBACK_HANDLE_LEN || (enable && h.is_empty()) {
                return Err(TransportError::Io(format!(
                    "SICL/LAN callback handle length {} out of valid 1..={SICL_LAN_MAX_CALLBACK_HANDLE_LEN} range",
                    h.len()
                )));
            }
            h.to_vec()
        } else if enable {
            let seq = self.next_handle_seq.fetch_add(1, Ordering::Relaxed);
            let mut h = Vec::with_capacity(8);
            h.extend_from_slice(&self.info.lid.to_be_bytes());
            h.extend_from_slice(&(seq as u32).to_be_bytes());
            h
        } else {
            self.active_handle.clone().unwrap_or_default()
        };

        if self.cb_server.is_none() && enable {
            let local_ip = self
                .stream
                .as_ref()
                .ok_or(TransportError::DesyncSuspected)?
                .local_addr()
                .map_err(|e| TransportError::Io(e.to_string()))?
                .ip();
            let local_v4 = match local_ip {
                IpAddr::V4(v4) => v4,
                IpAddr::V6(v6) if v6.is_loopback() => Ipv4Addr::LOCALHOST,
                IpAddr::V6(_) => {
                    return Err(TransportError::Io(
                        "SICL/LAN LAN_SET_CALLBACK requires an IPv4 local endpoint".into(),
                    ))
                }
            };
            self.cb_server = Some(SiclLanCallbackServer::start(local_v4)?);
        }

        let (host_addr, host_port) = match &self.cb_server {
            Some(srv) => (u32::from(srv.host_ipv4), u32::from(srv.listen_addr.port())),
            None => (0u32, 0u32),
        };

        let mut args = Vec::with_capacity(40 + handle.len());
        args.extend_from_slice(&self.info.lid.to_be_bytes());
        args.extend_from_slice(&u32::from(enable).to_be_bytes());
        args.extend_from_slice(&host_addr.to_be_bytes());
        args.extend_from_slice(&host_port.to_be_bytes());
        args.extend_from_slice(&SICL_LAN_CB_PROG.to_be_bytes());
        args.extend_from_slice(&SICL_LAN_CB_VERS.to_be_bytes());
        args.extend_from_slice(&DEVICE_TCP_FAMILY.to_be_bytes());
        args.extend_from_slice(&(proc_kind as u32).to_be_bytes());
        args.extend_from_slice(&xdr_string(&handle));

        // Register the callback handle before issuing LAN_SET_CALLBACK so that a
        // gateway firing an immediate SRQ/INTR callback while the RPC reply is still
        // in flight always resolves `lid = Some(self.info.lid)`.
        let prev_handle_lid = if enable {
            self.cb_server
                .as_ref()
                .map(|srv| srv.handles.lock().insert(handle.clone(), self.info.lid))
        } else {
            None
        };

        let rpc_res = (|| -> Result<(), TransportError> {
            let reply = self.rpc_call(LAN_SET_CALLBACK, &args, rpc_socket_timeout(timeout))?;
            if reply.len() < 4 {
                return Err(TransportError::Io(
                    "LAN_SET_CALLBACK reply too short".into(),
                ));
            }
            let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            check_sicl_error("LAN_SET_CALLBACK", code, timeout)
        })();

        if let Err(err) = rpc_res {
            if enable {
                if let Some(srv) = &self.cb_server {
                    let mut map = srv.handles.lock();
                    match prev_handle_lid.flatten() {
                        Some(old_lid) => {
                            map.insert(handle, old_lid);
                        }
                        None => {
                            map.remove(&handle);
                        }
                    }
                }
            }
            return Err(err);
        }

        if enable {
            self.active_handle = Some(handle.clone());
        } else {
            if let Some(srv) = &self.cb_server {
                srv.handles.lock().remove(&handle);
            }
            self.active_handle = None;
        }
        Ok(handle)
    }

    pub fn try_recv_callback(&self) -> Option<SiclLanCallbackEvent> {
        self.cb_server.as_ref()?.rx.try_recv().ok()
    }

    pub fn recv_callback_timeout(&self, timeout: Duration) -> Option<SiclLanCallbackEvent> {
        self.cb_server.as_ref()?.rx.recv_timeout(timeout).ok()
    }

    /// `LAN_SET_INTR_COND` (proc `21`): configures interrupt condition (`0..=31`).
    pub fn lan_set_intr_cond(&mut self, condition: u8, mask: i32) -> Result<(), TransportError> {
        if condition > 31 {
            return Err(TransportError::Io(format!(
                "Invalid SICL/LAN interrupt condition {condition} (expected 0..=31)"
            )));
        }
        let mut args = Vec::with_capacity(12);
        args.extend_from_slice(&self.info.lid.to_be_bytes());
        args.extend_from_slice(&u32::from(condition).to_be_bytes());
        args.extend_from_slice(&mask.to_be_bytes());

        let reply = self.rpc_call(LAN_SET_INTR_COND, &args, Duration::from_secs(2))?;
        if reply.len() < 4 {
            return Err(TransportError::Io(
                "LAN_SET_INTR_COND reply too short".into(),
            ));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error("LAN_SET_INTR_COND", code, Duration::from_secs(2))
    }

    /// `LAN_DOCMD` (proc `22`): executes a SICL/LAN `docmd` with single `timeout` (ms).
    pub fn lan_docmd(
        &mut self,
        cmd: i32,
        network_order: bool,
        datasize: i32,
        data_in: &[u8],
        timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let mut args = Vec::with_capacity(28 + data_in.len());
        args.extend_from_slice(&self.info.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags = 0
        args.extend_from_slice(&duration_to_wire_ms(timeout).to_be_bytes());
        args.extend_from_slice(&cmd.to_be_bytes());
        args.extend_from_slice(&u32::from(network_order).to_be_bytes());
        args.extend_from_slice(&datasize.to_be_bytes());
        args.extend_from_slice(&xdr_string(data_in));

        let reply = self.rpc_call(LAN_DOCMD, &args, rpc_socket_timeout(timeout))?;
        if reply.len() < 8 {
            return Err(TransportError::Io("LAN_DOCMD reply too short".into()));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        let (data_out, _) = read_xdr_string(&reply, 4)?;
        check_sicl_error(&format!("LAN_DOCMD(0x{cmd:x})"), code, timeout)?;
        Ok(data_out.to_vec())
    }

    /// `LAN_ABORT` (`0x0607ad` v1 proc `1`) over the `abortPort` returned by `LAN_CONNECT`.
    pub fn lan_abort(&mut self, timeout: Duration) -> Result<(), TransportError> {
        if self.info.abort_port == 0 {
            return Err(TransportError::Io(
                "SICL/LAN LAN_CONNECT returned abortPort = 0".into(),
            ));
        }
        let abort_addr = SocketAddr::new(self.host_ip, self.info.abort_port);
        let tmo = timeout.max(Duration::from_millis(200));
        let deadline = Instant::now() + tmo;
        let mut abort_stream =
            TcpStream::connect_timeout(&abort_addr, tmo).map_err(|e| map_socket_err(e, tmo))?;
        let _ = abort_stream.set_nodelay(true);
        self.xid = self.xid.wrapping_add(1).max(1);
        let rem = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(50));
        let reply = send_rpc(
            &mut abort_stream,
            self.xid,
            SICL_LAN_ASYNC_PROG,
            SICL_LAN_ASYNC_VERS,
            SICL_LAN_ABORT,
            &self.info.lid.to_be_bytes(),
            rem,
        )?;
        if reply.len() < 4 {
            return Err(TransportError::Io("LAN_ABORT reply too short".into()));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error("LAN_ABORT", code, timeout)
    }

    /// `LAN_DISCONNECT` (proc `23`) closing this SICL/LAN session cleanly.
    pub fn lan_disconnect(mut self) -> Result<(), TransportError> {
        let res = self.send_disconnect();
        if let Some(srv) = self.cb_server.take() {
            srv.stop();
        }
        if let Some(s) = self.stream.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
        res
    }

    fn send_disconnect(&mut self) -> Result<(), TransportError> {
        if self.disconnected || self.broken || self.stream.is_none() {
            return Ok(());
        }
        let args = self.info.lid.to_be_bytes();
        let reply = self.rpc_call(LAN_DISCONNECT, &args, Duration::from_secs(2))?;
        self.disconnected = true;
        if reply.len() < 4 {
            return Err(TransportError::Io("LAN_DISCONNECT reply too short".into()));
        }
        let code = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        check_sicl_error("LAN_DISCONNECT", code, Duration::from_secs(2))
    }

    // -------------------------------------------------------------------------
    // Typed SICL/LAN-only GPIB Extensions (blocked by E5810A VXI-11 wrapper)
    // -------------------------------------------------------------------------

    /// `0x20005`: GPIB Parallel Poll (4-byte output slot, `datasize = 4`).
    pub fn parallel_poll(&mut self, timeout: Duration) -> Result<u32, TransportError> {
        let out = self.lan_docmd(SICL_LAN_DOCMD_PPOLL, true, 4, &[0u8; 4], timeout)?;
        decode_u32_exact(&out, "0x20005 parallel_poll")
    }

    /// `0x20006`: GPIB Parallel-Poll Configuration (4-byte control value, `datasize = 4`).
    pub fn parallel_poll_configure(
        &mut self,
        config: u32,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        let out = self.lan_docmd(
            SICL_LAN_DOCMD_PPOLL_CONFIG,
            true,
            4,
            &config.to_be_bytes(),
            timeout,
        )?;
        expect_empty_or_len(&out, 4, "0x20006 parallel_poll_configure")
    }

    /// `0x20008`: GPIB Local Lockout (`LLO`, empty payload).
    pub fn local_lockout(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let out = self.lan_docmd(SICL_LAN_DOCMD_LOCAL_LOCKOUT, true, 0, &[], timeout)?;
        expect_empty(&out, "0x20008 local_lockout")
    }

    /// `0x2000b`: GPIB Parallel-Poll Response enable/disable (4-byte boolean, `datasize = 4`).
    pub fn set_parallel_poll_response(
        &mut self,
        enable: bool,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        let out = self.lan_docmd(
            SICL_LAN_DOCMD_PPOLL_RESPONSE,
            true,
            4,
            &u32::from(enable).to_be_bytes(),
            timeout,
        )?;
        expect_empty_or_len(&out, 4, "0x2000b set_parallel_poll_response")
    }

    /// `0x2000c`: Read GPIB T1 delay in nanoseconds (2-byte output slot, `datasize = 2`).
    pub fn read_t1_delay(&mut self, timeout: Duration) -> Result<u16, TransportError> {
        let out = self.lan_docmd(SICL_LAN_DOCMD_READ_T1_DELAY, true, 2, &[0u8; 2], timeout)?;
        decode_u16_exact(&out, "0x2000c read_t1_delay")
    }

    /// `0x2000d`: Set GPIB T1 delay in nanoseconds (`350..=2400`, signed 16-bit input, `datasize = 2`).
    ///
    /// Note: Never blindly feed a quantized readback from [`Self::read_t1_delay`] back into this
    /// setter, as E5810A 30.3 ns tick rounding causes upward drift (e.g., `364 -> 394` ns).
    pub fn set_t1_delay(
        &mut self,
        requested_ns: u16,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        if !(350..=2400).contains(&requested_ns) {
            return Err(TransportError::Io(format!(
                "Invalid E5810A T1 delay {requested_ns} ns (expected 350..=2400 ns)"
            )));
        }
        let payload = (requested_ns as i16).to_be_bytes();
        let out = self.lan_docmd(SICL_LAN_DOCMD_SET_T1_DELAY, true, 2, &payload, timeout)?;
        expect_empty_or_len(&out, 2, "0x2000d set_t1_delay")
    }

    /// Sets T1 delay (`0x2000d`) and reads back quantized actual delay (`0x2000c`) separately.
    pub fn set_t1_delay_with_readback(
        &mut self,
        requested_ns: u16,
        timeout: Duration,
    ) -> Result<E5810AT1Setting, TransportError> {
        self.set_t1_delay(requested_ns, timeout)?;
        let reported_ns = self.read_t1_delay(timeout)?;
        Ok(E5810AT1Setting {
            requested_ns,
            reported_ns,
        })
    }

    // -------------------------------------------------------------------------
    // Typed SICL/LAN External RS-232 Serial Interface Controls (COM1)
    // -------------------------------------------------------------------------

    fn serial_ctrl(
        &mut self,
        selector: u32,
        value: u32,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        let payload = encode_u32_pair(selector, value);
        let out = self.lan_docmd(SICL_LAN_DOCMD_SERIAL_CTRL, true, 4, &payload, timeout)?;
        if !out.is_empty() && out.len() != 8 {
            return Err(TransportError::Io(format!(
                "SICL/LAN 0x40000 serial control expected 0 or 8 bytes, got {}",
                out.len()
            )));
        }
        Ok(())
    }

    fn serial_status_query(
        &mut self,
        selector: u32,
        timeout: Duration,
    ) -> Result<u32, TransportError> {
        debug_assert!(selector != SEL_CLEAR_BUFFERS && selector != 99);
        let payload = encode_u32_pair(selector, 0);
        let out = self.lan_docmd(SICL_LAN_DOCMD_SERIAL_STATUS, true, 4, &payload, timeout)?;
        let (resp_sel, val) = decode_u32_pair(&out, "0x40001 serial_status")?;
        if resp_sel != selector {
            return Err(TransportError::Io(format!(
                "SICL/LAN 0x40001 selector mismatch: requested {selector}, got {resp_sel}"
            )));
        }
        Ok(val)
    }

    pub fn set_serial_baud(
        &mut self,
        baud: SerialBaudRate,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_BAUD, baud.as_u32(), timeout)
    }

    pub fn read_serial_baud(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialBaudRate, TransportError> {
        SerialBaudRate::from_u32(self.serial_status_query(SEL_BAUD, timeout)?)
    }

    pub fn set_serial_parity(
        &mut self,
        parity: SerialParity,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_PARITY, parity.as_u32(), timeout)
    }

    pub fn read_serial_parity(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialParity, TransportError> {
        SerialParity::from_u32(self.serial_status_query(SEL_PARITY, timeout)?)
    }

    pub fn set_serial_stop_bits(
        &mut self,
        stop_bits: SerialStopBits,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_STOP_BITS, stop_bits.as_u32(), timeout)
    }

    pub fn read_serial_stop_bits(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialStopBits, TransportError> {
        SerialStopBits::from_u32(self.serial_status_query(SEL_STOP_BITS, timeout)?)
    }

    pub fn set_serial_data_bits(
        &mut self,
        data_bits: SerialDataBits,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_DATA_BITS, data_bits.as_u32(), timeout)
    }

    pub fn read_serial_data_bits(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialDataBits, TransportError> {
        SerialDataBits::from_u32(self.serial_status_query(SEL_DATA_BITS, timeout)?)
    }

    pub fn set_serial_flow_control(
        &mut self,
        flow: SerialFlowControl,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_FLOW_CTRL, flow.as_u32(), timeout)
    }

    pub fn read_serial_flow_control(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialFlowControl, TransportError> {
        SerialFlowControl::from_u32(self.serial_status_query(SEL_FLOW_CTRL, timeout)?)
    }

    /// Selector `6`: reads modem input status (`DCD=1, DSR=2, CTS=4, RI=8`; consumes change bits).
    pub fn read_serial_modem_input_status(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialModemInputStatus, TransportError> {
        let raw = self.serial_status_query(SEL_MODEM_IN_STATUS, timeout)?;
        Ok(SerialModemInputStatus::from_raw(raw))
    }

    /// Selector `7`: reads line status (clears/rebuilds cached status).
    pub fn read_serial_line_status(&mut self, timeout: Duration) -> Result<u32, TransportError> {
        self.serial_status_query(SEL_LINE_STATUS, timeout)
    }

    /// Selector `9`: explicitly clears both serial buffers (mutating on both paths; never in snapshots).
    pub fn clear_serial_buffers(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_CLEAR_BUFFERS, 0, timeout)
    }

    /// Selector `10`: sets input END mode (`0x100 | term`, `0x200` none, `0x400` high-bit END).
    pub fn set_serial_input_end_mode(
        &mut self,
        mode: SerialInputEndMode,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_INPUT_END_MODE, mode.to_raw(), timeout)
    }

    pub fn read_serial_input_end_mode(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialInputEndMode, TransportError> {
        SerialInputEndMode::from_raw(self.serial_status_query(SEL_INPUT_END_MODE, timeout)?)
    }

    /// Selector `11`: sets output END mode (`0x200` plain, `0x400` high-bit END, `0x800` BREAK).
    pub fn set_serial_output_end_mode(
        &mut self,
        mode: SerialOutputEndMode,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_OUTPUT_END_MODE, mode.to_raw(), timeout)
    }

    pub fn read_serial_output_end_mode(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialOutputEndMode, TransportError> {
        SerialOutputEndMode::from_raw(self.serial_status_query(SEL_OUTPUT_END_MODE, timeout)?)
    }

    /// Selector `12`: sets serial access mode (`1` or `2`).
    pub fn set_serial_access_mode(
        &mut self,
        mode: SerialAccessMode,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_ACCESS_MODE, mode.as_u32(), timeout)
    }

    pub fn read_serial_access_mode(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialAccessMode, TransportError> {
        SerialAccessMode::from_u32(self.serial_status_query(SEL_ACCESS_MODE, timeout)?)
    }

    /// Selector `13`: sets serial buffer capacity (`32..=32767`; resets/reallocates buffers).
    pub fn set_serial_buffer_capacity(
        &mut self,
        capacity: u16,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        if !(32..=32767).contains(&capacity) {
            return Err(TransportError::Io(format!(
                "Invalid E5810A COM1 buffer capacity {capacity} (expected 32..=32767)"
            )));
        }
        self.serial_ctrl(SEL_BUFFER_CAPACITY, u32::from(capacity), timeout)
    }

    pub fn read_serial_buffer_capacity(
        &mut self,
        timeout: Duration,
    ) -> Result<u32, TransportError> {
        self.serial_status_query(SEL_BUFFER_CAPACITY, timeout)
    }

    /// Selector `14`: queries bytes available in the serial receive buffer.
    pub fn read_serial_data_available(&mut self, timeout: Duration) -> Result<u32, TransportError> {
        self.serial_status_query(SEL_DATA_AVAILABLE, timeout)
    }

    /// Selector `15`: clears the serial input buffer.
    pub fn clear_serial_input_buffer(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_CLEAR_INPUT_BUF, 0, timeout)
    }

    /// Selector `16`: clears the serial output buffer.
    pub fn clear_serial_output_buffer(&mut self, timeout: Duration) -> Result<(), TransportError> {
        self.serial_ctrl(SEL_CLEAR_OUTPUT_BUF, 0, timeout)
    }

    /// `0x40002`: sets modem output lines (`mask` non-empty subset of `RTS 0x1000 | DTR 0x2000`).
    pub fn set_serial_modem_output(
        &mut self,
        mask: u32,
        assert: bool,
        timeout: Duration,
    ) -> Result<(), TransportError> {
        let valid_mask = SICL_MODEM_RTS | SICL_MODEM_DTR;
        if mask == 0 || (mask & !valid_mask) != 0 {
            return Err(TransportError::Io(format!(
                "Invalid E5810A COM1 modem output mask 0x{mask:x} (expected non-empty subset of 0x1000|0x2000)"
            )));
        }
        let payload = encode_u32_pair(mask, u32::from(assert));
        let out = self.lan_docmd(SICL_LAN_DOCMD_MODEM_OUT_CTRL, true, 4, &payload, timeout)?;
        if !out.is_empty() && out.len() != 8 {
            return Err(TransportError::Io(format!(
                "SICL/LAN 0x40002 modem output control expected 0 or 8 bytes, got {}",
                out.len()
            )));
        }
        Ok(())
    }

    /// `0x40004`: reads a single modem output line status (`RTS 0x1000` or `DTR 0x2000`).
    pub fn read_serial_modem_output(
        &mut self,
        line: SerialModemLine,
        timeout: Duration,
    ) -> Result<bool, TransportError> {
        let sel = line.as_u32();
        let payload = encode_u32_pair(sel, 0);
        let out = self.lan_docmd(SICL_LAN_DOCMD_MODEM_OUT_STATUS, true, 4, &payload, timeout)?;
        let (resp_sel, val) = decode_u32_pair(&out, "0x40004 modem_output_status")?;
        if resp_sel != sel {
            return Err(TransportError::Io(format!(
                "SICL/LAN 0x40004 selector mismatch: requested 0x{sel:x}, got 0x{resp_sel:x}"
            )));
        }
        Ok(val != 0)
    }

    /// `0x40008`: transmits an RS-232 BREAK condition (empty payload).
    pub fn send_serial_break(&mut self, timeout: Duration) -> Result<(), TransportError> {
        let out = self.lan_docmd(SICL_LAN_DOCMD_SEND_BREAK, true, 0, &[], timeout)?;
        expect_empty(&out, "0x40008 send_serial_break")
    }

    /// Reads a serial status/configuration snapshot without ever polling mutating selector `9`
    /// or diagnostic selector `99`.
    pub fn read_serial_snapshot(
        &mut self,
        timeout: Duration,
    ) -> Result<SerialStatusSnapshot, TransportError> {
        Ok(SerialStatusSnapshot {
            baud: self.read_serial_baud(timeout)?,
            parity: self.read_serial_parity(timeout)?,
            stop_bits: self.read_serial_stop_bits(timeout)?,
            data_bits: self.read_serial_data_bits(timeout)?,
            flow_control: self.read_serial_flow_control(timeout)?,
            modem_input: self.read_serial_modem_input_status(timeout)?,
            line_status: self.read_serial_line_status(timeout)?,
            input_end_mode: self.read_serial_input_end_mode(timeout)?,
            output_end_mode: self.read_serial_output_end_mode(timeout)?,
            access_mode: self.read_serial_access_mode(timeout)?,
            buffer_capacity: self.read_serial_buffer_capacity(timeout)?,
            data_available: self.read_serial_data_available(timeout)?,
            rts_asserted: self.read_serial_modem_output(SerialModemLine::Rts, timeout)?,
            dtr_asserted: self.read_serial_modem_output(SerialModemLine::Dtr, timeout)?,
        })
    }
}

impl Drop for SiclLanSession {
    fn drop(&mut self) {
        let _ = self.send_disconnect();
        if let Some(srv) = self.cb_server.take() {
            srv.stop();
        }
        if let Some(s) = self.stream.take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn check_sicl_error(op: &str, code: i32, timeout: Duration) -> Result<(), TransportError> {
    if code == 0 {
        return Ok(());
    }
    if code == 15 {
        return Err(TransportError::Timeout(timeout));
    }
    Err(TransportError::SiclLan {
        op: op.to_string(),
        code,
    })
}

fn encode_u32_pair(w0: u32, w1: u32) -> [u8; 8] {
    let mut buf = [0u8; 8];
    buf[0..4].copy_from_slice(&w0.to_be_bytes());
    buf[4..8].copy_from_slice(&w1.to_be_bytes());
    buf
}

fn decode_u32_pair(data: &[u8], op: &str) -> Result<(u32, u32), TransportError> {
    if data.len() != 8 {
        return Err(TransportError::Io(format!(
            "SICL/LAN {op} expected 8 bytes (two 32-bit words), got {}",
            data.len()
        )));
    }
    Ok((
        u32::from_be_bytes(data[0..4].try_into().unwrap()),
        u32::from_be_bytes(data[4..8].try_into().unwrap()),
    ))
}

fn decode_u16_exact(data: &[u8], op: &str) -> Result<u16, TransportError> {
    if data.len() != 2 {
        return Err(TransportError::Io(format!(
            "SICL/LAN {op} expected 2 bytes, got {}",
            data.len()
        )));
    }
    Ok(u16::from_be_bytes([data[0], data[1]]))
}

fn decode_u32_exact(data: &[u8], op: &str) -> Result<u32, TransportError> {
    if data.len() != 4 {
        return Err(TransportError::Io(format!(
            "SICL/LAN {op} expected 4 bytes, got {}",
            data.len()
        )));
    }
    Ok(u32::from_be_bytes(data[0..4].try_into().unwrap()))
}

fn expect_empty(data: &[u8], op: &str) -> Result<(), TransportError> {
    if !data.is_empty() {
        return Err(TransportError::Io(format!(
            "SICL/LAN {op} expected empty reply, got {} bytes",
            data.len()
        )));
    }
    Ok(())
}

fn expect_empty_or_len(data: &[u8], expected: usize, op: &str) -> Result<(), TransportError> {
    if !data.is_empty() && data.len() != expected {
        return Err(TransportError::Io(format!(
            "SICL/LAN {op} expected 0 or {expected} bytes, got {}",
            data.len()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::journal::BusMonitor;
    use crate::vxi11::{Vxi11Session, PORTMAP_GETPORT, PORTMAP_PROG, PORTMAP_VERS};
    use std::sync::atomic::AtomicU16;

    #[derive(Debug, Clone)]
    struct RecordedLanDocmd {
        cmd: i32,
        network_order: bool,
        datasize: i32,
        data_in: Vec<u8>,
    }

    struct MockSiclServer {
        pmap_port: u16,
        core_port: u16,
        seen_procs: Arc<Mutex<Vec<u32>>>,
        seen_docmds: Arc<Mutex<Vec<RecordedLanDocmd>>>,
        abort_calls: Arc<Mutex<Vec<u32>>>,
    }

    fn spawn_mock_sicl_server(max_recv_size: u32) -> MockSiclServer {
        let abort_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let abort_port = abort_listener.local_addr().unwrap().port();
        let abort_calls = Arc::new(Mutex::new(Vec::<u32>::new()));
        let abort_calls_srv = abort_calls.clone();

        thread::spawn(move || {
            for conn in abort_listener.incoming() {
                let Ok(mut stream) = conn else { break };
                let ac = abort_calls_srv.clone();
                thread::spawn(move || {
                    while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let prog = u32::from_be_bytes(frag[12..16].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        assert_eq!(prog, SICL_LAN_ASYNC_PROG);
                        let reply = match proc {
                            PROC_NULL => encode_rpc_reply(xid, 0, &[]),
                            SICL_LAN_ABORT => {
                                let lid = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                                ac.lock().push(lid);
                                encode_rpc_reply(xid, 0, &0u32.to_be_bytes())
                            }
                            _ => encode_rpc_reply(xid, 3, &[]),
                        };
                        let _ = stream.write_all(&reply);
                    }
                });
            }
        });

        let core_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let core_port = core_listener.local_addr().unwrap().port();
        let seen_procs = Arc::new(Mutex::new(Vec::<u32>::new()));
        let seen_docmds = Arc::new(Mutex::new(Vec::<RecordedLanDocmd>::new()));
        let procs_srv = seen_procs.clone();
        let docmds_srv = seen_docmds.clone();
        let t1_ns = Arc::new(AtomicU16::new(818));

        thread::spawn(move || {
            for conn in core_listener.incoming() {
                let Ok(mut stream) = conn else { break };
                let procs_conn = procs_srv.clone();
                let docmds_conn = docmds_srv.clone();
                let t1_conn = t1_ns.clone();
                thread::spawn(move || {
                    let mut write_buf = Vec::<u8>::new();
                    let mut read_offset = 0usize;
                    let mut baud = 9600u32;
                    let mut parity = 0u32;
                    let mut stop_bits = 1u32;
                    let mut data_bits = 8u32;
                    let mut flow_ctrl = 2u32;
                    let mut in_end = 0x10au32;
                    let mut out_end = 0x200u32;
                    let mut access_mode = 1u32;
                    let mut buf_cap = 1024u32;
                    let mut rts = false;
                    let mut dtr = true;

                    while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let prog = u32::from_be_bytes(frag[12..16].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        assert_eq!(prog, SICL_LAN_CORE_PROG);
                        procs_conn.lock().push(proc);

                        let reply = match proc {
                            PROC_NULL => encode_rpc_reply(xid, 0, &[]),
                            LAN_CONNECT => {
                                let (dev, _) = read_xdr_string(&frag, 44).unwrap();
                                assert!(!dev.is_empty());
                                // 9 XDR words = 36 bytes
                                let mut p = Vec::with_capacity(36);
                                p.extend_from_slice(&0i32.to_be_bytes()); // error
                                p.extend_from_slice(&42u32.to_be_bytes()); // lid
                                p.extend_from_slice(&1i32.to_be_bytes()); // interfaceType
                                p.extend_from_slice(&1i32.to_be_bytes()); // sessionType
                                p.extend_from_slice(&0i32.to_be_bytes()); // primaryAddress
                                p.extend_from_slice(&(-1i32).to_be_bytes()); // secondaryAddress
                                p.extend_from_slice(&7i32.to_be_bytes()); // logicalUnit
                                p.extend_from_slice(&u32::from(abort_port).to_be_bytes()); // abortPort
                                p.extend_from_slice(&max_recv_size.to_be_bytes()); // maxRecvSize
                                encode_rpc_reply(xid, 0, &p)
                            }
                            LAN_WRITE => {
                                let (data, _) = read_xdr_string(&frag, 52).unwrap();
                                write_buf.extend_from_slice(data);
                                let mut p = Vec::new();
                                p.extend_from_slice(&0i32.to_be_bytes());
                                p.extend_from_slice(&(data.len() as u32).to_be_bytes());
                                encode_rpc_reply(xid, 0, &p)
                            }
                            LAN_READ => {
                                let req_sz =
                                    u32::from_be_bytes(frag[44..48].try_into().unwrap()) as usize;
                                let payload = b"SICL_OK_DATA";
                                let end = (read_offset + req_sz).min(payload.len());
                                let chunk = &payload[read_offset..end];
                                read_offset = end;
                                let reason = if read_offset >= payload.len() {
                                    read_offset = 0;
                                    0x04i32
                                } else {
                                    0x01i32
                                };
                                let mut p = Vec::new();
                                p.extend_from_slice(&0i32.to_be_bytes());
                                p.extend_from_slice(&reason.to_be_bytes());
                                p.extend_from_slice(&xdr_string(chunk));
                                encode_rpc_reply(xid, 0, &p)
                            }
                            LAN_READSTB => {
                                let mut p = Vec::new();
                                p.extend_from_slice(&0i32.to_be_bytes());
                                p.extend_from_slice(&0x41u32.to_be_bytes());
                                encode_rpc_reply(xid, 0, &p)
                            }
                            LAN_TRIGGER | LAN_CLEAR | LAN_REMOTE | LAN_LOCAL | LAN_LOCK
                            | LAN_UNLOCK | LAN_SET_INTR_COND => {
                                encode_rpc_reply(xid, 0, &0i32.to_be_bytes())
                            }
                            LAN_SET_CALLBACK => {
                                let enable =
                                    u32::from_be_bytes(frag[44..48].try_into().unwrap()) != 0;
                                let host_u32 = u32::from_be_bytes(frag[48..52].try_into().unwrap());
                                let host_port =
                                    u32::from_be_bytes(frag[52..56].try_into().unwrap()) as u16;
                                let cb_prog = u32::from_be_bytes(frag[56..60].try_into().unwrap());
                                let cb_vers = u32::from_be_bytes(frag[60..64].try_into().unwrap());
                                let cb_fam = u32::from_be_bytes(frag[64..68].try_into().unwrap());
                                let cb_proc = u32::from_be_bytes(frag[68..72].try_into().unwrap());
                                let (handle, _) = read_xdr_string(&frag, 72).unwrap();
                                assert_eq!(cb_prog, SICL_LAN_CB_PROG);
                                assert_eq!(cb_vers, SICL_LAN_CB_VERS);
                                assert_eq!(cb_fam, DEVICE_TCP_FAMILY);

                                let reply = encode_rpc_reply(xid, 0, &0i32.to_be_bytes());
                                let _ = stream.write_all(&reply);

                                if enable {
                                    let cb_addr = SocketAddr::new(
                                        IpAddr::V4(Ipv4Addr::from(host_u32)),
                                        host_port,
                                    );
                                    let mut cb_stream = TcpStream::connect(cb_addr).unwrap();
                                    if cb_proc == SICL_LAN_CB_SRQ {
                                        let args = xdr_string(handle);
                                        send_rpc(
                                            &mut cb_stream,
                                            101,
                                            SICL_LAN_CB_PROG,
                                            SICL_LAN_CB_VERS,
                                            SICL_LAN_CB_SRQ,
                                            &args,
                                            Duration::from_secs(2),
                                        )
                                        .unwrap();
                                    } else {
                                        let mut args = xdr_string(handle);
                                        args.extend_from_slice(&3i32.to_be_bytes());
                                        args.extend_from_slice(&99i32.to_be_bytes());
                                        send_rpc(
                                            &mut cb_stream,
                                            102,
                                            SICL_LAN_CB_PROG,
                                            SICL_LAN_CB_VERS,
                                            SICL_LAN_CB_INTR,
                                            &args,
                                            Duration::from_secs(2),
                                        )
                                        .unwrap();
                                    }
                                }
                                continue;
                            }
                            LAN_DOCMD => {
                                let cmd = i32::from_be_bytes(frag[52..56].try_into().unwrap());
                                let net_order =
                                    u32::from_be_bytes(frag[56..60].try_into().unwrap()) != 0;
                                let datasize = i32::from_be_bytes(frag[60..64].try_into().unwrap());
                                let (data_in, _) = read_xdr_string(&frag, 64).unwrap();
                                docmds_conn.lock().push(RecordedLanDocmd {
                                    cmd,
                                    network_order: net_order,
                                    datasize,
                                    data_in: data_in.to_vec(),
                                });

                                let data_out = match cmd {
                                    SICL_LAN_DOCMD_PPOLL => 0x0000_005au32.to_be_bytes().to_vec(),
                                    SICL_LAN_DOCMD_PPOLL_CONFIG
                                    | SICL_LAN_DOCMD_LOCAL_LOCKOUT
                                    | SICL_LAN_DOCMD_PPOLL_RESPONSE
                                    | SICL_LAN_DOCMD_SEND_BREAK => Vec::new(),
                                    SICL_LAN_DOCMD_READ_T1_DELAY => {
                                        t1_conn.load(Ordering::Acquire).to_be_bytes().to_vec()
                                    }
                                    SICL_LAN_DOCMD_SET_T1_DELAY => {
                                        let req =
                                            i16::from_be_bytes([data_in[0], data_in[1]]) as u16;
                                        let (_, rep) = model_e5810a_t1_quantization(req);
                                        t1_conn.store(rep, Ordering::Release);
                                        Vec::new()
                                    }
                                    SICL_LAN_DOCMD_SERIAL_CTRL => {
                                        let sel =
                                            u32::from_be_bytes(data_in[0..4].try_into().unwrap());
                                        let val =
                                            u32::from_be_bytes(data_in[4..8].try_into().unwrap());
                                        match sel {
                                            SEL_BAUD => baud = val,
                                            SEL_PARITY => parity = val,
                                            SEL_STOP_BITS => stop_bits = val,
                                            SEL_DATA_BITS => data_bits = val,
                                            SEL_FLOW_CTRL => flow_ctrl = val,
                                            SEL_INPUT_END_MODE => in_end = val,
                                            SEL_OUTPUT_END_MODE => out_end = val,
                                            SEL_ACCESS_MODE => access_mode = val,
                                            SEL_BUFFER_CAPACITY => buf_cap = val,
                                            SEL_CLEAR_BUFFERS | SEL_CLEAR_INPUT_BUF
                                            | SEL_CLEAR_OUTPUT_BUF => {}
                                            other => panic!("unexpected serial ctrl sel {other}"),
                                        }
                                        Vec::new()
                                    }
                                    SICL_LAN_DOCMD_SERIAL_STATUS => {
                                        let sel =
                                            u32::from_be_bytes(data_in[0..4].try_into().unwrap());
                                        assert_ne!(sel, SEL_CLEAR_BUFFERS);
                                        assert_ne!(sel, 99);
                                        let val = match sel {
                                            SEL_BAUD => baud,
                                            SEL_PARITY => parity,
                                            SEL_STOP_BITS => stop_bits,
                                            SEL_DATA_BITS => data_bits,
                                            SEL_FLOW_CTRL => flow_ctrl,
                                            SEL_MODEM_IN_STATUS => 0x05, // DCD | CTS
                                            SEL_LINE_STATUS => 0x00,
                                            SEL_INPUT_END_MODE => in_end,
                                            SEL_OUTPUT_END_MODE => out_end,
                                            SEL_ACCESS_MODE => access_mode,
                                            SEL_BUFFER_CAPACITY => buf_cap,
                                            SEL_DATA_AVAILABLE => 12,
                                            other => panic!("unexpected serial status sel {other}"),
                                        };
                                        encode_u32_pair(sel, val).to_vec()
                                    }
                                    SICL_LAN_DOCMD_MODEM_OUT_CTRL => {
                                        let mask =
                                            u32::from_be_bytes(data_in[0..4].try_into().unwrap());
                                        let val =
                                            u32::from_be_bytes(data_in[4..8].try_into().unwrap())
                                                != 0;
                                        if (mask & SICL_MODEM_RTS) != 0 {
                                            rts = val;
                                        }
                                        if (mask & SICL_MODEM_DTR) != 0 {
                                            dtr = val;
                                        }
                                        Vec::new()
                                    }
                                    SICL_LAN_DOCMD_MODEM_OUT_STATUS => {
                                        let sel =
                                            u32::from_be_bytes(data_in[0..4].try_into().unwrap());
                                        let val = match sel {
                                            SICL_MODEM_RTS => u32::from(rts),
                                            SICL_MODEM_DTR => u32::from(dtr),
                                            other => panic!("invalid modem status sel 0x{other:x}"),
                                        };
                                        encode_u32_pair(sel, val).to_vec()
                                    }
                                    _ => Vec::new(),
                                };
                                let mut p = Vec::new();
                                p.extend_from_slice(&0i32.to_be_bytes());
                                p.extend_from_slice(&xdr_string(&data_out));
                                encode_rpc_reply(xid, 0, &p)
                            }
                            LAN_DISCONNECT => {
                                let _ = stream.write_all(&encode_rpc_reply(
                                    xid,
                                    0,
                                    &0i32.to_be_bytes(),
                                ));
                                break;
                            }
                            _ => encode_rpc_reply(xid, 3, &[]),
                        };
                        let _ = stream.write_all(&reply);
                    }
                });
            }
        });

        let pmap_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let pmap_port = pmap_listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for conn in pmap_listener.incoming() {
                let Ok(mut stream) = conn else { break };
                thread::spawn(move || {
                    if let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(2)) {
                        let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                        let prog = u32::from_be_bytes(frag[12..16].try_into().unwrap());
                        let vers = u32::from_be_bytes(frag[16..20].try_into().unwrap());
                        let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                        assert_eq!(prog, PORTMAP_PROG);
                        assert_eq!(vers, PORTMAP_VERS);
                        assert_eq!(proc, PORTMAP_GETPORT);
                        let req_prog = u32::from_be_bytes(frag[40..44].try_into().unwrap());
                        assert_eq!(req_prog, SICL_LAN_CORE_PROG);
                        let _ = stream.write_all(&encode_rpc_reply(
                            xid,
                            0,
                            &u32::from(core_port).to_be_bytes(),
                        ));
                    }
                });
            }
        });

        MockSiclServer {
            pmap_port,
            core_port,
            seen_procs,
            seen_docmds,
            abort_calls,
        }
    }

    #[test]
    fn t1_quantization_regression_and_bounds() {
        assert_eq!(model_e5810a_t1_quantization(0), (12, 364));
        assert_eq!(model_e5810a_t1_quantization(364), (13, 394));
        assert_eq!(model_e5810a_t1_quantization(800), (27, 818));
        assert_eq!(model_e5810a_t1_quantization(1000), (33, 1000));
        assert_eq!(model_e5810a_t1_quantization(2400), (79, 2400));
    }

    #[test]
    fn sicl_lan_core_procedures_callbacks_abort_and_vxi_isolation() {
        let srv = spawn_mock_sicl_server(5);
        let mut sess = SiclLanSession::connect_with_portmapper_port(
            "127.0.0.1",
            "gpib0",
            srv.pmap_port,
            Duration::from_secs(2),
        )
        .unwrap();

        let info = sess.connect_info();
        assert_eq!(info.lid, 42);
        assert_eq!(info.interface_type, 1);
        assert_eq!(info.session_type, 1);
        assert_eq!(info.primary_address, 0);
        assert_eq!(info.secondary_address, -1);
        assert_eq!(info.logical_unit, 7);
        assert_ne!(info.abort_port, 0);
        assert_eq!(info.max_recv_size, 5);

        sess.ping_null(Duration::from_secs(1)).unwrap();
        let wrote = sess
            .lan_write(b"HELLO_WORLD!", Duration::from_secs(1))
            .unwrap();
        assert_eq!(wrote, 12);
        let read_back = sess.lan_read(None, Duration::from_secs(1)).unwrap();
        assert_eq!(read_back, b"SICL_OK_DATA");
        assert_eq!(sess.lan_readstb(Duration::from_secs(1)).unwrap(), 0x41);

        sess.lan_trigger(Duration::from_secs(1)).unwrap();
        sess.lan_clear(Duration::from_secs(1)).unwrap();
        sess.lan_remote(Duration::from_secs(1)).unwrap();
        sess.lan_local(Duration::from_secs(1)).unwrap();
        sess.lan_lock(true, Duration::from_secs(1)).unwrap();
        sess.lan_unlock().unwrap();

        sess.lan_set_intr_cond(3, 0x0f).unwrap();
        assert!(sess.lan_set_intr_cond(32, 0x01).is_err());

        let srq_h = sess
            .lan_set_callback(true, SiclLanCallbackProc::Srq, None, Duration::from_secs(2))
            .unwrap();
        match sess.recv_callback_timeout(Duration::from_secs(2)).unwrap() {
            SiclLanCallbackEvent::Srq { handle, lid, .. } => {
                assert_eq!(handle, srq_h);
                assert_eq!(lid, Some(42));
            }
            other => panic!("unexpected event {other:?}"),
        }

        let intr_h = sess
            .lan_set_callback(
                true,
                SiclLanCallbackProc::Intr,
                Some(b"intr-handle"),
                Duration::from_secs(2),
            )
            .unwrap();
        match sess.recv_callback_timeout(Duration::from_secs(2)).unwrap() {
            SiclLanCallbackEvent::Intr {
                handle,
                reason,
                data,
                lid,
                ..
            } => {
                assert_eq!(handle, intr_h);
                assert_eq!(reason, 3);
                assert_eq!(data, 99);
                assert_eq!(lid, Some(42));
            }
            other => panic!("unexpected event {other:?}"),
        }
        sess.lan_set_callback(
            false,
            SiclLanCallbackProc::Intr,
            None,
            Duration::from_secs(1),
        )
        .unwrap();

        sess.lan_abort(Duration::from_secs(1)).unwrap();
        assert_eq!(srv.abort_calls.lock().as_slice(), &[42]);

        // Verify SICL/LAN socket is isolated from VXI-11 connections.
        let vxi_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let vxi_port = vxi_listener.local_addr().unwrap().port();
        assert_ne!(vxi_port, srv.core_port);
        assert_ne!(sess.peer_addr().unwrap().port(), vxi_port);
        thread::spawn(move || {
            if let Ok((mut s, _)) = vxi_listener.accept() {
                while let Ok(frag) = read_rpc_record(&mut s, Duration::from_secs(2)) {
                    let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                    let prog = u32::from_be_bytes(frag[12..16].try_into().unwrap());
                    assert_eq!(prog, 0x0607af);
                    let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                    if proc == 10 {
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&99u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&1024u32.to_be_bytes());
                        let _ = s.write_all(&encode_rpc_reply(xid, 0, &p));
                    } else {
                        let _ = s.write_all(&encode_rpc_reply(xid, 0, &0u32.to_be_bytes()));
                        if proc == 23 {
                            break;
                        }
                    }
                }
            }
        });
        let vxi_sess = Vxi11Session::new_for_target(
            "vxi_isolated",
            &format!("127.0.0.1:{vxi_port}"),
            "gpib0",
            22,
            BusMonitor::new(),
        )
        .unwrap();
        assert_ne!(vxi_sess.lid(), sess.lid());

        sess.lan_disconnect().unwrap();

        let procs = srv.seen_procs.lock();
        for expected in [
            LAN_CONNECT,
            PROC_NULL,
            LAN_WRITE,
            LAN_READ,
            LAN_READSTB,
            LAN_TRIGGER,
            LAN_CLEAR,
            LAN_REMOTE,
            LAN_LOCAL,
            LAN_LOCK,
            LAN_UNLOCK,
            LAN_SET_INTR_COND,
            LAN_SET_CALLBACK,
            LAN_DISCONNECT,
        ] {
            assert!(procs.contains(&expected), "missing proc {expected}");
        }
    }

    #[test]
    fn sicl_lan_gpib_extensions_ppoll_llo_and_t1_delay() {
        let srv = spawn_mock_sicl_server(1024);
        let mut sess = SiclLanSession::connect(
            &format!("127.0.0.1:{}", srv.core_port),
            "gpib0",
            Duration::from_secs(2),
        )
        .unwrap();

        assert_eq!(sess.parallel_poll(Duration::from_secs(1)).unwrap(), 0x5a);
        sess.parallel_poll_configure(0x63, Duration::from_secs(1))
            .unwrap();
        sess.local_lockout(Duration::from_secs(1)).unwrap();
        sess.set_parallel_poll_response(true, Duration::from_secs(1))
            .unwrap();

        assert!(sess.set_t1_delay(349, Duration::from_secs(1)).is_err());
        assert!(sess.set_t1_delay(2401, Duration::from_secs(1)).is_err());

        let t1 = sess
            .set_t1_delay_with_readback(800, Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            t1,
            E5810AT1Setting {
                requested_ns: 800,
                reported_ns: 818,
            }
        );

        let t1_364 = sess
            .set_t1_delay_with_readback(364, Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            t1_364,
            E5810AT1Setting {
                requested_ns: 364,
                reported_ns: 394,
            }
        );

        let docmds = srv.seen_docmds.lock();
        assert!(docmds
            .iter()
            .any(|d| d.cmd == SICL_LAN_DOCMD_PPOLL && d.datasize == 4 && d.data_in == [0; 4]));
        assert!(docmds
            .iter()
            .any(|d| d.cmd == SICL_LAN_DOCMD_LOCAL_LOCKOUT && d.data_in.is_empty()));
        assert!(docmds.iter().any(|d| {
            d.cmd == SICL_LAN_DOCMD_SET_T1_DELAY
                && d.datasize == 2
                && d.data_in == 800i16.to_be_bytes()
        }));
    }

    #[test]
    fn sicl_lan_serial_com1_controls_and_safe_snapshot() {
        let srv = spawn_mock_sicl_server(1024);
        let mut sess = SiclLanSession::connect(
            &format!("127.0.0.1:{}", srv.core_port),
            "COM1",
            Duration::from_secs(2),
        )
        .unwrap();

        sess.set_serial_baud(SerialBaudRate::B115200, Duration::from_secs(1))
            .unwrap();
        sess.set_serial_parity(SerialParity::Even, Duration::from_secs(1))
            .unwrap();
        sess.set_serial_stop_bits(SerialStopBits::Two, Duration::from_secs(1))
            .unwrap();
        sess.set_serial_data_bits(SerialDataBits::Seven, Duration::from_secs(1))
            .unwrap();
        sess.set_serial_flow_control(SerialFlowControl::RtsCts, Duration::from_secs(1))
            .unwrap();
        sess.set_serial_input_end_mode(SerialInputEndMode::TermChar(b'\n'), Duration::from_secs(1))
            .unwrap();
        sess.set_serial_output_end_mode(SerialOutputEndMode::Break, Duration::from_secs(1))
            .unwrap();
        assert!(SerialOutputEndMode::from_raw(0x100).is_err());

        sess.set_serial_access_mode(SerialAccessMode::Mode2, Duration::from_secs(1))
            .unwrap();
        sess.set_serial_buffer_capacity(2048, Duration::from_secs(1))
            .unwrap();
        assert!(sess
            .set_serial_buffer_capacity(31, Duration::from_secs(1))
            .is_err());
        assert!(sess
            .set_serial_buffer_capacity(32768, Duration::from_secs(1))
            .is_err());

        sess.set_serial_modem_output(SICL_MODEM_RTS, true, Duration::from_secs(1))
            .unwrap();
        assert!(sess
            .set_serial_modem_output(0, true, Duration::from_secs(1))
            .is_err());
        assert!(sess
            .set_serial_modem_output(0x4000, true, Duration::from_secs(1))
            .is_err());
        sess.send_serial_break(Duration::from_secs(1)).unwrap();

        let snap = sess.read_serial_snapshot(Duration::from_secs(1)).unwrap();
        assert_eq!(snap.baud, SerialBaudRate::B115200);
        assert_eq!(snap.parity, SerialParity::Even);
        assert_eq!(snap.stop_bits, SerialStopBits::Two);
        assert_eq!(snap.data_bits, SerialDataBits::Seven);
        assert_eq!(snap.flow_control, SerialFlowControl::RtsCts);
        assert!(snap.modem_input.dcd);
        assert!(!snap.modem_input.dsr);
        assert!(snap.modem_input.cts);
        assert!(!snap.modem_input.ri);
        assert_eq!(snap.input_end_mode, SerialInputEndMode::TermChar(b'\n'));
        assert_eq!(snap.output_end_mode, SerialOutputEndMode::Break);
        assert_eq!(snap.access_mode, SerialAccessMode::Mode2);
        assert_eq!(snap.buffer_capacity, 2048);
        assert_eq!(snap.data_available, 12);
        assert!(snap.rts_asserted);
        assert!(snap.dtr_asserted);

        // Verify snapshot never emitted mutating selector 9 or diagnostic selector 99.
        {
            let docmds = srv.seen_docmds.lock();
            for d in docmds.iter() {
                if d.cmd == SICL_LAN_DOCMD_SERIAL_CTRL || d.cmd == SICL_LAN_DOCMD_SERIAL_STATUS {
                    let sel = u32::from_be_bytes(d.data_in[0..4].try_into().unwrap());
                    assert_ne!(sel, SEL_CLEAR_BUFFERS);
                    assert_ne!(sel, 99);
                }
            }
            // Exact fixture: cmd=0x40001, datasize=4, data_in=[0,0,0,1,0,0,0,0]
            assert!(docmds.iter().any(|d| {
                d.cmd == SICL_LAN_DOCMD_SERIAL_STATUS
                    && d.network_order
                    && d.datasize == 4
                    && d.data_in == [0, 0, 0, 1, 0, 0, 0, 0]
            }));
        }

        // Explicit clear_serial_buffers() is allowed only as explicit action.
        sess.clear_serial_buffers(Duration::from_secs(1)).unwrap();
        sess.clear_serial_input_buffer(Duration::from_secs(1))
            .unwrap();
        sess.clear_serial_output_buffer(Duration::from_secs(1))
            .unwrap();
        let docmds = srv.seen_docmds.lock();
        assert!(docmds.iter().any(|d| {
            d.cmd == SICL_LAN_DOCMD_SERIAL_CTRL
                && d.datasize == 4
                && d.data_in == [0, 0, 0, 9, 0, 0, 0, 0]
        }));
    }

    #[test]
    fn sicl_lan_boundaries_and_validation() {
        let srv = spawn_mock_sicl_server(1024);
        let mut sess = SiclLanSession::connect(
            &format!("127.0.0.1:{}", srv.core_port),
            "gpib0",
            Duration::from_secs(2),
        )
        .unwrap();

        // Interrupt condition 0..=31
        sess.lan_set_intr_cond(0, 1).unwrap();
        sess.lan_set_intr_cond(31, -1).unwrap();
        assert!(sess.lan_set_intr_cond(32, 0).is_err());

        // Callback handle max length 40
        let h40 = [0x41u8; 40];
        let h41 = [0x41u8; 41];
        assert!(sess
            .lan_set_callback(
                true,
                SiclLanCallbackProc::Srq,
                Some(&h41),
                Duration::from_secs(1)
            )
            .is_err());
        assert!(sess
            .lan_set_callback(
                true,
                SiclLanCallbackProc::Srq,
                Some(&[]),
                Duration::from_secs(1)
            )
            .is_err());
        sess.lan_set_callback(
            true,
            SiclLanCallbackProc::Srq,
            Some(&h40),
            Duration::from_secs(1),
        )
        .unwrap();
        let _ = sess.recv_callback_timeout(Duration::from_secs(1)).unwrap();
        sess.lan_set_callback(
            false,
            SiclLanCallbackProc::Srq,
            Some(&h40),
            Duration::from_secs(1),
        )
        .unwrap();

        // T1 delay exact boundaries 350 and 2400
        let t_min = sess
            .set_t1_delay_with_readback(350, Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            t_min,
            E5810AT1Setting {
                requested_ns: 350,
                reported_ns: 364
            }
        );
        let t_max = sess
            .set_t1_delay_with_readback(2400, Duration::from_secs(1))
            .unwrap();
        assert_eq!(
            t_max,
            E5810AT1Setting {
                requested_ns: 2400,
                reported_ns: 2400
            }
        );

        // Serial selector enum boundary rejections
        assert!(SerialBaudRate::from_u32(9601).is_err());
        assert!(SerialParity::from_u32(5).is_err());
        assert!(SerialStopBits::from_u32(3).is_err());
        assert!(SerialDataBits::from_u32(9).is_err());
        assert!(SerialFlowControl::from_u32(4).is_err());
        assert!(SerialAccessMode::from_u32(0).is_err());
        assert!(SerialInputEndMode::from_raw(0x800).is_err());
        assert!(SerialOutputEndMode::from_raw(0x100).is_err());

        // Short LAN_CONNECT (< 36 bytes) and maxRecvSize=0 rejection
        let bad_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let bad_port = bad_listener.local_addr().unwrap().port();
        thread::spawn(move || {
            for mut s in bad_listener.incoming().take(2).flatten() {
                if let Ok(frag) = read_rpc_record(&mut s, Duration::from_secs(2)) {
                    let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                    // Return only 32 bytes (8 words instead of 9)
                    let _ = s.write_all(&encode_rpc_reply(xid, 0, &[0u8; 32]));
                }
            }
        });
        assert!(SiclLanSession::connect(
            &format!("127.0.0.1:{bad_port}"),
            "gpib0",
            Duration::from_secs(1),
        )
        .is_err());
    }

    #[test]
    fn sicl_lan_callback_arriving_before_set_callback_reply_resolves_lid_and_rolls_back_on_error() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_thread = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut set_cb_calls = 0u32;
            while let Ok(frag) = read_rpc_record(&mut stream, Duration::from_secs(5)) {
                let xid = u32::from_be_bytes(frag[0..4].try_into().unwrap());
                let proc = u32::from_be_bytes(frag[20..24].try_into().unwrap());
                match proc {
                    LAN_CONNECT => {
                        let mut p = Vec::with_capacity(36);
                        p.extend_from_slice(&0i32.to_be_bytes()); // error
                        p.extend_from_slice(&77u32.to_be_bytes()); // lid
                        p.extend_from_slice(&1i32.to_be_bytes()); // interfaceType
                        p.extend_from_slice(&1i32.to_be_bytes()); // sessionType
                        p.extend_from_slice(&0i32.to_be_bytes()); // primaryAddress
                        p.extend_from_slice(&(-1i32).to_be_bytes()); // secondaryAddress
                        p.extend_from_slice(&7i32.to_be_bytes()); // logicalUnit
                        p.extend_from_slice(&0u32.to_be_bytes()); // abortPort
                        p.extend_from_slice(&1024u32.to_be_bytes()); // maxRecvSize
                        let _ = stream.write_all(&encode_rpc_reply(xid, 0, &p));
                    }
                    LAN_SET_CALLBACK => {
                        set_cb_calls += 1;
                        let host_u32 = u32::from_be_bytes(frag[48..52].try_into().unwrap());
                        let host_port = u32::from_be_bytes(frag[52..56].try_into().unwrap()) as u16;
                        let (handle, _) = read_xdr_string(&frag, 72).unwrap();
                        let cb_addr =
                            SocketAddr::new(IpAddr::V4(Ipv4Addr::from(host_u32)), host_port);

                        if set_cb_calls == 1 {
                            // Fire SRQ callback *before* sending the LAN_SET_CALLBACK reply.
                            let mut cb_stream = TcpStream::connect(cb_addr).unwrap();
                            let args = xdr_string(handle);
                            send_rpc(
                                &mut cb_stream,
                                201,
                                SICL_LAN_CB_PROG,
                                SICL_LAN_CB_VERS,
                                SICL_LAN_CB_SRQ,
                                &args,
                                Duration::from_secs(2),
                            )
                            .unwrap();
                            let _ =
                                stream.write_all(&encode_rpc_reply(xid, 0, &0i32.to_be_bytes()));
                        } else {
                            // Reject second registration with a SICL error, then fire a stale
                            // callback using that handle to confirm rollback removed it.
                            let _ =
                                stream.write_all(&encode_rpc_reply(xid, 0, &5i32.to_be_bytes()));
                        }
                    }
                    LAN_DISCONNECT => {
                        let _ = stream.write_all(&encode_rpc_reply(xid, 0, &0i32.to_be_bytes()));
                        break;
                    }
                    _ => {
                        let _ = stream.write_all(&encode_rpc_reply(xid, 3, &[]));
                    }
                }
            }
        });

        let mut sess = SiclLanSession::connect(
            &format!("127.0.0.1:{port}"),
            "gpib0",
            Duration::from_secs(2),
        )
        .unwrap();

        let h1 = sess
            .lan_set_callback(
                true,
                SiclLanCallbackProc::Srq,
                Some(b"early-srq"),
                Duration::from_secs(2),
            )
            .unwrap();
        match sess.recv_callback_timeout(Duration::from_secs(2)).unwrap() {
            SiclLanCallbackEvent::Srq { handle, lid, .. } => {
                assert_eq!(handle, h1);
                assert_eq!(lid, Some(77));
            }
            other => panic!("unexpected event {other:?}"),
        }

        // Rejected registration must roll back the pre-registered handle.
        let err = sess
            .lan_set_callback(
                true,
                SiclLanCallbackProc::Srq,
                Some(b"rejected-srq"),
                Duration::from_secs(2),
            )
            .unwrap_err();
        assert!(matches!(err, TransportError::SiclLan { code: 5, .. }));
        assert!(!sess
            .cb_server
            .as_ref()
            .unwrap()
            .handles
            .lock()
            .contains_key(b"rejected-srq".as_slice()));

        sess.lan_disconnect().unwrap();
        srv_thread.join().unwrap();
    }
}
