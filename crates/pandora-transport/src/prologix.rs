use crate::{
    BusDirection, BusEvent, BusMonitor, EndpointConfig, GpibSession, TransportError, WriteGateMode,
};
use chrono::Utc;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub fn escape_prologix_payload(cmd: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(cmd.len() + 2);
    for b in cmd.bytes() {
        if b == b'\r' || b == b'\n' || b == 0x1B || b == b'+' {
            out.push(0x1B);
        }
        out.push(b);
    }
    out.push(b'\n');
    out
}

/// State of an IEEE 488.2 definite-length binary block header (`#<d><len><data>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ieee4882BlockHeader {
    /// Not a definite-length binary block (normal ASCII/text reply).
    NotBlock,
    /// Starts with `#` and partial header digits; need more bytes before deciding.
    Pending,
    /// Valid definite-length block whose header + payload spans `total_len` bytes.
    Definite { total_len: usize },
}

fn inspect_ieee4882_block_header(buf: &[u8]) -> Ieee4882BlockHeader {
    if buf.first() != Some(&b'#') {
        return Ieee4882BlockHeader::NotBlock;
    }
    if buf.len() < 2 {
        return Ieee4882BlockHeader::Pending;
    }
    let ndigits_byte = buf[1];
    if !(b'1'..=b'9').contains(&ndigits_byte) {
        return Ieee4882BlockHeader::NotBlock;
    }
    let ndigits = (ndigits_byte - b'0') as usize;
    let header_len = 2 + ndigits;
    let avail_digits = &buf[2..buf.len().min(header_len)];
    if !avail_digits.iter().all(|b| b.is_ascii_digit()) {
        return Ieee4882BlockHeader::NotBlock;
    }
    if buf.len() < header_len {
        return Ieee4882BlockHeader::Pending;
    }
    let Ok(len_str) = std::str::from_utf8(&buf[2..header_len]) else {
        return Ieee4882BlockHeader::NotBlock;
    };
    let Ok(payload_len) = len_str.parse::<usize>() else {
        return Ieee4882BlockHeader::NotBlock;
    };
    match header_len.checked_add(payload_len) {
        Some(total_len) => Ieee4882BlockHeader::Definite { total_len },
        None => Ieee4882BlockHeader::NotBlock,
    }
}

pub enum LinkHandle {
    Tcp(TcpStream),
    Usb(Box<dyn serialport::SerialPort>),
}

impl Read for LinkHandle {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            LinkHandle::Tcp(s) => s.read(buf),
            LinkHandle::Usb(s) => s.read(buf),
        }
    }
}

impl Write for LinkHandle {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            LinkHandle::Tcp(s) => s.write(buf),
            LinkHandle::Usb(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            LinkHandle::Tcp(s) => s.flush(),
            LinkHandle::Usb(s) => s.flush(),
        }
    }
}

impl LinkHandle {
    fn set_timeouts(&mut self, rx: Duration, tx: Duration) -> std::io::Result<()> {
        match self {
            LinkHandle::Tcp(s) => {
                s.set_read_timeout(Some(rx))?;
                s.set_write_timeout(Some(tx))?;
                Ok(())
            }
            LinkHandle::Usb(s) => {
                s.set_timeout(rx)?;
                Ok(())
            }
        }
    }

    /// Discards any stale/late bytes already buffered on the adapter link without blocking.
    /// Safe because the Prologix adapter is configured with `++auto 0`, so unsolicited bytes
    /// arriving before `write`, `++read eoi`, or `++spoll` can only be stale output from an
    /// earlier transaction.
    fn drain_pending_input(&mut self) -> Result<usize, TransportError> {
        const MAX_DRAIN_BYTES: usize = 65_536;
        match self {
            LinkHandle::Tcp(s) => {
                if s.set_nonblocking(true).is_err() {
                    return Ok(0);
                }
                let mut buf = [0u8; 4096];
                let mut total = 0usize;
                let mut err_out: Option<TransportError> = None;
                loop {
                    match s.read(&mut buf) {
                        Ok(0) => {
                            err_out = Some(TransportError::Io(
                                "Prologix gateway closed connection during pre-command drain"
                                    .into(),
                            ));
                            break;
                        }
                        Ok(n) => {
                            total += n;
                            if total >= MAX_DRAIN_BYTES {
                                break;
                            }
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) => {
                            err_out = Some(TransportError::Io(format!(
                                "Prologix pre-command drain error: {e}"
                            )));
                            break;
                        }
                    }
                }
                let _ = s.set_nonblocking(false);
                if let Some(err) = err_out {
                    return Err(err);
                }
                Ok(total)
            }
            LinkHandle::Usb(s) => {
                let _ = s.clear(serialport::ClearBuffer::Input);
                Ok(0)
            }
        }
    }
}

/// Validates Prologix GPIB primary (`0..=30`) and optional secondary (`96..=126`) addresses
/// per the Prologix GPIB-ETHERNET / GPIB-USB user manual (`++addr` rejects SAD outside `96..=126`
/// and silently retains the previous address).
pub fn validate_prologix_address(
    pad: u8,
    sad: Option<u8>,
) -> Result<(u8, Option<u8>), TransportError> {
    if pad > 30 {
        return Err(TransportError::Io(format!(
            "Invalid Prologix GPIB primary address {pad}: must be in 0..=30"
        )));
    }
    if let Some(s) = sad {
        if !(96..=126).contains(&s) {
            return Err(TransportError::Io(format!(
                "Invalid Prologix GPIB secondary address {s}: controller accepts 96..=126 only"
            )));
        }
    }
    Ok((pad, sad))
}

