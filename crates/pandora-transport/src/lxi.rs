//! Pure-Rust native Network LXI Raw TCP SCPI socket transport (`port 5025`).
//!
//! ## Protocol Limits on Post-Timeout Late Replies
//!
//! Raw TCP SCPI sockets (port 5025) have **no** out-of-band IEEE-488.2 Device Clear (`DCL`)
//! and **no** IEEE-488.2 Status Byte (`read_stb` / MAV bit `0x10`). After a read timeout,
//! `LxiRawSession` refuses subsequent queries until `clear()` is called; `clear()` closes and
//! reconnects the TCP socket and drains any immediately flushed bytes for up to 150 ms of quiet
//! time (750 ms maximum), and every `write()` drains any unread bytes already sitting in the
//! socket receive buffer before transmitting. However, if a non-standard instrument shares a
//! single reply queue across all TCP connections and emits a late reply *after* the reconnect
//! quiet window has elapsed, raw TCP provides no protocol signal to distinguish that late reply
//! from the response to a subsequent query. For instruments exhibiting that behaviour, prefer
//! VXI-11 or GPIB (Prologix) where IEEE-488.2 `DCL` and `read_stb()` MAV (`0x10`) are available.

use crate::gate::{check_gate, is_emergency_safe_command};
use crate::journal::BusMonitor;
use crate::{BusDirection, BusEvent, EndpointConfig, GpibSession, TransportError, WriteGateMode};
use serde::{Deserialize, Serialize};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

/// Default TCP port for LXI Raw Socket SCPI instruments (IEEE / LXI standard raw socket).
pub const DEFAULT_LXI_RAW_PORT: u16 = 5025;

/// Maximum response payload buffered for a single LXI Raw TCP read before aborting.
const MAX_LXI_READ_BYTES: usize = 16 * 1024 * 1024;

/// Maximum bytes drained from a TCP stream during `clear()` resynchronization.
const MAX_CLEAR_DRAIN_BYTES: usize = 256 * 1024;

/// Line terminator used by an LXI Raw TCP SCPI socket (`\n` default or `\r\n`).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LxiTerminator {
    #[default]
    Lf,
    CrLf,
}

impl LxiTerminator {
    pub const ALL: [Self; 2] = [Self::Lf, Self::CrLf];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    pub const fn as_bytes(self) -> &'static [u8] {
        self.as_str().as_bytes()
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CR+LF",
        }
    }

    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Lf => "LF (\\n)",
            Self::CrLf => "CR+LF (\\r\\n)",
        }
    }
}

fn map_socket_err(err: std::io::Error, timeout: Duration) -> TransportError {
    if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) {
        TransportError::Timeout(timeout)
    } else {
        TransportError::Io(err.to_string())
    }
}

fn resolve_lxi_addrs(
    host: &str,
    port: u16,
) -> Result<(String, u16, Vec<SocketAddr>), TransportError> {
    let raw_host = host.trim();
    if raw_host.is_empty() {
        return Err(TransportError::Io(
            "LXI raw TCP host must not be empty".into(),
        ));
    }
    if port == 0 {
        return Err(TransportError::Io(
            "LXI raw TCP port must be 1..=65535".into(),
        ));
    }
    let clean_host = raw_host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(raw_host);
    let addrs: Vec<SocketAddr> = (clean_host, port)
        .to_socket_addrs()
        .map_err(|e| {
            TransportError::Io(format!(
                "LXI DNS/address error for `{clean_host}:{port}`: {e}"
            ))
        })?
        .collect();
    if addrs.is_empty() {
        return Err(TransportError::Io(format!(
            "No socket address resolved for `{clean_host}:{port}`"
        )));
    }
    Ok((clean_host.to_string(), port, addrs))
}

fn connect_with_addrs(
    addrs: &[SocketAddr],
    timeout: Duration,
) -> Result<(TcpStream, SocketAddr), TransportError> {
    let eff_tmo = timeout.max(Duration::from_millis(50));
    let start = Instant::now();
    let mut last_err = None;
    for &addr in addrs {
        let elapsed = start.elapsed();
        let rem = eff_tmo
            .saturating_sub(elapsed)
            .max(Duration::from_millis(20));
        match TcpStream::connect_timeout(&addr, rem) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok((stream, addr));
            }
            Err(e) => {
                last_err = Some(map_socket_err(e, eff_tmo));
            }
        }
    }
    Err(last_err.unwrap_or_else(|| TransportError::Io("LXI raw TCP connect failed".into())))
}

/// Pure-Rust `GpibSession` over a raw LXI TCP SCPI socket (default port `5025`).
pub struct LxiRawSession {
    endpoint: EndpointConfig,
    target_name: String,
    gate_mode: WriteGateMode,
    desync_suspected: bool,
    io_broken: bool,
    last_tx: String,
    monitor: BusMonitor,
    stream: Option<TcpStream>,
    peer_addr: SocketAddr,
    host: String,
    port: u16,
    terminator: LxiTerminator,
    io_timeout: Duration,
    rx_buf: Vec<u8>,
}

impl LxiRawSession {
    pub fn new(
        host: &str,
        port: u16,
        terminator: LxiTerminator,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let target = format!("LXI_RAW_{host}_{port}");
        Self::new_for_target(&target, host, port, terminator, monitor)
    }

    pub fn new_for_target(
        target_name: &str,
        host: &str,
        port: u16,
        terminator: LxiTerminator,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        Self::new_for_target_with_timeout(
            target_name,
            host,
            port,
            terminator,
            Duration::from_secs(5),
            monitor,
        )
    }

