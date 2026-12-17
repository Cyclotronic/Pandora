use crate::gate::check_gate;
use crate::journal::BusMonitor;
use crate::{BusDirection, BusEvent, EndpointConfig, GpibSession, TransportError, WriteGateMode};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

const PORTMAP_PROG: u32 = 100000;
const PORTMAP_VERS: u32 = 2;
const PORTMAP_GETPORT: u32 = 3;

const CORE_PROG: u32 = 395183;
const CORE_VERS: u32 = 1;

const ABORT_PROG: u32 = 395184;
const ABORT_VERS: u32 = 1;
const DEVICE_ABORT: u32 = 1;

const CREATE_LINK: u32 = 10;
const DEVICE_WRITE: u32 = 11;
const DEVICE_READ: u32 = 12;
const DEVICE_READSTB: u32 = 13;
const DEVICE_CLEAR: u32 = 15;
const DEVICE_LOCAL: u32 = 17;
const DESTROY_LINK: u32 = 23;

pub(crate) fn duration_to_wire_ms(timeout: Duration) -> u32 {
    (timeout.as_millis().min(u32::MAX as u128)) as u32
}

pub(crate) fn rpc_socket_timeout(timeout: Duration) -> Duration {
    timeout.saturating_add(Duration::from_secs(2))
}

fn xdr_string(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    let pad = (4 - (data.len() % 4)) % 4;
    out.resize(out.len() + pad, 0);
    out
}

fn read_xdr_string(buf: &[u8], off: usize) -> Result<(&[u8], usize), TransportError> {
    if off + 4 > buf.len() {
        return Err(TransportError::Io("XDR string length out of bounds".into()));
    }
    let len = u32::from_be_bytes(buf[off..off + 4].try_into().unwrap()) as usize;
    let data_start = off + 4;
    let data_end = data_start + len;
    if data_end > buf.len() {
        return Err(TransportError::Io("XDR string data out of bounds".into()));
    }
    let pad = (4 - (len % 4)) % 4;
    Ok((&buf[data_start..data_end], data_end + pad))
}

fn map_socket_err(err: std::io::Error, timeout: Duration) -> TransportError {
    if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
        TransportError::Timeout(timeout)
    } else {
        TransportError::Io(err.to_string())
    }
}