pub struct PrologixLinkState {
    pub handle: LinkHandle,
    pub active_addr: Option<(u8, Option<u8>)>,
    pub current_tmo_ms: Option<u32>,
}

#[derive(Clone)]
pub struct SharedPrologixPool {
    links: Arc<Mutex<HashMap<String, Arc<Mutex<PrologixLinkState>>>>>,
}

impl SharedPrologixPool {
    pub fn new() -> Self {
        Self {
            links: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn get_or_connect(
        &self,
        config: &EndpointConfig,
    ) -> Result<Arc<Mutex<PrologixLinkState>>, TransportError> {
        let key = match config {
            EndpointConfig::PrologixEthernet { host, port, .. } => {
                format!("tcp://{}:{}", host, port)
            }
            EndpointConfig::PrologixUsb { port_name, .. } => {
                format!("usb://{}", port_name.to_uppercase())
            }
            _ => {
                return Err(TransportError::Io(
                    "Unsupported endpoint for Prologix".into(),
                ))
            }
        };

        let mut map = self.links.lock();
        if let Some(link) = map.get(&key) {
            return Ok(link.clone());
        }

        let mut handle = match config {
            EndpointConfig::PrologixEthernet { host, port, .. } => {
                use std::net::ToSocketAddrs;
                let addr_str = format!("{}:{}", host, port);
                let sock_addr = addr_str
                    .to_socket_addrs()
                    .map_err(|e| {
                        TransportError::Io(format!(
                            "DNS/address resolve error for `{addr_str}`: {e}"
                        ))
                    })?
                    .next()
                    .ok_or_else(|| {
                        TransportError::Io(format!("No socket address resolved for `{addr_str}`"))
                    })?;
                let stream = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(3))
                    .map_err(|e| TransportError::Io(format!("TCP connect error: {}", e)))?;
                stream.set_nodelay(true).unwrap_or(());
                stream
                    .set_read_timeout(Some(Duration::from_millis(100)))
                    .unwrap_or(());
                LinkHandle::Tcp(stream)
            }
            EndpointConfig::PrologixUsb {
                port_name,
                baud_rate,
                ..
            } => {
                let port = serialport::new(port_name, *baud_rate)
                    .timeout(Duration::from_millis(100))
                    .open()
                    .map_err(|e| TransportError::Io(format!("USB connect error: {}", e)))?;
                LinkHandle::Usb(port)
            }
            _ => unreachable!(),
        };

        handle
            .write_all(
                b"++mode 1\n++auto 0\n++eoi 1\n++eos 3\n++eot_enable 1\n++eot_char 4\n++read_tmo_ms 2500\n",
            )
            .map_err(|e| TransportError::Io(format!("Init write error: {}", e)))?;
        handle.flush().unwrap_or(());

        let state = Arc::new(Mutex::new(PrologixLinkState {
            handle,
            active_addr: None,
            current_tmo_ms: Some(2500),
        }));

        map.insert(key, state.clone());
        Ok(state)
    }

    pub fn disconnect_endpoint(&self, config: &EndpointConfig) {
        let key = match config {
            EndpointConfig::PrologixEthernet { host, port, .. } => {
                format!("tcp://{}:{}", host, port)
            }
            EndpointConfig::PrologixUsb { port_name, .. } => {
                format!("usb://{}", port_name.to_uppercase())
            }
            _ => return,
        };
        self.links.lock().remove(&key);
    }

    pub fn disconnect_all(&self) {
        self.links.lock().clear();
    }
}

impl Default for SharedPrologixPool {
    fn default() -> Self {
        Self::new()
    }
}

pub struct PrologixSession {
    pub target_name: String,
    pub endpoint: EndpointConfig,
    pub gate_mode: WriteGateMode,
    pub desync_suspected: bool,
    pub pad: u8,
    pub sad: Option<u8>,
    pub link: Arc<Mutex<PrologixLinkState>>,
    pub monitor: BusMonitor,
    io_timeout: Duration,
    post_timeout_mav_guard_until: Option<Instant>,
}

impl PrologixSession {
    pub fn new(
        target_name: String,
        endpoint: EndpointConfig,
        gate_mode: WriteGateMode,
        link: Arc<Mutex<PrologixLinkState>>,
        monitor: BusMonitor,
    ) -> Result<Self, TransportError> {
        let (pad, sad) = match &endpoint {
            EndpointConfig::PrologixEthernet { pad, sad, .. } => (*pad, *sad),
            EndpointConfig::PrologixUsb { pad, sad, .. } => (*pad, *sad),
            _ => {
                return Err(TransportError::Io(
                    "Invalid endpoint type for PrologixSession".into(),
                ))
            }
        };
        let (pad, sad) = validate_prologix_address(pad, sad)?;
        Ok(Self {
            target_name,
            endpoint,
            gate_mode,
            desync_suspected: false,
            pad,
            sad,
            link,
            monitor,
            io_timeout: Duration::from_secs(5),
            post_timeout_mav_guard_until: None,
        })
    }