    pub fn new_for_target_with_timeout(
        target_name: &str,
        host: &str,
        port: u16,
        terminator: LxiTerminator,
        connect_timeout: Duration,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let eff_port = if port == 0 {
            DEFAULT_LXI_RAW_PORT
        } else {
            port
        };
        let (clean_host, resolved_port, addrs) = resolve_lxi_addrs(host, eff_port)?;
        let (stream, peer_addr) = connect_with_addrs(&addrs, connect_timeout)?;
        let endpoint = EndpointConfig::LxiRaw {
            host: clean_host.clone(),
            port: resolved_port,
            terminator,
        };
        Ok(Self {
            endpoint,
            target_name: target_name.to_string(),
            gate_mode: WriteGateMode::ReadOnly,
            desync_suspected: false,
            io_broken: false,
            last_tx: String::new(),
            monitor,
            stream: Some(stream),
            peer_addr,
            host: clean_host,
            port: resolved_port,
            terminator,
            io_timeout: connect_timeout.max(Duration::from_millis(100)),
            rx_buf: Vec::with_capacity(256),
        })
    }

    fn emit(&self, dir: BusDirection, payload: &str, elapsed: Duration) {
        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: chrono::Utc::now(),
            backend: "lxi_raw".into(),
            target: self.target_name.clone(),
            direction: dir,
            payload: payload.to_string(),
            eoi: matches!(
                dir,
                BusDirection::Tx | BusDirection::Rx | BusDirection::Spoll
            ),
            stb: None,
            elapsed_us: elapsed.as_micros() as u64,
        });
    }

    fn stream_mut(&mut self) -> Result<&mut TcpStream, TransportError> {
        self.stream.as_mut().ok_or_else(|| {
            TransportError::Io(format!(
                "LXI raw TCP link closed on {}",
                self.endpoint.bus_summary()
            ))
        })
    }

    fn reconnect(&mut self, timeout: Duration) -> Result<(), TransportError> {
        // Close and drop the old TCP socket BEFORE opening a fresh connection so:
        // 1. Any late/in-flight reply on the previous socket is discarded by the OS and
        //    can never be delivered to a subsequent query.
        // 2. Single-client LXI instruments (port 5025) release the old slot before accept.
        if let Some(old) = self.stream.take() {
            let _ = old.shutdown(Shutdown::Both);
            drop(old);
        }
        let addrs = match resolve_lxi_addrs(&self.host, self.port) {
            Ok((_, _, resolved)) => resolved,
            Err(_) => vec![self.peer_addr],
        };
        let deadline = Instant::now() + timeout.max(Duration::from_millis(50));
        loop {
            let rem = deadline
                .checked_duration_since(Instant::now())
                .unwrap_or(Duration::from_millis(20));
            match connect_with_addrs(&addrs, rem) {
                Ok((mut stream, peer_addr)) => {
                    // Drain any queued/late bytes that an instrument with a shared cross-connection
                    // reply queue flushes onto the newly accepted socket.
                    let drain_slice = Duration::from_millis(15);
                    let quiet_target = Duration::from_millis(150);
                    let max_drain = Duration::from_millis(750);
                    let _ = stream.set_read_timeout(Some(drain_slice));
                    let mut drain_buf = [0u8; 4096];
                    let drain_start = Instant::now();
                    let mut quiet_since: Option<Instant> = None;
                    let mut total_drained = 0usize;
                    while drain_start.elapsed() < max_drain {
                        match stream.read(&mut drain_buf) {
                            Ok(0) => break,
                            Ok(n) => {
                                quiet_since = None;
                                total_drained += n;
                                if total_drained >= MAX_CLEAR_DRAIN_BYTES {
                                    break;
                                }
                            }
                            Err(e)
                                if matches!(
                                    e.kind(),
                                    ErrorKind::WouldBlock | ErrorKind::TimedOut
                                ) =>
                            {
                                let since = quiet_since.get_or_insert_with(Instant::now);
                                if since.elapsed() >= quiet_target {
                                    break;
                                }
                            }
                            Err(_) => break,
                        }
                    }
                    self.stream = Some(stream);
                    self.peer_addr = peer_addr;
                    self.rx_buf.clear();
                    self.io_broken = false;
                    return Ok(());
                }
                Err(e) => {
                    if Instant::now() >= deadline {
                        self.io_broken = true;
                        return Err(e);
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
        }
    }

    /// Searches `self.rx_buf` starting at `scan_from` for a line feed terminator (`\n`,
    /// accepting both `\r\n` and bare `\n` per IEEE 488.2 §7.5 regardless of TX terminator)
    /// and drains one complete line in O(new bytes).
    fn take_terminated_line_from(&mut self, scan_from: usize) -> Option<Vec<u8>> {
        let start = scan_from.min(self.rx_buf.len());
        let rel = self.rx_buf[start..].iter().position(|&b| b == b'\n')?;
        let pos = start + rel;
        let line: Vec<u8> = self.rx_buf.drain(..=pos).collect();
        Some(line)
    }

    /// Discards any leftover unread response bytes in `self.rx_buf` or the OS TCP receive
    /// buffer before sending a new command so multi-line or late replies cannot shift
    /// subsequent queries.
    fn drain_unread_before_write(&mut self) -> Result<(), TransportError> {
        self.rx_buf.clear();
        let Some(stream) = self.stream.as_mut() else {
            return Ok(());
        };
        if stream.set_nonblocking(true).is_err() {
            return Ok(());
        }
        let mut buf = [0u8; 4096];
        let mut drained = 0usize;
        let mut err_out: Option<TransportError> = None;
        loop {
            match stream.read(&mut buf) {
                Ok(0) => {
                    err_out = Some(TransportError::Io(format!(
                        "LXI raw TCP peer disconnected (EOF) on {}",
                        self.endpoint.bus_summary()
                    )));
                    break;
                }
                Ok(n) => {
                    drained += n;
                    if drained >= MAX_CLEAR_DRAIN_BYTES {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    err_out = Some(TransportError::Io(format!(
                        "LXI raw TCP pre-write drain error on {}: {e}",
                        self.endpoint.bus_summary()
                    )));
                    break;
                }
            }
        }
        let _ = stream.set_nonblocking(false);
        if let Some(err) = err_out {
            self.io_broken = true;
            self.desync_suspected = true;
            return Err(err);
        }
        Ok(())
    }

    /// Searches `self.rx_buf` from the beginning for the configured line terminator.
    fn take_terminated_line(&mut self) -> Option<Vec<u8>> {
        self.take_terminated_line_from(0)
    }

    /// Inspects the leading bytes of `self.rx_buf` for an IEEE 488.2 §7.7.6.2 definite-length
    /// arbitrary block response header (`#<d><len>` where `d` is `'1'..='9'` and `<len>` is
    /// `d` ASCII decimal digits).
    ///
    /// Note: `#0...` is an IEEE 488.2 §7.7.6.3 indefinite-length block, which is terminated by
    /// NL (`\n`) and therefore uses normal line-terminated framing (`NotABlock`).
    fn inspect_definite_block_header(&self) -> BlockHeaderState {
        let buf = &self.rx_buf;
        if buf.is_empty() || buf[0] != b'#' {
            return BlockHeaderState::NotABlock;
        }
        if buf.len() < 2 {
            return BlockHeaderState::NeedMoreHeaderBytes;
        }
        let digit_count_byte = buf[1];
        if !(b'1'..=b'9').contains(&digit_count_byte) {
            return BlockHeaderState::NotABlock;
        }
        let n_digits = (digit_count_byte - b'0') as usize;
        let header_len = 2 + n_digits;
        let available_len_digits = buf.len().min(header_len);
        if !buf[2..available_len_digits].iter().all(u8::is_ascii_digit) {
            return BlockHeaderState::NotABlock;
        }
        if buf.len() < header_len {
            return BlockHeaderState::NeedMoreHeaderBytes;
        }
        let Ok(len_str) = std::str::from_utf8(&buf[2..header_len]) else {
            return BlockHeaderState::NotABlock;
        };
        let Ok(payload_len) = len_str.parse::<usize>() else {
            return BlockHeaderState::TooLarge {
                declared_total: usize::MAX,
            };
        };
        match header_len.checked_add(payload_len) {
            Some(total_block_len) if total_block_len <= MAX_LXI_READ_BYTES => {
                BlockHeaderState::Definite {
                    header_len,
                    payload_len,
                    total_block_len,
                }
            }
            Some(declared_total) => BlockHeaderState::TooLarge { declared_total },
            None => BlockHeaderState::TooLarge {
                declared_total: usize::MAX,
            },
        }
    }

    /// Probes briefly for an optional trailing `\n` or `\r\n` response terminator immediately
    /// after all `total_block_len` bytes of a definite-length block have arrived, so a split-write
    /// terminator is consumed instead of leaking into the next query, while a peer that sends no
    /// trailing terminator returns cleanly without timing out.
    fn drain_definite_block(
        &mut self,
        header_len: usize,
        payload_len: usize,
        total_block_len: usize,
        deadline: Instant,
    ) -> Vec<u8> {
        if self.rx_buf.len() == total_block_len {
            if let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                let probe_tmo = rem
                    .min(Duration::from_millis(20))
                    .max(Duration::from_millis(1));
                if let Some(stream) = self.stream.as_mut() {
                    if stream.set_read_timeout(Some(probe_tmo)).is_ok() {
                        let mut tail = [0u8; 2];
                        if let Ok(n) = stream.read(&mut tail) {
                            if n > 0 {
                                self.rx_buf.extend_from_slice(&tail[..n]);
                            }
                        }
                    }
                }
            }
        }
        // If we got `\r` as the lone trailing byte on a CrLf link, check briefly for `\n`.
        if self.rx_buf.len() == total_block_len + 1
            && self.rx_buf[total_block_len] == b'\r'
            && self.terminator == LxiTerminator::CrLf
        {
            if let Some(rem) = deadline.checked_duration_since(Instant::now()) {
                let probe_tmo = rem
                    .min(Duration::from_millis(10))
                    .max(Duration::from_millis(1));
                if let Some(stream) = self.stream.as_mut() {
                    if stream.set_read_timeout(Some(probe_tmo)).is_ok() {
                        let mut tail = [0u8; 1];
                        if let Ok(1) = stream.read(&mut tail) {
                            self.rx_buf.push(tail[0]);
                        }
                    }
                }
            }
        }

        let after = &self.rx_buf[total_block_len..];
        let term_len = if after.starts_with(b"\r\n") {
            2
        } else if after.starts_with(b"\n") {
            1
        } else {
            0
        };
        let drain_len = total_block_len + term_len;
        let frame: Vec<u8> = self.rx_buf.drain(..drain_len).collect();
        let _ = (header_len, payload_len);
        frame
    }

    fn emit_rx_frame(&self, frame: &[u8], is_binary_block: bool, elapsed: Duration) {
        if is_binary_block {
            self.emit(
                BusDirection::Rx,
                &format!("[IEEE 488.2 definite block: {} bytes]", frame.len()),
                elapsed,
            );
        } else {
            let mut s = String::from_utf8_lossy(frame).into_owned();
            while s.ends_with('\r') || s.ends_with('\n') {
                s.pop();
            }
            self.emit(BusDirection::Rx, &s, elapsed);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockHeaderState {
    NotABlock,
    NeedMoreHeaderBytes,
    Definite {
        header_len: usize,
        payload_len: usize,
        total_block_len: usize,
    },
    TooLarge {
        declared_total: usize,
    },
}

impl GpibSession for LxiRawSession {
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

    fn set_io_timeout(&mut self, timeout: Duration) {
        self.io_timeout = timeout.max(Duration::from_millis(100));
    }

    fn is_desync_suspected(&self) -> bool {
        self.desync_suspected
    }

    fn write(&mut self, cmd: &str, timeout: Duration) -> Result<(), TransportError> {
        let is_emergency = is_emergency_safe_command(cmd);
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
        if self.io_broken {
            self.desync_suspected = true;
            let msg = format!(
                "LXI raw TCP link closed on {} before `{cmd}`",
                self.endpoint.bus_summary()
            );
            self.emit(BusDirection::Error, &msg, Duration::ZERO);
            return Err(TransportError::Io(msg));
        }

        let start = Instant::now();
        if let Err(err) = self.drain_unread_before_write() {
            self.emit(
                BusDirection::Error,
                &format!("pre-write drain failed: {err}"),
                start.elapsed(),
            );
            return Err(err);
        }
        let trimmed = cmd.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            return Ok(());
        }
        let mut wire = String::with_capacity(trimmed.len() + 2);
        wire.push_str(trimmed);
        wire.push_str(self.terminator.as_str());

        let eff_tmo = timeout.max(Duration::from_millis(1));
        let stream = match self.stream_mut() {
            Ok(s) => s,
            Err(e) => {
                self.io_broken = true;
                self.desync_suspected = true;
                return Err(e);
            }
        };
        if let Err(e) = stream.set_write_timeout(Some(eff_tmo)) {
            self.io_broken = true;
            self.desync_suspected = true;
            let msg = format!("set_write_timeout failed: {e}");
            self.emit(BusDirection::Error, &msg, start.elapsed());
            return Err(TransportError::Io(msg));
        }

        if let Err(err) = stream
            .write_all(wire.as_bytes())
            .and_then(|()| stream.flush())
        {
            let elapsed = start.elapsed();
            self.io_broken = true;
            self.desync_suspected = true;
            let mapped = map_socket_err(err, timeout);
            self.emit(
                BusDirection::Error,
                &format!("write `{trimmed}` failed: {mapped}"),
                elapsed,
            );
            return Err(mapped);
        }

        self.last_tx = trimmed.to_string();
        self.emit(BusDirection::Tx, trimmed, start.elapsed());
        Ok(())
    }

    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }
        if self.io_broken {
            self.desync_suspected = true;
            return Err(TransportError::Io(format!(
                "LXI raw TCP link closed on {}",
                self.endpoint.bus_summary()
            )));
        }

        let start = Instant::now();
        let ctx_cmd = if self.last_tx.is_empty() {
            "none".to_string()
        } else {
            self.last_tx.clone()
        };

        let eff_tmo = timeout.max(Duration::from_millis(1));
        let deadline = start + eff_tmo;

        match self.inspect_definite_block_header() {
            BlockHeaderState::NotABlock => {
                if let Some(line) = self.take_terminated_line() {
                    self.emit_rx_frame(&line, false, start.elapsed());
                    return Ok(line);
                }
            }
            BlockHeaderState::Definite {
                header_len,
                payload_len,
                total_block_len,
            } if self.rx_buf.len() >= total_block_len => {
                let frame =
                    self.drain_definite_block(header_len, payload_len, total_block_len, deadline);
                self.emit_rx_frame(&frame, true, start.elapsed());
                return Ok(frame);
            }
            BlockHeaderState::TooLarge { declared_total } => {
                self.rx_buf.clear();
                self.io_broken = true;
                self.desync_suspected = true;
                let detail = format!(
                    "LXI raw TCP definite-length block ({declared_total} bytes) exceeds maximum response size ({MAX_LXI_READ_BYTES} bytes) after `{ctx_cmd}`"
                );
                self.emit(BusDirection::Error, &detail, start.elapsed());
                return Err(TransportError::Io(format!(
                    "{detail} on {}",
                    self.endpoint.bus_summary()
                )));
            }
            BlockHeaderState::NeedMoreHeaderBytes | BlockHeaderState::Definite { .. } => {}
        }

        let mut tmp = vec![0u8; 65_536];
        let mut line_scan_from = 0usize;

        loop {
            let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                let elapsed = start.elapsed();
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!(
                        "read_to_eoi timeout after {:.2}s waiting for reply to `{ctx_cmd}`",
                        elapsed.as_secs_f64()
                    ),
                    elapsed,
                );
                return Err(TransportError::Timeout(timeout));
            };

            let read_res = {
                let stream = match self.stream_mut() {
                    Ok(s) => s,
                    Err(e) => {
                        self.io_broken = true;
                        self.desync_suspected = true;
                        return Err(e);
                    }
                };
                if let Err(e) = stream.set_read_timeout(Some(rem.max(Duration::from_millis(1)))) {
                    self.io_broken = true;
                    self.desync_suspected = true;
                    let msg = format!("set_read_timeout failed: {e}");
                    self.emit(BusDirection::Error, &msg, start.elapsed());
                    return Err(TransportError::Io(msg));
                }
                stream.read(&mut tmp)
            };

            match read_res {
                Ok(0) => {
                    let elapsed = start.elapsed();
                    self.io_broken = true;
                    self.desync_suspected = true;
                    let detail = format!(
                        "LXI raw TCP peer disconnected (EOF) waiting for reply to `{ctx_cmd}`"
                    );
                    self.emit(BusDirection::Error, &detail, elapsed);
                    return Err(TransportError::Io(format!(
                        "{detail} on {}",
                        self.endpoint.bus_summary()
                    )));
                }
                Ok(n) => {
                    if self.rx_buf.len().saturating_add(n) > MAX_LXI_READ_BYTES {
                        self.rx_buf.clear();
                        self.io_broken = true;
                        self.desync_suspected = true;
                        let detail = format!(
                            "LXI raw TCP read exceeded maximum response size ({MAX_LXI_READ_BYTES} bytes) after `{ctx_cmd}`"
                        );
                        self.emit(BusDirection::Error, &detail, start.elapsed());
                        return Err(TransportError::Io(format!(
                            "{detail} on {}",
                            self.endpoint.bus_summary()
                        )));
                    }
                    self.rx_buf.extend_from_slice(&tmp[..n]);

                    match self.inspect_definite_block_header() {
                        BlockHeaderState::NotABlock => {
                            if let Some(line) = self.take_terminated_line_from(line_scan_from) {
                                self.emit_rx_frame(&line, false, start.elapsed());
                                return Ok(line);
                            }
                            line_scan_from = self.rx_buf.len();
                        }
                        BlockHeaderState::NeedMoreHeaderBytes => {}
                        BlockHeaderState::Definite {
                            header_len,
                            payload_len,
                            total_block_len,
                        } => {
                            if self.rx_buf.len() >= total_block_len {
                                let frame = self.drain_definite_block(
                                    header_len,
                                    payload_len,
                                    total_block_len,
                                    deadline,
                                );
                                self.emit_rx_frame(&frame, true, start.elapsed());
                                return Ok(frame);
                            }
                        }
                        BlockHeaderState::TooLarge { declared_total } => {
                            self.rx_buf.clear();
                            self.io_broken = true;
                            self.desync_suspected = true;
                            let detail = format!(
                                "LXI raw TCP definite-length block ({declared_total} bytes) exceeds maximum response size ({MAX_LXI_READ_BYTES} bytes) after `{ctx_cmd}`"
                            );
                            self.emit(BusDirection::Error, &detail, start.elapsed());
                            return Err(TransportError::Io(format!(
                                "{detail} on {}",
                                self.endpoint.bus_summary()
                            )));
                        }
                    }
                }
                Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    let elapsed = start.elapsed();
                    if Instant::now() >= deadline {
                        self.desync_suspected = true;
                        self.emit(
                            BusDirection::Error,
                            &format!(
                                "read_to_eoi socket timeout after {:.2}s waiting for reply to `{ctx_cmd}`",
                                elapsed.as_secs_f64()
                            ),
                            elapsed,
                        );
                        return Err(TransportError::Timeout(timeout));
                    }
                }
                Err(err) => {
                    let elapsed = start.elapsed();
                    self.io_broken = true;
                    self.desync_suspected = true;
                    let detail = format!("read_to_eoi I/O error after `{ctx_cmd}`: {err}");
                    self.emit(BusDirection::Error, &detail, elapsed);
                    return Err(TransportError::Io(format!(
                        "{detail} on {}",
                        self.endpoint.bus_summary()
                    )));
                }
            }
        }
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        let bytes = self.read_bytes_to_eoi(timeout)?;
        let mut s = String::from_utf8_lossy(&bytes).into_owned();
        while s.ends_with('\r') || s.ends_with('\n') {
            s.pop();
        }
        Ok(s)
    }

    /// Raw LXI TCP port 5025 sockets have no out-of-band IEEE-488.1 serial poll channel.
    /// Reports an error instead of fabricating a zero status byte so callers testing status
    /// bits are never misled.
    fn read_stb(&mut self) -> Result<u8, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }
        if self.io_broken {
            self.desync_suspected = true;
            return Err(TransportError::Io(format!(
                "LXI raw TCP link closed on {}",
                self.endpoint.bus_summary()
            )));
        }
        let msg = "LXI raw TCP socket does not support IEEE-488 serial poll (read_stb)";
        self.emit(BusDirection::Error, msg, Duration::ZERO);
        Err(TransportError::Io(msg.into()))
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        self.rx_buf.clear();

        if self.io_broken || self.desync_suspected {
            // Raw LXI TCP (port 5025) has no out-of-band IEEE-488 Device Clear.
            // After a timeout or I/O fault, a late reply to the earlier query may still
            // be in flight on the old socket; closing and reconnecting guarantees it can
            // never be delivered to a subsequent query.
            if let Err(err) = self.reconnect(self.io_timeout) {
                self.io_broken = true;
                self.desync_suspected = true;
                self.emit(
                    BusDirection::Error,
                    &format!("clear reconnect failed: {err}"),
                    start.elapsed(),
                );
                return Err(err);
            }
        } else {
            let mut need_reconnect = false;
            if let Some(stream) = self.stream.as_mut() {
                if stream.set_nonblocking(true).is_ok() {
                    let mut drain_buf = [0u8; 4096];
                    let mut drained = 0usize;
                    loop {
                        match stream.read(&mut drain_buf) {
                            Ok(0) => {
                                need_reconnect = true;
                                break;
                            }
                            Ok(n) => {
                                drained += n;
                                if drained >= MAX_CLEAR_DRAIN_BYTES {
                                    need_reconnect = true;
                                    break;
                                }
                            }
                            Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                            Err(_) => {
                                need_reconnect = true;
                                break;
                            }
                        }
                    }
                    let _ = stream.set_nonblocking(false);
                } else {
                    need_reconnect = true;
                }
            } else {
                need_reconnect = true;
            }

            if need_reconnect {
                if let Err(err) = self.reconnect(self.io_timeout) {
                    self.io_broken = true;
                    self.desync_suspected = true;
                    self.emit(
                        BusDirection::Error,
                        &format!("clear reconnect failed: {err}"),
                        start.elapsed(),
                    );
                    return Err(err);
                }
            }
        }

        self.desync_suspected = false;
        self.emit(
            BusDirection::Clear,
            "Clear / Resync (LXI Raw TCP)",
            start.elapsed(),
        );
        Ok(())
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let msg = "LXI raw TCP socket does not support IEEE-488 go-to-local (GTL)";
        self.emit(BusDirection::Error, msg, Duration::ZERO);
        Err(TransportError::Io(msg.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use std::thread;

    #[test]
    fn lxi_raw_write_query_lf_and_crlf_terminators() {
        for (term, expected_suffix) in [(LxiTerminator::Lf, "\n"), (LxiTerminator::CrLf, "\r\n")] {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            let seen_raw = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
            let seen_srv = seen_raw.clone();

            let handle = thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                for _ in 0..2 {
                    let mut line = String::new();
                    let n = reader.read_line(&mut line).unwrap();
                    if n == 0 {
                        break;
                    }
                    seen_srv.lock().push(line.clone());
                    let trimmed = line.trim_end_matches(['\r', '\n']);
                    if trimmed == "*IDN?" {
                        let reply = format!("KEYSIGHT,34465A,MY59000001,A.02.17{expected_suffix}");
                        stream.write_all(reply.as_bytes()).unwrap();
                        stream.flush().unwrap();
                    } else if trimmed == "MEAS?" {
                        let reply = format!("+1.00000123E+01{expected_suffix}");
                        stream.write_all(reply.as_bytes()).unwrap();
                        stream.flush().unwrap();
                    }
                }
            });

            let monitor = BusMonitor::new();
            let rx = monitor.subscribe();
            let mut sess = LxiRawSession::new_for_target_with_timeout(
                "34465A_LXI",
                "127.0.0.1",
                port,
                term,
                Duration::from_secs(2),
                monitor,
            )
            .unwrap();

            let idn = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
            assert_eq!(idn, "KEYSIGHT,34465A,MY59000001,A.02.17");

            sess.write("MEAS?", Duration::from_secs(1)).unwrap();
            let val = sess.read_to_eoi(Duration::from_secs(1)).unwrap();
            assert_eq!(val, "+1.00000123E+01");
            assert!(sess.read_stb().is_err());
            assert!(sess.go_local().is_err());
            assert!(!sess.is_desync_suspected());

            let recorded = seen_raw.lock().clone();
            assert_eq!(
                recorded,
                vec![
                    format!("*IDN?{expected_suffix}"),
                    format!("MEAS?{expected_suffix}")
                ]
            );

            let mut dirs = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                dirs.push(ev.direction);
            }
            assert!(dirs.contains(&BusDirection::Tx));
            assert!(dirs.contains(&BusDirection::Rx));

            drop(sess);
            handle.join().unwrap();
        }
    }

    #[test]
    fn lxi_raw_enforces_write_gate_before_sending() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let rx_bytes = Arc::new(AtomicUsize::new(0));
        let rx_srv = rx_bytes.clone();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 256];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                rx_srv.fetch_add(n, Ordering::SeqCst);
                let _ = stream.write_all(b"OK\n");
            }
        });

        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();

        let err = sess
            .write("OUT 10V", Duration::from_millis(200))
            .unwrap_err();
        assert!(matches!(err, TransportError::GateRefused { .. }));
        assert_eq!(rx_bytes.load(Ordering::SeqCst), 0);

        let ev = rx.try_recv().unwrap();
        assert_eq!(ev.direction, BusDirection::GateRefused);

        sess.set_gate_mode(WriteGateMode::VerificationOutput {
            allow_hv_above_100v: false,
        });
        sess.write("OUT 10V", Duration::from_millis(200)).unwrap();
        assert_eq!(sess.read_to_eoi(Duration::from_millis(500)).unwrap(), "OK");

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_timeout_marks_desync_and_clear_resyncs() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            // First connection: stay silent until client times out and closes on clear().
            let (stream1, _) = listener.accept().unwrap();
            let mut reader1 = BufReader::new(stream1.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader1.read_line(&mut line);
            // Block until client shuts down stream1 inside clear() so read_to_eoi times out.
            line.clear();
            let _ = reader1.read_line(&mut line);
            drop(reader1);
            drop(stream1);

            // Second connection after clear() reconnect: answer promptly.
            let (mut stream2, _) = listener.accept().unwrap();
            let mut reader2 = BufReader::new(stream2.try_clone().unwrap());
            line.clear();
            if reader2.read_line(&mut line).unwrap_or(0) > 0 {
                let _ = stream2.write_all(b"RECOVERED\n");
                let _ = stream2.flush();
            }
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();
        sess.write("*IDN?", Duration::from_millis(100)).unwrap();

        let err = sess.read_to_eoi(Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(sess.is_desync_suspected());
        assert!(matches!(
            sess.read_to_eoi(Duration::from_millis(80)),
            Err(TransportError::DesyncSuspected)
        ));

        sess.clear().unwrap();
        assert!(!sess.is_desync_suspected());
        assert_eq!(
            sess.query("*IDN?", Duration::from_millis(500)).unwrap(),
            "RECOVERED"
        );

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_timeout_late_reply_never_returned_for_next_query() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            // Connection 1: slow reply arrives AFTER client's 150 ms timeout and clear().
            let (mut stream1, _) = listener.accept().unwrap();
            let mut reader1 = BufReader::new(stream1.try_clone().unwrap());
            let mut line1 = String::new();
            let _ = reader1.read_line(&mut line1);
            let slow_writer = thread::spawn(move || {
                thread::sleep(Duration::from_millis(450));
                let _ = stream1.write_all(b"LATE_REPLY_TO_Q1\n");
                let _ = stream1.flush();
            });

            // Connection 2: opened by clear() reconnect; answers Q2 cleanly.
            let (mut stream2, _) = listener.accept().unwrap();
            let mut reader2 = BufReader::new(stream2.try_clone().unwrap());
            let mut line2 = String::new();
            if reader2.read_line(&mut line2).unwrap_or(0) > 0 {
                let _ = stream2.write_all(b"REPLY_TO_Q2\n");
                let _ = stream2.flush();
            }
            let _ = slow_writer.join();
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();

        let err = sess.query("*IDN?", Duration::from_millis(150)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(sess.is_desync_suspected());

        // clear() closes the timed-out socket and opens a fresh one before Q1's late reply arrives.
        sess.clear().unwrap();
        assert!(!sess.is_desync_suspected());

        // Wait until after Q1's late reply would have arrived, then issue Q2.
        thread::sleep(Duration::from_millis(500));
        let reply2 = sess.query("MEAS?", Duration::from_millis(1000)).unwrap();
        assert_eq!(
            reply2, "REPLY_TO_Q2",
            "Late reply from timed-out Q1 must never be returned for Q2"
        );

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_peer_disconnect_surfaces_io_error_and_desync() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            // Drop socket immediately without replying (EOF / link drop).
            drop(reader);
            drop(stream);
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();
        sess.write("*IDN?", Duration::from_millis(200)).unwrap();

        let err = sess.read_to_eoi(Duration::from_millis(500)).unwrap_err();
        assert!(matches!(err, TransportError::Io(_)));
        assert!(sess.is_desync_suspected());
        assert!(matches!(
            sess.write("*IDN?", Duration::from_millis(200)),
            Err(TransportError::DesyncSuspected)
        ));

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_large_reply_reads_in_linear_time() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let payload_len: usize = 4 * 1024 * 1024; // 4 MiB

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let chunk = vec![b'A'; 4096];
            let mut remaining = payload_len;
            while remaining > 0 {
                let n = remaining.min(chunk.len());
                stream.write_all(&chunk[..n]).unwrap();
                remaining -= n;
            }
            stream.write_all(b"\r\n").unwrap();
            stream.flush().unwrap();
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::CrLf, monitor).unwrap();
        sess.write("*IDN?", Duration::from_secs(2)).unwrap();
        let t0 = Instant::now();
        let bytes = sess.read_bytes_to_eoi(Duration::from_secs(5)).unwrap();
        let elapsed = t0.elapsed();
        assert_eq!(bytes.len(), payload_len + 2);
        assert!(
            elapsed < Duration::from_secs(5),
            "4 MiB LXI read must be O(N), took {elapsed:?}"
        );

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_definite_length_binary_block_with_embedded_newlines_preserves_framing() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        // Build a 3000-byte binary payload containing LF at byte 10, CRLF at byte 50,
        // and NUL bytes throughout.
        let mut payload = vec![0x5Au8; 3000];
        payload[10] = b'\n';
        payload[50] = b'\r';
        payload[51] = b'\n';
        payload[100] = 0x00;
        payload[2999] = b'\n';
        let expected_block_no_term: Vec<u8> = [b"#43000".as_slice(), payload.as_slice()].concat();
        let expected_block_with_lf: Vec<u8> =
            [expected_block_no_term.as_slice(), b"\n".as_slice()].concat();

        let srv_block_with_lf = expected_block_with_lf.clone();
        let srv_block_no_term = expected_block_no_term.clone();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());

            // Query 1: definite-length block with trailing LF in one write.
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(&srv_block_with_lf).unwrap();
            stream.flush().unwrap();

            // Query 2: normal text query must receive its own reply cleanly.
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"AFTER_BLOCK_OK\n").unwrap();
            stream.flush().unwrap();

            // Query 3: definite-length block with NO trailing terminator, split across chunks.
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(&srv_block_no_term[..3]).unwrap();
            stream.flush().unwrap();
            thread::sleep(Duration::from_millis(5));
            stream.write_all(&srv_block_no_term[3..25]).unwrap();
            stream.flush().unwrap();
            thread::sleep(Duration::from_millis(5));
            stream.write_all(&srv_block_no_term[25..]).unwrap();
            stream.flush().unwrap();

            // Query 4: follow-up text query after terminatorless block.
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"AFTER_BARE_BLOCK_OK\n").unwrap();
            stream.flush().unwrap();

            // Query 5: zero-length definite block + indefinite block (#0...\n).
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"#10\n").unwrap();
            stream.flush().unwrap();

            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"#0INDEF_DATA\n").unwrap();
            stream.flush().unwrap();
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();

        // Query 1
        sess.write("*IDN?", Duration::from_secs(1)).unwrap();
        let rx1 = sess.read_bytes_to_eoi(Duration::from_secs(2)).unwrap();
        assert_eq!(rx1, expected_block_with_lf);

        // Query 2
        assert_eq!(
            sess.query("*IDN?", Duration::from_secs(1)).unwrap(),
            "AFTER_BLOCK_OK"
        );

        // Query 3
        sess.write("*IDN?", Duration::from_secs(1)).unwrap();
        let rx3 = sess.read_bytes_to_eoi(Duration::from_secs(2)).unwrap();
        assert_eq!(rx3, expected_block_no_term);

        // Query 4
        assert_eq!(
            sess.query("*IDN?", Duration::from_secs(1)).unwrap(),
            "AFTER_BARE_BLOCK_OK"
        );

        // Query 5a: #10\n
        sess.write("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(
            sess.read_bytes_to_eoi(Duration::from_secs(1)).unwrap(),
            b"#10\n"
        );

        // Query 5b: #0INDEF_DATA\n
        assert_eq!(
            sess.query("*IDN?", Duration::from_secs(1)).unwrap(),
            "#0INDEF_DATA"
        );

        assert!(!sess.is_desync_suspected());
        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_oversized_definite_block_rejected_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = stream.write_all(b"#899999999partial");
            let _ = stream.flush();
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();
        sess.write("*IDN?", Duration::from_secs(1)).unwrap();
        let err = sess.read_bytes_to_eoi(Duration::from_secs(1)).unwrap_err();
        assert!(matches!(err, TransportError::Io(_)));
        assert!(sess.is_desync_suspected());

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_multiline_reply_does_not_shift_subsequent_queries() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            // Query 1 returns two lines.
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"ONE\nTWO\n").unwrap();
            stream.flush().unwrap();

            // Query 2 returns REPLY_A.
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"REPLY_A\n").unwrap();
            stream.flush().unwrap();

            // Query 3 returns REPLY_B.
            line.clear();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            stream.write_all(b"REPLY_B\n").unwrap();
            stream.flush().unwrap();
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();
        assert_eq!(sess.query("*IDN?", Duration::from_secs(1)).unwrap(), "ONE");
        assert_eq!(
            sess.query("MEAS?", Duration::from_secs(1)).unwrap(),
            "REPLY_A"
        );
        assert_eq!(
            sess.query("*OPC?", Duration::from_secs(1)).unwrap(),
            "REPLY_B"
        );

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_shared_queue_late_reply_drained_on_reconnect() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            // Connection 1: stay silent so client times out.
            let (stream1, _) = listener.accept().unwrap();
            let mut reader1 = BufReader::new(stream1.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader1.read_line(&mut line);
            line.clear();
            let _ = reader1.read_line(&mut line);
            drop(reader1);
            drop(stream1);

            // Connection 2: instrument with a shared cross-connection reply queue flushes
            // the late reply from Q1 immediately upon accept, then answers Q2.
            let (mut stream2, _) = listener.accept().unwrap();
            let _ = stream2.write_all(b"LATE_SHARED_QUEUE_REPLY\n");
            let _ = stream2.flush();
            let mut reader2 = BufReader::new(stream2.try_clone().unwrap());
            line.clear();
            if reader2.read_line(&mut line).unwrap_or(0) > 0 {
                let _ = stream2.write_all(b"REPLY_TO_Q2\n");
                let _ = stream2.flush();
            }
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();
        let err = sess.query("*IDN?", Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));

        sess.clear().unwrap();
        let reply = sess.query("MEAS?", Duration::from_secs(1)).unwrap();
        assert_eq!(reply, "REPLY_TO_Q2");

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_crlf_mode_accepts_bare_lf_replies() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            assert!(line.ends_with("\r\n"), "TX must still use configured CR+LF");
            // Reply with bare LF only.
            stream.write_all(b"BARE_LF_REPLY\n").unwrap();
            stream.flush().unwrap();
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::CrLf, monitor).unwrap();
        let reply = sess.query("*IDN?", Duration::from_millis(500)).unwrap();
        assert_eq!(reply, "BARE_LF_REPLY");

        drop(sess);
        handle.join().unwrap();
    }

    #[test]
    fn lxi_raw_timeout_refuses_next_query_until_clear_and_drains_delayed_shared_queue_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let handle = thread::spawn(move || {
            // Connection 1: stay silent so Q1 times out.
            let (stream1, _) = listener.accept().unwrap();
            let mut reader1 = BufReader::new(stream1.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader1.read_line(&mut line);
            line.clear();
            let _ = reader1.read_line(&mut line);
            drop(reader1);
            drop(stream1);

            // Connection 2: shared-queue instrument flushes the late reply 90 ms after accept,
            // then answers Q2 cleanly.
            let (mut stream2, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(90));
            let _ = stream2.write_all(b"DELAYED_LATE_SHARED_REPLY\n");
            let _ = stream2.flush();
            let mut reader2 = BufReader::new(stream2.try_clone().unwrap());
            line.clear();
            if reader2.read_line(&mut line).unwrap_or(0) > 0 {
                let _ = stream2.write_all(b"FRESH_Q2_REPLY\n");
                let _ = stream2.flush();
            }
        });

        let monitor = BusMonitor::new();
        let mut sess = LxiRawSession::new("127.0.0.1", port, LxiTerminator::Lf, monitor).unwrap();
        let err = sess.query("*IDN?", Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(sess.is_desync_suspected());

        // Without clear(), the next query MUST be refused.
        let refused = sess.query("MEAS?", Duration::from_secs(1)).unwrap_err();
        assert!(matches!(refused, TransportError::DesyncSuspected));

        // clear() reconnects and drains the delayed late reply before returning.
        sess.clear().unwrap();
        assert!(!sess.is_desync_suspected());
        let reply = sess.query("MEAS?", Duration::from_secs(1)).unwrap();
        assert_eq!(reply, "FRESH_Q2_REPLY");

        drop(sess);
        handle.join().unwrap();
    }
}