fn send_rpc(
    stream: &mut TcpStream,
    xid: u32,
    prog: u32,
    vers: u32,
    proc: u32,
    args: &[u8],
    socket_timeout: Duration,
) -> Result<Vec<u8>, TransportError> {
    let eff_timeout = socket_timeout.max(Duration::from_millis(250));
    let _ = stream.set_read_timeout(Some(eff_timeout));
    let _ = stream.set_write_timeout(Some(eff_timeout));

    let mut payload = Vec::new();
    payload.extend_from_slice(&xid.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // CALL
    payload.extend_from_slice(&2u32.to_be_bytes()); // RPCVERS
    payload.extend_from_slice(&prog.to_be_bytes());
    payload.extend_from_slice(&vers.to_be_bytes());
    payload.extend_from_slice(&proc.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // AUTH_NULL
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(&0u32.to_be_bytes()); // AUTH_NULL
    payload.extend_from_slice(&0u32.to_be_bytes());
    payload.extend_from_slice(args);

    let header = 0x8000_0000u32 | (payload.len() as u32);
    let mut frame = Vec::new();
    frame.extend_from_slice(&header.to_be_bytes());
    frame.extend_from_slice(&payload);

    stream
        .write_all(&frame)
        .map_err(|e| map_socket_err(e, eff_timeout))?;

    const MAX_RPC_REPLY_BYTES: usize = 16 * 1024 * 1024;
    const MAX_RPC_FRAGMENTS: usize = 4096;
    let mut reply = Vec::new();
    let mut frag_count = 0usize;
    loop {
        frag_count += 1;
        if frag_count > MAX_RPC_FRAGMENTS {
            return Err(TransportError::Io(format!(
                "VXI-11 RPC reply exceeded maximum fragment count ({MAX_RPC_FRAGMENTS})"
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
            || reply.len().saturating_add(frag_len) > MAX_RPC_REPLY_BYTES
        {
            return Err(TransportError::Io(format!(
                "VXI-11 RPC reply too large ({} + {frag_len} bytes > {MAX_RPC_REPLY_BYTES})",
                reply.len()
            )));
        }

        let mut frag = vec![0u8; frag_len];
        stream
            .read_exact(&mut frag)
            .map_err(|e| map_socket_err(e, eff_timeout))?;
        reply.extend_from_slice(&frag);

        if last_frag {
            break;
        }
    }

    if reply.len() < 24 {
        return Err(TransportError::Io("RPC reply too short".into()));
    }

    let rx_xid = u32::from_be_bytes(reply[0..4].try_into().unwrap());
    if rx_xid != xid {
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
    let accept_stat = u32::from_be_bytes(reply[20..24].try_into().unwrap());
    if accept_stat != 0 {
        return Err(TransportError::RpcProcUnavailable(accept_stat));
    }

    Ok(reply[24..].to_vec())
}

pub struct Vxi11Session {
    endpoint: EndpointConfig,
    target_name: String,
    gate_mode: WriteGateMode,
    desync_suspected: bool,
    io_broken: bool,
    last_tx: String,
    monitor: BusMonitor,
    stream: TcpStream,
    core_addr: std::net::SocketAddr,
    device_name: String,
    host_ip: Option<std::net::IpAddr>,
    abort_port: u16,
    lid: u32,
    max_recv_size: u32,
    xid: AtomicU32,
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
        let conn_tmo = connect_timeout.max(Duration::from_millis(300));
        let (addr, _core_port) = if let Some(idx) = host.find(':') {
            let port = host[idx + 1..]
                .parse::<u16>()
                .map_err(|_| TransportError::Io("Invalid port".into()))?;
            let mut addrs = format!("{}:{}", &host[..idx], port)
                .to_socket_addrs()
                .map_err(|e| TransportError::Io(e.to_string()))?;
            (
                addrs
                    .next()
                    .ok_or_else(|| TransportError::Io("No addresses".into()))?,
                port,
            )
        } else {
            let mut pmap_addrs = format!("{}:111", host)
                .to_socket_addrs()
                .map_err(|e| TransportError::Io(e.to_string()))?;
            let pmap_addr = pmap_addrs
                .next()
                .ok_or_else(|| TransportError::Io("No addresses for portmapper".into()))?;

            let mut pmap_stream = TcpStream::connect_timeout(&pmap_addr, conn_tmo)
                .map_err(|e| map_socket_err(e, conn_tmo))?;
            let _ = pmap_stream.set_nodelay(true);

            let mut args = Vec::new();
            args.extend_from_slice(&CORE_PROG.to_be_bytes());
            args.extend_from_slice(&CORE_VERS.to_be_bytes());
            args.extend_from_slice(&6u32.to_be_bytes()); // TCP
            args.extend_from_slice(&0u32.to_be_bytes());

            let reply = send_rpc(
                &mut pmap_stream,
                1,
                PORTMAP_PROG,
                PORTMAP_VERS,
                PORTMAP_GETPORT,
                &args,
                conn_tmo,
            )?;
            if reply.len() < 4 {
                return Err(TransportError::Io("Portmapper reply too short".into()));
            }
            let port = u32::from_be_bytes(reply[0..4].try_into().unwrap());
            if port == 0 {
                return Err(TransportError::Io("Portmapper returned port 0".into()));
            }
            let mut resolved = format!("{}:{}", host, port)
                .to_socket_addrs()
                .map_err(|e| TransportError::Io(e.to_string()))?;
            (
                resolved
                    .next()
                    .ok_or_else(|| TransportError::Io("No VXI-11 core address".into()))?,
                port as u16,
            )
        };

        let mut stream =
            TcpStream::connect_timeout(&addr, conn_tmo).map_err(|e| map_socket_err(e, conn_tmo))?;
        let _ = stream.set_nodelay(true);

        let device = format!("{},{}", interface, pad);
        let mut args = Vec::new();
        args.extend_from_slice(&1u32.to_be_bytes()); // client_id
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_device = false
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout = 0
        args.extend_from_slice(&xdr_string(device.as_bytes()));

        let xid = 2;
        let reply = send_rpc(
            &mut stream,
            xid,
            CORE_PROG,
            CORE_VERS,
            CREATE_LINK,
            &args,
            conn_tmo,
        )?;
        if reply.len() < 16 {
            return Err(TransportError::Io("create_link reply too short".into()));
        }
        let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        if error != 0 {
            return Err(TransportError::Io(format!("create_link error {}", error)));
        }
        let lid = u32::from_be_bytes(reply[4..8].try_into().unwrap());
        let abort_port = u32::from_be_bytes(reply[8..12].try_into().unwrap()) as u16;
        let max_recv_size = u32::from_be_bytes(reply[12..16].try_into().unwrap()).max(1024);

        let target_name = target_name.to_string();
        let host_string = if let Some(idx) = host.find(':') {
            host[..idx].to_string()
        } else {
            host.to_string()
        };
        let endpoint = EndpointConfig::Vxi11Lan {
            host: host_string,
            interface: interface.to_string(),
            pad,
        };

        Ok(Self {
            endpoint,
            target_name,
            gate_mode: WriteGateMode::ReadOnly,
            desync_suspected: false,
            io_broken: false,
            last_tx: String::new(),
            monitor,
            stream,
            core_addr: addr,
            device_name: device,
            host_ip: Some(addr.ip()),
            abort_port,
            lid,
            max_recv_size,
            xid: AtomicU32::new(xid + 1),
        })
    }

    pub fn connect_with_portmapper_port(
        host: &str,
        interface: &str,
        pad: u8,
        pmap_port: u16,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        // Just for tests!
        let mut pmap_addrs = format!("{}:{}", host, pmap_port)
            .to_socket_addrs()
            .map_err(|e| TransportError::Io(e.to_string()))?;
        let pmap_addr = pmap_addrs
            .next()
            .ok_or_else(|| TransportError::Io("No addresses for portmapper".into()))?;

        let mut pmap_stream = TcpStream::connect_timeout(&pmap_addr, Duration::from_secs(5))
            .map_err(|e| TransportError::Io(e.to_string()))?;
        pmap_stream.set_nodelay(true).unwrap();

        let mut args = Vec::new();
        args.extend_from_slice(&CORE_PROG.to_be_bytes());
        args.extend_from_slice(&CORE_VERS.to_be_bytes());
        args.extend_from_slice(&6u32.to_be_bytes()); // TCP
        args.extend_from_slice(&0u32.to_be_bytes());

        let reply = send_rpc(
            &mut pmap_stream,
            1,
            PORTMAP_PROG,
            PORTMAP_VERS,
            PORTMAP_GETPORT,
            &args,
            Duration::from_secs(5),
        )?;
        if reply.len() < 4 {
            return Err(TransportError::Io("Portmapper reply too short".into()));
        }
        let port = u32::from_be_bytes(reply[0..4].try_into().unwrap());
        if port == 0 {
            return Err(TransportError::Io("Portmapper returned port 0".into()));
        }

        let addr = format!("{}:{}", host, port)
            .to_socket_addrs()
            .unwrap()
            .next()
            .unwrap();
        let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5))
            .map_err(|e| TransportError::Io(e.to_string()))?;
        stream.set_nodelay(true).unwrap();

        let device = format!("{},{}", interface, pad);
        let mut args = Vec::new();
        args.extend_from_slice(&1u32.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes());
        args.extend_from_slice(&xdr_string(device.as_bytes()));

        let xid = 2;
        let reply = send_rpc(
            &mut stream,
            xid,
            CORE_PROG,
            CORE_VERS,
            CREATE_LINK,
            &args,
            Duration::from_secs(5),
        )?;
        if reply.len() < 16 {
            return Err(TransportError::Io("create_link reply too short".into()));
        }
        let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        if error != 0 {
            return Err(TransportError::Io(format!("create_link error {}", error)));
        }
        let lid = u32::from_be_bytes(reply[4..8].try_into().unwrap());
        let abort_port = u32::from_be_bytes(reply[8..12].try_into().unwrap()) as u16;
        let max_recv_size = u32::from_be_bytes(reply[12..16].try_into().unwrap()).max(1024);

        let target_name = format!("VXI11_{}_{}", interface, pad);
        let endpoint = EndpointConfig::Vxi11Lan {
            host: host.to_string(),
            interface: interface.to_string(),
            pad,
        };

        Ok(Self {
            endpoint,
            target_name,
            gate_mode: WriteGateMode::ReadOnly,
            desync_suspected: false,
            io_broken: false,
            last_tx: String::new(),
            monitor,
            stream,
            core_addr: addr,
            device_name: device,
            host_ip: Some(addr.ip()),
            abort_port,
            lid,
            max_recv_size,
            xid: AtomicU32::new(xid + 1),
        })
    }

    fn try_device_abort(&self) {
        if let (Some(ip), port) = (self.host_ip, self.abort_port) {
            if port != 0 {
                let abort_addr = std::net::SocketAddr::new(ip, port);
                let abort_tmo = Duration::from_millis(1200);
                if let Ok(mut abort_stream) = TcpStream::connect_timeout(&abort_addr, abort_tmo) {
                    let _ = abort_stream.set_nodelay(true);
                    let xid = self.xid.fetch_add(1, Ordering::SeqCst);
                    let args = self.lid.to_be_bytes();
                    let _ = send_rpc(
                        &mut abort_stream,
                        xid,
                        ABORT_PROG,
                        ABORT_VERS,
                        DEVICE_ABORT,
                        &args,
                        abort_tmo,
                    );
                }
            }
        }
    }

    fn reconnect_link(&mut self) -> Result<(), TransportError> {
        let conn_tmo = Duration::from_secs(5);
        let mut stream = TcpStream::connect_timeout(&self.core_addr, conn_tmo)
            .map_err(|e| map_socket_err(e, conn_tmo))?;
        let _ = stream.set_nodelay(true);

        let mut args = Vec::new();
        args.extend_from_slice(&1u32.to_be_bytes()); // client_id
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_device = false
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout = 0
        args.extend_from_slice(&xdr_string(self.device_name.as_bytes()));

        let xid = self.xid.fetch_add(1, Ordering::SeqCst);
        let reply = send_rpc(
            &mut stream,
            xid,
            CORE_PROG,
            CORE_VERS,
            CREATE_LINK,
            &args,
            conn_tmo,
        )?;
        if reply.len() < 16 {
            return Err(TransportError::Io(
                "create_link reconnect reply too short".into(),
            ));
        }
        let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        if error != 0 {
            return Err(TransportError::Io(format!(
                "create_link reconnect error {}",
                error
            )));
        }
        self.lid = u32::from_be_bytes(reply[4..8].try_into().unwrap());
        self.abort_port = u32::from_be_bytes(reply[8..12].try_into().unwrap()) as u16;
        self.max_recv_size = u32::from_be_bytes(reply[12..16].try_into().unwrap()).max(1024);
        self.stream = stream;
        self.io_broken = false;
        Ok(())
    }

    fn rpc_call(
        &mut self,
        proc: u32,
        args: &[u8],
        socket_timeout: Duration,
    ) -> Result<Vec<u8>, TransportError> {
        let xid = self.xid.fetch_add(1, Ordering::SeqCst);
        match send_rpc(
            &mut self.stream,
            xid,
            CORE_PROG,
            CORE_VERS,
            proc,
            args,
            socket_timeout,
        ) {
            Ok(bytes) => Ok(bytes),
            // Complete RPC reply with PROC_UNAVAIL leaves TCP record framing completely intact.
            Err(err @ TransportError::RpcProcUnavailable(_)) => Err(err),
            Err(err) => {
                self.io_broken = true;
                self.desync_suspected = true;
                Err(err)
            }
        }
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

impl Drop for Vxi11Session {
    fn drop(&mut self) {
        if self.io_broken {
            return;
        }
        let mut args = Vec::new();
        args.extend_from_slice(&self.lid.to_be_bytes());
        let _ = self.rpc_call(DESTROY_LINK, &args, Duration::from_millis(1500));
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
        self.desync_suspected
    }

    fn write(&mut self, cmd: &str, timeout: Duration) -> Result<(), TransportError> {
        let is_emergency = crate::gate::is_emergency_safe_command(cmd);
        if self.desync_suspected && !is_emergency {
            return Err(TransportError::DesyncSuspected);
        }
        if self.desync_suspected && is_emergency {
            let _ = self.clear();
        }
        if let Err(e) = check_gate(cmd, self.gate_mode) {
            self.emit(BusDirection::GateRefused, cmd, Duration::ZERO);
            return Err(e);
        }

        let start = Instant::now();
        let mut wire = cmd.to_string();
        if !wire.is_empty() && !wire.ends_with('\n') {
            wire.push('\n');
        }
        let payload = wire.as_bytes();
        let mut offset = 0;
        let timeout_ms = duration_to_wire_ms(timeout);
        let rpc_tmo = rpc_socket_timeout(timeout);

        if payload.is_empty() {
            let mut args = Vec::new();
            args.extend_from_slice(&self.lid.to_be_bytes());
            args.extend_from_slice(&timeout_ms.to_be_bytes());
            args.extend_from_slice(&0u32.to_be_bytes());
            args.extend_from_slice(&0x08u32.to_be_bytes());
            args.extend_from_slice(&xdr_string(b""));
            let reply = match self.rpc_call(DEVICE_WRITE, &args, rpc_tmo) {
                Ok(r) => r,
                Err(TransportError::Timeout(_)) => {
                    self.emit(BusDirection::Error, cmd, start.elapsed());
                    let _ = self.clear();
                    return Err(TransportError::Timeout(timeout));
                }
                Err(e) => return Err(e),
            };
            if reply.len() < 8 {
                self.emit(BusDirection::Error, cmd, start.elapsed());
                return Err(TransportError::Io("device_write reply too short".into()));
            }
            let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            if error != 0 {
                if error == 15 {
                    self.desync_suspected = true;
                    self.emit(BusDirection::Error, cmd, start.elapsed());
                    let _ = self.clear();
                    return Err(TransportError::Timeout(timeout));
                }
                self.emit(BusDirection::Error, cmd, start.elapsed());
                return Err(TransportError::Io(format!("device_write error {}", error)));
            }
        }

        while offset < payload.len() {
            let chunk_size = std::cmp::min(self.max_recv_size as usize, payload.len() - offset);
            let is_last = offset + chunk_size == payload.len();
            let flags = if is_last { 0x08u32 } else { 0 };

            let mut args = Vec::new();
            args.extend_from_slice(&self.lid.to_be_bytes());
            args.extend_from_slice(&timeout_ms.to_be_bytes()); // io_timeout
            args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
            args.extend_from_slice(&flags.to_be_bytes()); // flags
            args.extend_from_slice(&xdr_string(&payload[offset..offset + chunk_size]));

            let reply = match self.rpc_call(DEVICE_WRITE, &args, rpc_tmo) {
                Ok(r) => r,
                Err(TransportError::Timeout(_)) => {
                    self.emit(BusDirection::Error, cmd, start.elapsed());
                    let _ = self.clear();
                    return Err(TransportError::Timeout(timeout));
                }
                Err(e) => return Err(e),
            };
            if reply.len() < 8 {
                self.emit(BusDirection::Error, cmd, start.elapsed());
                return Err(TransportError::Io("device_write reply too short".into()));
            }
            let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            if error != 0 {
                if error == 15 {
                    self.desync_suspected = true;
                    self.emit(BusDirection::Error, cmd, start.elapsed());
                    let _ = self.clear();
                    return Err(TransportError::Timeout(timeout));
                }
                self.emit(BusDirection::Error, cmd, start.elapsed());
                return Err(TransportError::Io(format!("device_write error {}", error)));
            }

            offset += chunk_size;
        }

        self.last_tx = cmd.trim().to_string();
        self.emit(BusDirection::Tx, cmd, start.elapsed());
        Ok(())
    }

    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }

        let start = Instant::now();
        let mut data_out = Vec::new();
        let timeout_ms = duration_to_wire_ms(timeout);
        let rpc_tmo = rpc_socket_timeout(timeout);

        let use_lf_term = self.target_name.to_ascii_uppercase().contains("3458");
        let (read_flags, term_char) = if use_lf_term {
            (0x80u32, u32::from(b'\n')) // FLAG_TERMCHRSET + LF
        } else {
            (0u32, 0u32)
        };

        let ctx_cmd = if self.last_tx.is_empty() {
            "none".to_string()
        } else {
            self.last_tx.clone()
        };

        const MAX_READ_BYTES: usize = 16 * 1024 * 1024;
        const MAX_CONSECUTIVE_EMPTY_CHUNKS: usize = 8;
        let mut consecutive_empty = 0usize;
        let overall_deadline = start + timeout + Duration::from_secs(2);

        loop {
            if Instant::now() > overall_deadline {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!(
                        "read_to_eoi overall deadline exceeded waiting for reply to `{ctx_cmd}`"
                    ),
                    start.elapsed(),
                );
                let _ = self.clear();
                return Err(TransportError::Timeout(timeout));
            }
            let mut args = Vec::new();
            args.extend_from_slice(&self.lid.to_be_bytes());
            args.extend_from_slice(&self.max_recv_size.to_be_bytes()); // request_size
            args.extend_from_slice(&timeout_ms.to_be_bytes()); // io_timeout
            args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
            args.extend_from_slice(&read_flags.to_be_bytes()); // flags
            args.extend_from_slice(&term_char.to_be_bytes()); // term_char

            let reply = match self.rpc_call(DEVICE_READ, &args, rpc_tmo) {
                Ok(r) => r,
                Err(TransportError::Timeout(_)) => {
                    let elapsed = start.elapsed();
                    let detail = format!(
                        "read_to_eoi socket timeout after {:.2}s waiting for reply to `{ctx_cmd}`",
                        elapsed.as_secs_f64()
                    );
                    self.emit(BusDirection::Error, &detail, elapsed);
                    let _ = self.clear();
                    return Err(TransportError::Timeout(timeout));
                }
                Err(e) => return Err(e),
            };
            if reply.len() < 8 {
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
            let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            if error != 0 {
                let elapsed = start.elapsed();
                if error == 15 {
                    self.desync_suspected = true;
                    let detail = format!(
                        "read_to_eoi timeout after {:.2}s waiting for reply to `{ctx_cmd}`",
                        elapsed.as_secs_f64()
                    );
                    self.emit(BusDirection::Error, &detail, elapsed);
                    let _ = self.clear();
                    return Err(TransportError::Timeout(timeout));
                }
                let detail = format!("device_read error {error} (after TX `{ctx_cmd}`)");
                self.emit(BusDirection::Error, &detail, elapsed);
                return Err(TransportError::Io(format!(
                    "{detail} on {}",
                    self.endpoint.bus_summary()
                )));
            }

            let reason = i32::from_be_bytes(reply[4..8].try_into().unwrap());
            let (chunk, _) = read_xdr_string(&reply, 8)?;
            if data_out.len().saturating_add(chunk.len()) > MAX_READ_BYTES {
                return Err(TransportError::Io(format!(
                    "VXI-11 device_read exceeded maximum response size ({MAX_READ_BYTES} bytes) on {}",
                    self.endpoint.bus_summary()
                )));
            }
            data_out.extend_from_slice(chunk);

            if (reason & 0x04) != 0 || (reason & 0x02) != 0 {
                break;
            }
            if chunk.is_empty() {
                consecutive_empty += 1;
                if consecutive_empty >= MAX_CONSECUTIVE_EMPTY_CHUNKS {
                    self.desync_suspected = true;
                    return Err(TransportError::Io(format!(
                        "VXI-11 device_read returned {consecutive_empty} consecutive empty chunks without EOI on {}",
                        self.endpoint.bus_summary()
                    )));
                }
            } else {
                consecutive_empty = 0;
            }
        }

        let s = String::from_utf8_lossy(&data_out).to_string();
        self.emit(BusDirection::Rx, &s, start.elapsed());
        Ok(data_out)
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        let bytes = self.read_bytes_to_eoi(timeout)?;
        let mut s = String::from_utf8_lossy(&bytes).into_owned();
        while s.ends_with('\r') || s.ends_with('\n') {
            s.pop();
        }
        Ok(s)
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }
        let start = Instant::now();
        let mut args = Vec::new();
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        let stb_io_ms = 15_000u32;
        args.extend_from_slice(&stb_io_ms.to_be_bytes()); // io_timeout (>= 15s for 4808 R8 HV engage)

        let reply = match self.rpc_call(DEVICE_READSTB, &args, Duration::from_secs(18)) {
            Ok(r) => r,
            Err(TransportError::Timeout(_)) => {
                self.emit(BusDirection::Error, "read_stb", start.elapsed());
                let _ = self.clear();
                return Err(TransportError::Timeout(Duration::from_secs(15)));
            }
            Err(e) => return Err(e),
        };
        if reply.len() < 8 {
            self.emit(BusDirection::Error, "read_stb", start.elapsed());
            return Err(TransportError::Io("device_readstb reply too short".into()));
        }
        let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        if error != 0 {
            if error == 15 {
                self.desync_suspected = true;
                self.emit(BusDirection::Error, "read_stb", start.elapsed());
                let _ = self.clear();
                return Err(TransportError::Timeout(Duration::from_secs(15)));
            }
            self.emit(BusDirection::Error, "read_stb", start.elapsed());
            return Err(TransportError::Io(format!(
                "device_readstb error {}",
                error
            )));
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
        let start = Instant::now();
        self.try_device_abort();

        if self.io_broken {
            if let Err(err) = self.reconnect_link() {
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!("clear reconnect failed: {err}"),
                    start.elapsed(),
                );
                return Err(err);
            }
        }

        let mut args = Vec::new();
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        args.extend_from_slice(&5000u32.to_be_bytes()); // io_timeout

        let reply = match self.rpc_call(DEVICE_CLEAR, &args, Duration::from_secs(7)) {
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
        let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
        if error != 0 {
            self.desync_suspected = true;
            self.emit(BusDirection::Error, "clear", start.elapsed());
            return Err(TransportError::Io(format!("device_clear error {}", error)));
        }

        self.desync_suspected = false;
        self.emit(BusDirection::Clear, "DCL / Clear", start.elapsed());
        Ok(())
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        let mut args = Vec::new();
        args.extend_from_slice(&self.lid.to_be_bytes());
        args.extend_from_slice(&0u32.to_be_bytes()); // flags
        args.extend_from_slice(&0u32.to_be_bytes()); // lock_timeout
        args.extend_from_slice(&3000u32.to_be_bytes()); // io_timeout

        let reply = match self.rpc_call(DEVICE_LOCAL, &args, Duration::from_secs(4)) {
            Ok(r) => r,
            Err(TransportError::RpcProcUnavailable(_)) => {
                self.emit(
                    BusDirection::Local,
                    "GTL (unsupported by gateway)",
                    start.elapsed(),
                );
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if reply.len() >= 4 {
            let error = i32::from_be_bytes(reply[0..4].try_into().unwrap());
            // VXI-11 error 8 == "operation not supported"; ignore cleanly if gateway omits GTL.
            if error != 0 && error != 8 {
                self.emit(BusDirection::Error, "go_local", start.elapsed());
                return Err(TransportError::Io(format!("device_local error {}", error)));
            }
        }
        self.emit(BusDirection::Local, "GTL", start.elapsed());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    fn make_rpc_reply(xid: u32, payload: &[u8]) -> Vec<u8> {
        let mut reply = Vec::new();
        reply.extend_from_slice(&xid.to_be_bytes());
        reply.extend_from_slice(&1u32.to_be_bytes()); // REPLY
        reply.extend_from_slice(&0u32.to_be_bytes()); // MSG_ACCEPTED
        reply.extend_from_slice(&0u32.to_be_bytes()); // AUTH_NULL
        reply.extend_from_slice(&0u32.to_be_bytes());
        reply.extend_from_slice(&0u32.to_be_bytes()); // SUCCESS
        reply.extend_from_slice(payload);

        let header = 0x8000_0000u32 | (reply.len() as u32);
        let mut frame = Vec::new();
        frame.extend_from_slice(&header.to_be_bytes());
        frame.extend_from_slice(&reply);
        frame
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
                        // check flags == 0x08 on single chunk
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes()); // error
                        p.extend_from_slice(&0u32.to_be_bytes()); // size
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
                            // recovered read after automatic DEVICE_CLEAR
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

        // Timeout (`error == 15`) automatically sends `DEVICE_CLEAR` right away and recovers the session!
        while rx.try_recv().is_ok() {}
        let res = session.read_to_eoi(Duration::from_millis(100));
        assert!(matches!(res, Err(TransportError::Timeout(_))));
        assert_eq!(
            clear_count.load(Ordering::SeqCst),
            1,
            "VXI-11 timeout must immediately send DEVICE_CLEAR"
        );
        assert!(!session.is_desync_suspected());

        let mut dirs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            dirs.push(ev.direction);
        }
        assert_eq!(dirs, vec![BusDirection::Error, BusDirection::Clear]);

        // Subsequent query succeeds immediately without requiring manual clear()
        let recovered = session.query("*IDN?", Duration::from_millis(100)).unwrap();
        assert_eq!(recovered, "FLUKE,5720A,0000100,1.4");

        // Drop sends destroy_link implicitly
    }

    #[test]
    fn vxi11_u32_max_timeout_conversion_and_abort_plus_clear_recovery() {
        // 1. Verify u32::MAX (4,294,967,295 ms) wire conversion and saturating RPC timeout
        let max_u32_dur = Duration::from_millis(u32::MAX as u64);
        assert_eq!(duration_to_wire_ms(max_u32_dur), u32::MAX);
        assert_eq!(
            duration_to_wire_ms(Duration::from_secs(5_000_000)),
            u32::MAX
        );
        assert_eq!(
            rpc_socket_timeout(max_u32_dur),
            Duration::from_millis(u32::MAX as u64 + 2_000)
        );
        assert_eq!(rpc_socket_timeout(Duration::MAX), Duration::MAX);

        // 2. Verify timeout (`error == 15`) with active abort channel triggers `DEVICE_ABORT` + `DEVICE_CLEAR` + recovery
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
                        let mut p = Vec::new();
                        p.extend_from_slice(&0u32.to_be_bytes());
                        p.extend_from_slice(&0u32.to_be_bytes());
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

        // Pass `u32::MAX` ms timeout across the wire without truncation
        sess.write("*IDN?", max_u32_dur).unwrap();
        assert_eq!(seen_write_tmo.load(Ordering::SeqCst), u32::MAX);

        // First read times out -> auto-aborts + auto-clears -> second query succeeds cleanly
        assert!(matches!(
            sess.read_to_eoi(Duration::from_millis(100)),
            Err(TransportError::Timeout(_))
        ));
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
}