    fn ensure_addr(&self, link: &mut PrologixLinkState) -> Result<(), TransportError> {
        let (pad, sad) = validate_prologix_address(self.pad, self.sad)?;
        let target_addr = (pad, sad);
        if link.active_addr != Some(target_addr) {
            let cmd = match sad {
                Some(s) => format!("++addr {} {}\n", pad, s),
                None => format!("++addr {}\n", pad),
            };
            let start = Instant::now();
            link.handle
                .write_all(cmd.as_bytes())
                .map_err(|e| TransportError::Io(format!("Addr switch error: {}", e)))?;
            link.active_addr = Some(target_addr);

            self.monitor.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "prologix".into(),
                target: self.target_name.clone(),
                direction: BusDirection::AddrSwitch,
                payload: cmd.trim_end().into(),
                eoi: false,
                stb: None,
                elapsed_us: start.elapsed().as_micros() as u64,
            });
        }
        Ok(())
    }

    fn read_line(
        &self,
        link: &mut PrologixLinkState,
        timeout: Duration,
    ) -> Result<String, TransportError> {
        let slice = timeout.min(Duration::from_millis(100));
        link.handle.set_timeouts(slice, timeout).unwrap_or(());
        let mut buf = Vec::new();
        let mut byte = [0u8; 1];
        let start = Instant::now();
        loop {
            if start.elapsed() > timeout {
                return Err(TransportError::Timeout(timeout));
            }
            match link.handle.read_exact(&mut byte) {
                Ok(_) => {
                    if buf.is_empty() && (byte[0] == b'\r' || byte[0] == b'\n' || byte[0] == 0x04) {
                        continue;
                    }
                    if byte[0] == b'\n' {
                        break;
                    }
                    buf.push(byte[0]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                    if start.elapsed() > timeout {
                        return Err(TransportError::Timeout(timeout));
                    }
                }
                Err(e) => return Err(TransportError::Io(format!("Read error: {}", e))),
            }
        }
        let s = String::from_utf8_lossy(&buf).to_string();
        Ok(s.trim_end_matches('\r').to_string())
    }

    fn emit_error(&self, payload: impl Into<String>, elapsed: Duration) {
        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "prologix".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Error,
            payload: payload.into(),
            eoi: false,
            stb: None,
            elapsed_us: elapsed.as_micros() as u64,
        });
    }

    /// Reads an IEEE-488 EOI-terminated payload slice (including multi-line replies such as
    /// 435-line `CAL_CLST? CAL`, `CAL_RPT?`, and `FATALITY?`) delimited by
    /// the Prologix `++eot_enable 1` + `++eot_char 4` (`0x04`) hardware EOI marker.
    ///
    /// For IEEE 488.2 definite-length binary blocks (`#<d><len><data>`), embedded `0x04` bytes
    /// within the declared payload length are treated as binary data rather than the Prologix EOT
    /// sentinel, and `0x04` is only honoured once at least `header_len + len` bytes have arrived.
    fn read_until_eot_into(
        &self,
        link: &mut PrologixLinkState,
        step_timeout: Duration,
        out: &mut Vec<u8>,
    ) -> Result<(), TransportError> {
        let slice = step_timeout.min(Duration::from_millis(100));
        link.handle.set_timeouts(slice, step_timeout).unwrap_or(());
        let mut chunk = [0u8; 4096];
        let start = Instant::now();

        loop {
            if start.elapsed() > step_timeout {
                return Err(TransportError::Timeout(step_timeout));
            }
            match link.handle.read(&mut chunk) {
                Ok(0) => {
                    return Err(TransportError::Io(
                        "Prologix gateway closed connection during read".into(),
                    ));
                }
                Ok(n) => {
                    let mut slice_bytes = &chunk[..n];
                    if out.is_empty() {
                        while let Some(&first) = slice_bytes.first() {
                            if first == b'\r' || first == b'\n' {
                                slice_bytes = &slice_bytes[1..];
                            } else {
                                break;
                            }
                        }
                    }
                    let prev_len = out.len();
                    out.extend_from_slice(slice_bytes);

                    match inspect_ieee4882_block_header(out) {
                        Ieee4882BlockHeader::Definite { total_len } => {
                            if out.len() >= total_len {
                                if let Some(rel_eot) =
                                    out[total_len..].iter().position(|&b| b == 0x04)
                                {
                                    out.truncate(total_len + rel_eot);
                                    return Ok(());
                                }
                            }
                        }
                        Ieee4882BlockHeader::Pending => {}
                        Ieee4882BlockHeader::NotBlock => {
                            if let Some(rel_eot) = out[prev_len..].iter().position(|&b| b == 0x04) {
                                out.truncate(prev_len + rel_eot);
                                if out.is_empty() {
                                    // Empty EOT sentinel (`\x04\r\n`) on Prologix read slice timeout
                                    return Err(TransportError::Timeout(step_timeout));
                                }
                                return Ok(());
                            }
                        }
                    }
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                    if start.elapsed() > step_timeout {
                        return Err(TransportError::Timeout(step_timeout));
                    }
                }
                Err(e) => return Err(TransportError::Io(format!("Read error: {}", e))),
            }
        }
    }

    /// Best-effort IEEE-488.2 Serial Poll (`++spoll`) used by the post-timeout MAV guard.
    /// Never modifies `desync_suspected` if the instrument or adapter does not support `++spoll`.
    fn probe_stb_mav(&self) -> Option<u8> {
        let mut link = self.link.lock();
        if link.handle.drain_pending_input().is_err() {
            return None;
        }
        if self.ensure_addr(&mut link).is_err() {
            return None;
        }
        if link.handle.write_all(b"++spoll\n").is_err() {
            return None;
        }
        let _ = link.handle.flush();
        let res = self.read_line(&mut link, Duration::from_millis(120));
        let restore_tmo =
            Duration::from_millis(link.current_tmo_ms.unwrap_or(2000).max(500) as u64);
        let _ = link
            .handle
            .set_timeouts(restore_tmo, Duration::from_secs(2));
        res.ok().and_then(|s| s.parse::<u8>().ok())
    }

    /// Reads and discards one stale output message while MAV (`0x10`) is asserted.
    fn drain_one_mav_reply(&self) -> Option<usize> {
        let mut link = self.link.lock();
        if self.ensure_addr(&mut link).is_err() {
            return None;
        }
        if link.current_tmo_ms != Some(250) {
            let _ = link.handle.write_all(b"++read_tmo_ms 250\n");
            link.current_tmo_ms = Some(250);
        }
        if link.handle.write_all(b"++read eoi\n").is_err() {
            return None;
        }
        let _ = link.handle.flush();
        let mut out = Vec::new();
        let res = self.read_until_eot_into(&mut link, Duration::from_millis(300), &mut out);
        let restore_tmo =
            Duration::from_millis(link.current_tmo_ms.unwrap_or(2000).max(500) as u64);
        let _ = link
            .handle
            .set_timeouts(restore_tmo, Duration::from_secs(2));
        res.ok().map(|()| out.len())
    }

    /// After a timeout + `clear()`, checks IEEE-488.2 STB MAV (`0x10`) before transmitting a
    /// query so a late reply retained across `++clr` by a non-standard instrument is discarded
    /// rather than returned as the next query's reply.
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
        if self.desync_suspected {
            return;
        }

        for _ in 0..MAX_MAV_DRAIN_READS {
            let Some(stb) = self.probe_stb_mav() else {
                // Target or mock does not answer ++spoll; disable guard to avoid per-query delay.
                self.post_timeout_mav_guard_until = None;
                return;
            };
            if (stb & IEEE488_STB_MAV) == 0 {
                return;
            }
            let Some(discarded) = self.drain_one_mav_reply() else {
                return;
            };
            self.monitor.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "prologix".into(),
                target: self.target_name.clone(),
                direction: BusDirection::Clear,
                payload: format!(
                    "MAV drain: discarded stale post-timeout reply ({discarded} bytes)"
                ),
                eoi: true,
                stb: Some(stb),
                elapsed_us: 0,
            });
        }
    }

    /// Sends Selected Device Clear (`++clr`), and optionally Interface Clear (`++ifc`) when
    /// explicitly requested, then drains until the adapter has been quiet for at least 120 ms
    /// (capped at 750 ms) and always restores normal link timeouts. Only clears `desync_suspected`
    /// if the clear command and quiet drain succeed without I/O errors.
    pub fn clear_with_ifc(&mut self, send_ifc: bool) -> Result<(), TransportError> {
        let was_desync = self.desync_suspected;
        let mut link = self.link.lock();
        self.ensure_addr(&mut link)?;

        let start = Instant::now();
        let wire: &[u8] = if send_ifc {
            b"++ifc\n++clr\n"
        } else {
            b"++clr\n"
        };
        if let Err(e) = link.handle.write_all(wire) {
            self.desync_suspected = true;
            return Err(TransportError::Io(format!("Clear write error: {}", e)));
        }
        if let Err(e) = link.handle.flush() {
            self.desync_suspected = true;
            return Err(TransportError::Io(format!("Clear flush error: {}", e)));
        }

        // Drain stale/late bytes until the bus stays quiet for at least 120 ms (bounded at 750 ms).
        let drain_slice = Duration::from_millis(15);
        let quiet_target = Duration::from_millis(120);
        let max_drain = Duration::from_millis(750);
        let _ = link
            .handle
            .set_timeouts(drain_slice, Duration::from_secs(2));

        let mut buf = [0u8; 1024];
        let drain_start = Instant::now();
        let mut quiet_since: Option<Instant> = None;
        let mut drain_err: Option<TransportError> = None;

        while drain_start.elapsed() < max_drain {
            match link.handle.read(&mut buf) {
                Ok(0) => {
                    drain_err = Some(TransportError::Io(
                        "Prologix gateway closed connection during clear drain".into(),
                    ));
                    break;
                }
                Ok(_) => {
                    quiet_since = None;
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {
                    let since = quiet_since.get_or_insert_with(Instant::now);
                    if since.elapsed() >= quiet_target {
                        break;
                    }
                }
                Err(e) => {
                    drain_err = Some(TransportError::Io(format!("Clear drain error: {}", e)));
                    break;
                }
            }
        }

        // Always restore sane link timeouts before returning so the shared adapter is never left at 15 ms.
        let restore_tmo =
            Duration::from_millis(link.current_tmo_ms.unwrap_or(2000).max(500) as u64);
        let _ = link
            .handle
            .set_timeouts(restore_tmo, Duration::from_secs(2));

        if let Some(err) = drain_err {
            self.desync_suspected = true;
            return Err(err);
        }

        drop(link);
        self.desync_suspected = false;
        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "prologix".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Clear,
            payload: if send_ifc {
                "++ifc; ++clr".into()
            } else {
                "++clr".into()
            },
            eoi: false,
            stb: None,
            elapsed_us: start.elapsed().as_micros() as u64,
        });
        if was_desync {
            self.post_timeout_mav_guard_until = Some(Instant::now() + Duration::from_secs(10));
            self.drain_pending_mav_if_guarded();
        }
        Ok(())
    }

    /// Explicitly issues adapter-wide Interface Clear (`++ifc`) followed by Selected Device Clear (`++clr`).
    pub fn interface_clear(&mut self) -> Result<(), TransportError> {
        self.clear_with_ifc(true)
    }
}

