//! Pure-Rust native Network LXI Raw TCP SCPI socket transport (`port 5025`).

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
                Ok((stream, peer_addr)) => {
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

    /// Searches `self.rx_buf` starting at `scan_from` for the configured line terminator and
    /// drains one complete line in O(new bytes) instead of re-scanning the entire buffer.
    fn take_terminated_line_from(&mut self, scan_from: usize) -> Option<Vec<u8>> {
        match self.terminator {
            LxiTerminator::Lf => {
                let start = scan_from.min(self.rx_buf.len());
                let rel = self.rx_buf[start..].iter().position(|&b| b == b'\n')?;
                let pos = start + rel;
                let line: Vec<u8> = self.rx_buf.drain(..=pos).collect();
                Some(line)
            }
            LxiTerminator::CrLf => {
                let start = scan_from.saturating_sub(1).min(self.rx_buf.len());
                let rel = self.rx_buf[start..].windows(2).position(|w| w == b"\r\n")?;
                let pos = start + rel;
                let line: Vec<u8> = self.rx_buf.drain(..pos + 2).collect();
                Some(line)
            }
        }
    }

    /// Searches `self.rx_buf` from the beginning for the configured line terminator.
    fn take_terminated_line(&mut self) -> Option<Vec<u8>> {
        self.take_terminated_line_from(0)
    }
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

        if let Some(line) = self.take_terminated_line() {
            let mut s = String::from_utf8_lossy(&line).into_owned();
            while s.ends_with('\r') || s.ends_with('\n') {
                s.pop();
            }
            self.emit(BusDirection::Rx, &s, start.elapsed());
            return Ok(line);
        }

        let eff_tmo = timeout.max(Duration::from_millis(1));
        let deadline = start + eff_tmo;
        let mut tmp = vec![0u8; 65_536];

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
                    let prev_len = self.rx_buf.len();
                    self.rx_buf.extend_from_slice(&tmp[..n]);
                    if let Some(line) = self.take_terminated_line_from(prev_len) {
                        let mut s = String::from_utf8_lossy(&line).into_owned();
                        while s.ends_with('\r') || s.ends_with('\n') {
                            s.pop();
                        }
                        self.emit(BusDirection::Rx, &s, start.elapsed());
                        return Ok(line);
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
    /// Returns `0` non-invasively without injecting `*STB?` mid-stream, while still surfacing
    /// `DesyncSuspected` / `Io` when the TCP link has timed out or dropped.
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
        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: chrono::Utc::now(),
            backend: "lxi_raw".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Spoll,
            payload: "STB: 0 (LXI raw TCP has no IEEE-488 SPOLL)".into(),
            eoi: true,
            stb: Some(0),
            elapsed_us: 0,
        });
        Ok(0)
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        self.rx_buf.clear();

        if self.io_broken || self.desync_suspected {
            // Raw LXI TCP (port 5025) has no out-of-band IEEE-488 Device Clear.
            // After a timeout or I/O fault, a late reply to the earlier query may still
            // be in flight on the old socket; closing and reconnecting guarantees it can
            // never be delivered to a subsequent query.
            if let Err(err) = self.reconnect(Duration::from_secs(3)) {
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
                if let Err(err) = self.reconnect(Duration::from_secs(3)) {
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
        let start = Instant::now();
        if !self.io_broken {
            if let Some(stream) = self.stream.as_mut() {
                let _ = stream.flush();
            }
        }
        self.emit(
            BusDirection::Local,
            "GTL (LXI raw TCP no-op)",
            start.elapsed(),
        );
        Ok(())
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
            assert_eq!(sess.read_stb().unwrap(), 0);
            sess.go_local().unwrap();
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
            elapsed < Duration::from_secs(2),
            "4 MiB LXI read must be O(N), took {elapsed:?}"
        );

        drop(sess);
        handle.join().unwrap();
    }
}