impl GpibSession for PrologixSession {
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

    fn write(&mut self, cmd: &str, _timeout: Duration) -> Result<(), TransportError> {
        let is_emergency = crate::gate::is_emergency_safe_command(cmd);
        if self.desync_suspected && !is_emergency {
            return Err(TransportError::DesyncSuspected);
        }
        if self.desync_suspected && is_emergency {
            let _ = self.clear();
        }
        if let Err(e) = crate::gate::check_gate(cmd, self.gate_mode) {
            self.monitor.broadcast(BusEvent {
                seq: 0,
                timestamp: Utc::now(),
                backend: "prologix".into(),
                target: self.target_name.clone(),
                direction: BusDirection::GateRefused,
                payload: cmd.into(),
                eoi: false,
                stb: None,
                elapsed_us: 0,
            });
            return Err(e);
        }

        if !is_emergency {
            self.drain_pending_mav_if_guarded();
        }

        let start = Instant::now();
        let mut link = self.link.lock();
        if let Err(e) = link.handle.drain_pending_input() {
            self.desync_suspected = true;
            self.emit_error(
                format!("write `{}` pre-drain failed: {e}", cmd.trim()),
                start.elapsed(),
            );
            return Err(e);
        }
        if let Err(e) = self.ensure_addr(&mut link) {
            self.emit_error(
                format!("write `{}` failed: {e}", cmd.trim()),
                start.elapsed(),
            );
            return Err(e);
        }

        let payload = escape_prologix_payload(cmd);
        if let Err(e) = link.handle.write_all(&payload) {
            self.desync_suspected = true;
            let err = TransportError::Io(format!("Write error: {}", e));
            self.emit_error(
                format!("write `{}` failed: {err}", cmd.trim()),
                start.elapsed(),
            );
            return Err(err);
        }
        link.handle.flush().unwrap_or(());

        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "prologix".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Tx,
            payload: cmd.into(),
            eoi: false,
            stb: None,
            elapsed_us: start.elapsed().as_micros() as u64,
        });
        Ok(())
    }

    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }

        let effective_timeout =
            Duration::from_millis((timeout.as_millis().min(u32::MAX as u128)) as u64);
        let overall_start = Instant::now();
        let mut out: Vec<u8> = Vec::with_capacity(256);

        loop {
            let elapsed = overall_start.elapsed();
            if elapsed >= effective_timeout && !effective_timeout.is_zero() {
                self.desync_suspected = true;
                self.monitor.broadcast(BusEvent {
                    seq: 0,
                    timestamp: Utc::now(),
                    backend: "prologix".into(),
                    target: self.target_name.clone(),
                    direction: BusDirection::Error,
                    payload: "Timeout".into(),
                    eoi: false,
                    stb: None,
                    elapsed_us: elapsed.as_micros() as u64,
                });
                return Err(TransportError::Timeout(timeout));
            }

            // Prologix hardware caps `++read_tmo_ms` at 3000 ms per `++read eoi`; poll outer loop
            // up to the full `timeout` (`Duration::from_millis(u32::MAX as u64)` supported cleanly).
            let remaining = effective_timeout.saturating_sub(elapsed);
            let step_tmo = remaining
                .min(Duration::from_millis(3000))
                .max(Duration::from_millis(1));
            let tmo_ms = (step_tmo.as_millis().clamp(1, 3000)) as u32;

            let step_res = {
                let mut link = self.link.lock();
                if out.is_empty() {
                    link.handle.drain_pending_input()?;
                }
                self.ensure_addr(&mut link)?;

                if link.current_tmo_ms != Some(tmo_ms) {
                    let cmd = format!("++read_tmo_ms {}\n", tmo_ms);
                    link.handle
                        .write_all(cmd.as_bytes())
                        .map_err(|e| TransportError::Io(format!("TMO write error: {}", e)))?;
                    link.current_tmo_ms = Some(tmo_ms);
                }

                if let Err(e) = link.handle.write_all(b"++read eoi\n") {
                    return Err(TransportError::Io(format!("Read command error: {}", e)));
                }
                link.handle.flush().unwrap_or(());
                self.read_until_eot_into(&mut link, step_tmo, &mut out)
            };

            match step_res {
                Ok(()) => {
                    let mut reply_str = String::from_utf8_lossy(&out).into_owned();
                    while reply_str.ends_with('\r') || reply_str.ends_with('\n') {
                        reply_str.pop();
                    }
                    self.monitor.broadcast(BusEvent {
                        seq: 0,
                        timestamp: Utc::now(),
                        backend: "prologix".into(),
                        target: self.target_name.clone(),
                        direction: BusDirection::Rx,
                        payload: reply_str,
                        eoi: true,
                        stb: None,
                        elapsed_us: overall_start.elapsed().as_micros() as u64,
                    });
                    return Ok(out);
                }
                Err(TransportError::Timeout(_)) => {
                    if overall_start.elapsed() >= effective_timeout {
                        self.desync_suspected = true;
                        self.monitor.broadcast(BusEvent {
                            seq: 0,
                            timestamp: Utc::now(),
                            backend: "prologix".into(),
                            target: self.target_name.clone(),
                            direction: BusDirection::Error,
                            payload: "Timeout".into(),
                            eoi: false,
                            stb: None,
                            elapsed_us: overall_start.elapsed().as_micros() as u64,
                        });
                        return Err(TransportError::Timeout(timeout));
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => {
                    self.desync_suspected = true;
                    self.emit_error(format!("read_to_eoi failed: {e}"), overall_start.elapsed());
                    return Err(e);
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

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        if self.desync_suspected {
            return Err(TransportError::DesyncSuspected);
        }
        let start = Instant::now();
        let mut link = self.link.lock();
        if let Err(e) = link.handle.drain_pending_input() {
            self.desync_suspected = true;
            self.emit_error(format!("read_stb pre-drain failed: {e}"), start.elapsed());
            return Err(e);
        }
        if let Err(e) = self.ensure_addr(&mut link) {
            self.emit_error(format!("read_stb failed: {e}"), start.elapsed());
            return Err(e);
        }

        if let Err(e) = link.handle.write_all(b"++spoll\n") {
            self.desync_suspected = true;
            let err = TransportError::Io(format!("Spoll write error: {}", e));
            self.emit_error(format!("read_stb failed: {err}"), start.elapsed());
            return Err(err);
        }
        link.handle.flush().unwrap_or(());

        let reply = match self.read_line(&mut link, self.io_timeout.max(Duration::from_secs(1))) {
            Ok(r) => r,
            Err(e) => {
                self.desync_suspected = true;
                self.emit_error(format!("read_stb failed: {e}"), start.elapsed());
                return Err(e);
            }
        };
        let val = match reply.parse::<u8>() {
            Ok(v) => v,
            Err(_) => {
                let err = TransportError::Io("Invalid spoll response".into());
                self.emit_error(format!("read_stb failed: {err}"), start.elapsed());
                return Err(err);
            }
        };

        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "prologix".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Spoll,
            payload: reply,
            eoi: false,
            stb: Some(val),
            elapsed_us: start.elapsed().as_micros() as u64,
        });
        Ok(val)
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        self.clear_with_ifc(false)
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let start = Instant::now();
        let mut link = self.link.lock();
        if let Err(e) = self.ensure_addr(&mut link) {
            self.emit_error(format!("go_local failed: {e}"), start.elapsed());
            return Err(e);
        }

        if let Err(e) = link.handle.write_all(b"++loc\n") {
            let err = TransportError::Io(format!("++loc write error: {}", e));
            self.emit_error(format!("go_local failed: {err}"), start.elapsed());
            return Err(err);
        }
        link.handle.flush().unwrap_or(());

        self.monitor.broadcast(BusEvent {
            seq: 0,
            timestamp: Utc::now(),
            backend: "prologix".into(),
            target: self.target_name.clone(),
            direction: BusDirection::Local,
            payload: "++loc".into(),
            eoi: false,
            stb: None,
            elapsed_us: start.elapsed().as_micros() as u64,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn test_escape_prologix_payload() {
        let escaped = escape_prologix_payload("OUT +10.000V; *WAI");
        assert_eq!(escaped, b"OUT \x1b+10.000V; *WAI\n");
    }

    #[test]
    fn test_prologix_emulator() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();

            // Init sequence (7 ++ setup lines)
            for _ in 0..7 {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }

            // Loop
            let mut active_pad = 0;
            let mut last_cmd = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap() == 0 {
                    break;
                }
                if let Some(stripped) = line.strip_prefix("++addr ") {
                    active_pad = stripped.trim().parse().unwrap();
                } else if line.starts_with("++read eoi") {
                    if last_cmd.starts_with("*IDN?") {
                        if active_pad == 9 {
                            stream.write_all(b"5720A_REPLY\n\x04").unwrap();
                        } else if active_pad == 25 {
                            stream.write_all(b"3458A_REPLY\x04\r\n").unwrap();
                        }
                    } else if last_cmd.starts_with("CAL_CLST? CAL") {
                        stream
                            .write_all(b"\"D3P\",+3.9817500E+02\n\"TW1\",+1.0000000E+00\n\x04")
                            .unwrap();
                    } else if last_cmd.starts_with("*ESR?") {
                        // timeout, send nothing
                    }
                } else if line.starts_with("++spoll") {
                    stream.write_all(b"64\n").unwrap();
                } else if line.starts_with("++ifc")
                    || line.starts_with("++clr")
                    || line.starts_with("++read_tmo_ms")
                    || line.starts_with("++eot_")
                {
                    // do nothing
                } else {
                    last_cmd = line.clone();
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let config9 = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: None,
        };
        let config25 = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 25,
            sad: None,
        };

        let link9 = pool.get_or_connect(&config9).unwrap();
        let link25 = pool.get_or_connect(&config25).unwrap();

        // Prove only one TCP connection was accepted (they share the same link)
        assert!(Arc::ptr_eq(&link9, &link25));

        let monitor = BusMonitor::new();
        let mut sess9 = PrologixSession::new(
            "5720A".into(),
            config9,
            WriteGateMode::ReadOnly,
            link9.clone(),
            monitor.clone(),
        )
        .unwrap();
        let mut sess25 = PrologixSession::new(
            "3458A".into(),
            config25,
            WriteGateMode::ReadOnly,
            link25.clone(),
            monitor.clone(),
        )
        .unwrap();

        sess9.write("*IDN?", Duration::from_secs(1)).unwrap();
        let rep9 = sess9.read_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(rep9, "5720A_REPLY");

        sess25.write("*IDN?", Duration::from_secs(1)).unwrap();
        let rep25 = sess25.read_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(rep25, "3458A_REPLY");

        // Multi-line EOI response (CAL_CLST? CAL)
        sess9
            .write("CAL_CLST? CAL", Duration::from_secs(1))
            .unwrap();
        let clst = sess9.read_to_eoi(Duration::from_secs(1)).unwrap();
        assert_eq!(clst.lines().count(), 2);
        assert!(clst.contains("\"TW1\""));

        // Test timeout -> marks desync_suspected and refuses subsequent queries until explicit clear()
        let rx = monitor.subscribe();
        sess9.write("*ESR?", Duration::from_secs(1)).unwrap();
        while rx.try_recv().is_ok() {}
        let err = sess9.read_to_eoi(Duration::from_millis(100));
        assert!(matches!(err, Err(TransportError::Timeout(_))));
        assert!(
            sess9.is_desync_suspected(),
            "Prologix timeout must keep desync_suspected until explicit clear()"
        );
        assert!(matches!(
            sess9.query("*IDN?", Duration::from_millis(100)),
            Err(TransportError::DesyncSuspected)
        ));
        assert!(matches!(
            sess9.read_stb(),
            Err(TransportError::DesyncSuspected)
        ));

        sess9.clear().unwrap();
        assert!(!sess9.is_desync_suspected());

        let mut dirs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            dirs.push(ev.direction);
        }
        assert_eq!(dirs, vec![BusDirection::Error, BusDirection::Clear]);

        // Subsequent query with `u32::MAX` ms timeout succeeds cleanly (clamped to 3000ms slice per ++read eoi)
        let max_tmo = Duration::from_millis(u32::MAX as u64);
        sess9.write("*IDN?", max_tmo).unwrap();
        let rep_after = sess9.read_to_eoi(max_tmo).unwrap();
        assert_eq!(rep_after, "5720A_REPLY");
    }

    #[test]
    fn prologix_definite_length_binary_block_with_embedded_0x04_arrives_intact() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        // Build a 3007-byte IEEE 488.2 definite-length block: `#43000` + 3000 bytes (containing
        // multiple 0x04 bytes including near byte 10) + `\n`, followed by Prologix EOT `0x04`.
        let mut expected = Vec::with_capacity(3007);
        expected.extend_from_slice(b"#43000");
        for i in 0..3000usize {
            let byte = if i == 4 || i == 100 || i == 1500 || i == 2999 {
                0x04u8
            } else {
                ((i % 251) as u8).max(0x20)
            };
            expected.push(byte);
        }
        expected.push(b'\n');
        assert_eq!(expected.len(), 3007);
        let wire_reply = {
            let mut w = expected.clone();
            w.push(0x04); // Prologix EOT sentinel after the complete block
            w
        };

        thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            for _ in 0..7 {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line.starts_with("++read eoi") {
                    // Send in small chunks so the embedded 0x04 at index 10 arrives first.
                    for chunk in wire_reply.chunks(64) {
                        stream.write_all(chunk).unwrap();
                    }
                    stream.flush().unwrap();
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: None,
        };
        let link = pool.get_or_connect(&cfg).unwrap();
        let monitor = BusMonitor::new();
        let mut sess =
            PrologixSession::new("5720A".into(), cfg, WriteGateMode::ReadOnly, link, monitor)
                .unwrap();

        sess.write("*IDN?", Duration::from_secs(1)).unwrap();
        let got = sess.read_bytes_to_eoi(Duration::from_secs(2)).unwrap();
        assert_eq!(got.len(), expected.len());
        assert_eq!(got, expected);
    }

    #[test]
    fn prologix_disconnect_before_reply_emits_bus_error_event() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            for _ in 0..7 {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            // Wait for ++addr + query + ++read eoi, then drop the TCP socket abruptly.
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line.starts_with("++read eoi") {
                    drop(reader);
                    drop(stream);
                    break;
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: None,
        };
        let link = pool.get_or_connect(&cfg).unwrap();
        let monitor = BusMonitor::new();
        let rx = monitor.subscribe();
        let mut sess =
            PrologixSession::new("5720A".into(), cfg, WriteGateMode::ReadOnly, link, monitor)
                .unwrap();

        let err = sess.query("TEMP?", Duration::from_secs(1));
        assert!(err.is_err());

        let mut dirs = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            dirs.push(ev.direction);
        }
        assert!(
            dirs.contains(&BusDirection::Error),
            "expected BusDirection::Error in bus log on disconnect, got {dirs:?}"
        );
    }

    #[test]
    fn prologix_validates_secondary_address_range_96_to_126() {
        assert!(validate_prologix_address(9, None).is_ok());
        assert!(validate_prologix_address(9, Some(96)).is_ok());
        assert!(validate_prologix_address(9, Some(126)).is_ok());
        assert!(validate_prologix_address(9, Some(1)).is_err());
        assert!(validate_prologix_address(9, Some(0)).is_err());
        assert!(validate_prologix_address(9, Some(95)).is_err());
        assert!(validate_prologix_address(9, Some(127)).is_err());
        assert!(validate_prologix_address(31, None).is_err());

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::spawn(move || {
            let (_stream, _) = listener.accept().unwrap();
            thread::sleep(Duration::from_millis(200));
        });

        let pool = SharedPrologixPool::new();
        let bad_cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: Some(1),
        };
        let link = pool.get_or_connect(&bad_cfg).unwrap();
        let err = PrologixSession::new(
            "BAD_SAD".into(),
            bad_cfg,
            WriteGateMode::ReadOnly,
            link,
            BusMonitor::new(),
        );
        assert!(
            err.is_err(),
            "PrologixSession::new must reject SAD outside 96..=126"
        );
    }

    #[test]
    fn prologix_drains_late_reply_before_next_query() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            for _ in 0..7 {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line.starts_with("++clr") {
                    // Simulate a late reply arriving after clear()'s 50 ms quiet window.
                    thread::sleep(Duration::from_millis(90));
                    let _ = stream.write_all(b"LATE_STALE_REPLY\r\n\x04");
                    let _ = stream.flush();
                } else if line.starts_with("++read eoi") {
                    let _ = stream.write_all(b"FRESH_REPLY\r\n\x04");
                    let _ = stream.flush();
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: None,
        };
        let link = pool.get_or_connect(&cfg).unwrap();
        let mut sess = PrologixSession::new(
            "5720A".into(),
            cfg,
            WriteGateMode::ReadOnly,
            link,
            BusMonitor::new(),
        )
        .unwrap();

        sess.clear().unwrap();
        // Wait until the late reply has landed in the TCP receive buffer.
        thread::sleep(Duration::from_millis(140));
        let reply = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(
            reply, "FRESH_REPLY",
            "Late reply sitting on TCP link must be drained before next query"
        );

        drop(sess);
        drop(pool);
        let _ = srv.join();
    }

    #[test]
    fn prologix_timeout_refuses_next_query_until_clear_and_never_returns_late_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            for _ in 0..7 {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            let mut saw_clear = false;
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                if line.starts_with("++clr") {
                    saw_clear = true;
                    // Late reply arrives shortly after clear within the quiet drain window.
                    thread::sleep(Duration::from_millis(60));
                    let _ = stream.write_all(b"LATE_STALE_REPLY\r\n\x04");
                    let _ = stream.flush();
                } else if line.starts_with("++read eoi") {
                    if !saw_clear {
                        // First query times out: stay silent past 80 ms timeout.
                        thread::sleep(Duration::from_millis(160));
                    } else {
                        let _ = stream.write_all(b"FRESH_AFTER_CLEAR\r\n\x04");
                        let _ = stream.flush();
                    }
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: None,
        };
        let link = pool.get_or_connect(&cfg).unwrap();
        let mut sess = PrologixSession::new(
            "5720A".into(),
            cfg,
            WriteGateMode::ReadOnly,
            link,
            BusMonitor::new(),
        )
        .unwrap();

        let err = sess.query("*IDN?", Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        assert!(sess.is_desync_suspected());

        // Subsequent query without clear() MUST be refused with DesyncSuspected.
        let refused = sess.query("*IDN?", Duration::from_secs(1)).unwrap_err();
        assert!(matches!(refused, TransportError::DesyncSuspected));

        // Explicit clear() drains the late reply and recovers cleanly.
        sess.clear().unwrap();
        assert!(!sess.is_desync_suspected());
        let reply = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(reply, "FRESH_AFTER_CLEAR");

        drop(sess);
        drop(pool);
        let _ = srv.join();
    }

    #[test]
    fn prologix_post_timeout_mav_drain_discards_late_reply_retained_across_clear() {
        use std::collections::VecDeque;
        use std::sync::Arc;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let queue: Arc<Mutex<VecDeque<String>>> = Arc::new(Mutex::new(VecDeque::new()));
        let q_srv = queue.clone();

        let srv = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            for _ in 0..7 {
                line.clear();
                reader.read_line(&mut line).unwrap();
            }
            loop {
                line.clear();
                if reader.read_line(&mut line).unwrap_or(0) == 0 {
                    break;
                }
                let trimmed = line.trim();
                if trimmed.starts_with("++spoll") {
                    let has_data = !q_srv.lock().is_empty();
                    let stb = if has_data { 0x10u8 } else { 0x00u8 };
                    let _ = stream.write_all(format!("{stb}\r\n").as_bytes());
                    let _ = stream.flush();
                } else if trimmed.starts_with("++clr") {
                    // Non-standard instrument: ignores device clear and keeps late reply timer!
                } else if trimmed.starts_with("++read eoi") {
                    let next = q_srv.lock().pop_front();
                    if let Some(msg) = next {
                        let _ = stream.write_all(format!("{msg}\r\n\x04").as_bytes());
                        let _ = stream.flush();
                    } else {
                        thread::sleep(Duration::from_millis(160));
                    }
                } else if trimmed == "*IDN?" {
                    // Q1 times out with no reply yet; the test deterministically injects
                    // STALE_Q1_REPLY into `queue` after Q2 completes so CI scheduler jitter
                    // can never race Q2 against a wall-clock sleep.
                } else if trimmed == "MEAS?" {
                    q_srv.lock().push_back("REPLY_A".into());
                } else if trimmed == "TEMP?" {
                    q_srv.lock().push_back("REPLY_B".into());
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 9,
            sad: None,
        };
        let link = pool.get_or_connect(&cfg).unwrap();
        let mut sess = PrologixSession::new(
            "LEGACY_INST".into(),
            cfg,
            WriteGateMode::ReadOnly,
            link,
            BusMonitor::new(),
        )
        .unwrap();

        let err = sess.query("*IDN?", Duration::from_millis(80)).unwrap_err();
        assert!(matches!(err, TransportError::Timeout(_)));
        sess.clear().unwrap();

        let r2 = sess.query("MEAS?", Duration::from_secs(1)).unwrap();
        assert_eq!(r2, "REPLY_A");

        // Deterministically simulate STALE_Q1_REPLY landing in the instrument output buffer
        // (setting IEEE-488.2 STB MAV = 0x10) after Q2 completes.
        queue.lock().push_back("STALE_Q1_REPLY".into());

        // Q3 must drain STALE_Q1_REPLY via MAV check before sending TEMP? and return REPLY_B.
        let r3 = sess.query("TEMP?", Duration::from_secs(1)).unwrap();
        assert_eq!(r3, "REPLY_B");
        assert!(
            queue.lock().is_empty(),
            "All queued replies including STALE_Q1_REPLY must be consumed"
        );

        drop(sess);
        drop(pool);
        let _ = srv.join();
    }
}
