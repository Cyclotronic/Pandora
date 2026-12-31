use crate::{
    BusDirection, BusEvent, BusMonitor, EndpointConfig, GpibSession, TransportError, WriteGateMode,
};
use chrono::Utc;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Default idle TTL for pooled Prologix TCP links so idle gateways are not held
/// open indefinitely between infrequent scheduled polls.
pub const DEFAULT_PROLOGIX_TCP_IDLE_TTL: Duration = Duration::from_secs(30);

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
    fn shutdown(&mut self) {
        if let LinkHandle::Tcp(s) = self {
            let _ = s.shutdown(Shutdown::Both);
        }
    }

    fn is_tcp(&self) -> bool {
        matches!(self, LinkHandle::Tcp(_))
    }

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
    pub broken: bool,
    pub last_used: Instant,
}

#[derive(Clone)]
pub struct SharedPrologixPool {
    links: Arc<Mutex<HashMap<String, Arc<Mutex<PrologixLinkState>>>>>,
    tcp_idle_ttl: Option<Duration>,
}

impl SharedPrologixPool {
    pub fn new() -> Self {
        Self::with_tcp_idle_ttl(Some(DEFAULT_PROLOGIX_TCP_IDLE_TTL))
    }

    /// Creates a `SharedPrologixPool` with an explicit idle TTL for TCP links (`None` disables
    /// automatic idle expiration).
    pub fn with_tcp_idle_ttl(tcp_idle_ttl: Option<Duration>) -> Self {
        Self {
            links: Arc::new(Mutex::new(HashMap::new())),
            tcp_idle_ttl,
        }
    }

    fn endpoint_key(config: &EndpointConfig) -> Result<String, TransportError> {
        match config {
            EndpointConfig::PrologixEthernet { host, port, .. } => Ok(format!(
                "tcp://{}:{}",
                host.trim().to_ascii_lowercase(),
                port
            )),
            EndpointConfig::PrologixUsb { port_name, .. } => {
                Ok(format!("usb://{}", port_name.trim().to_uppercase()))
            }
            _ => Err(TransportError::Io(
                "Unsupported endpoint for Prologix".into(),
            )),
        }
    }

    /// Returns the number of currently active (non-broken) pooled Prologix links.
    pub fn active_connection_count(&self) -> usize {
        let map = self.links.lock();
        map.values().filter(|link| !link.lock().broken).count()
    }

    pub fn get_or_connect(
        &self,
        config: &EndpointConfig,
    ) -> Result<Arc<Mutex<PrologixLinkState>>, TransportError> {
        let key = Self::endpoint_key(config)?;

        let mut map = self.links.lock();
        if let Some(link) = map.get(&key).cloned() {
            let mut st = link.lock();
            let idle_expired = st.handle.is_tcp()
                && self
                    .tcp_idle_ttl
                    .is_some_and(|ttl| st.last_used.elapsed() >= ttl);
            if !st.broken && !idle_expired {
                st.last_used = Instant::now();
                return Ok(link.clone());
            }
            st.broken = true;
            st.handle.shutdown();
            drop(st);
            map.remove(&key);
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
            broken: false,
            last_used: Instant::now(),
        }));

        map.insert(key, state.clone());
        Ok(state)
    }

    /// Marks `failed_link` as broken, shuts down its underlying socket, and evicts it from the
    /// pool only if it is still the cached entry for `config` (so a late failure on an old handle
    /// never evicts a newly established healthy connection).
    pub fn evict_link(&self, config: &EndpointConfig, failed_link: &Arc<Mutex<PrologixLinkState>>) {
        {
            let mut st = failed_link.lock();
            st.broken = true;
            st.handle.shutdown();
        }
        let Ok(key) = Self::endpoint_key(config) else {
            return;
        };
        let mut map = self.links.lock();
        if map
            .get(&key)
            .is_some_and(|existing| Arc::ptr_eq(existing, failed_link))
        {
            map.remove(&key);
        }
    }

    /// Cleanly disconnects and removes the cached link for `config` only if no active
    /// `PrologixSession` currently holds a reference to it (`Arc::strong_count == 1`).
    /// Returns `true` if an idle link was closed.
    pub fn disconnect_idle_endpoint(&self, config: &EndpointConfig) -> bool {
        let Ok(key) = Self::endpoint_key(config) else {
            return false;
        };
        let removed = {
            let mut map = self.links.lock();
            if map
                .get(&key)
                .is_some_and(|link| Arc::strong_count(link) == 1)
            {
                map.remove(&key)
            } else {
                None
            }
        };
        if let Some(link) = removed {
            let mut st = link.lock();
            st.broken = true;
            st.handle.shutdown();
            true
        } else {
            false
        }
    }

    pub fn disconnect_endpoint(&self, config: &EndpointConfig) {
        let Ok(key) = Self::endpoint_key(config) else {
            return;
        };
        if let Some(link) = self.links.lock().remove(&key) {
            let mut st = link.lock();
            st.broken = true;
            st.handle.shutdown();
        }
    }

    pub fn disconnect_all(&self) {
        let drained: Vec<Arc<Mutex<PrologixLinkState>>> = {
            let mut map = self.links.lock();
            map.drain().map(|(_, link)| link).collect()
        };
        for link in drained {
            let mut st = link.lock();
            st.broken = true;
            st.handle.shutdown();
        }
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
    pool: Option<SharedPrologixPool>,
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
            pool: None,
            monitor,
            io_timeout: Duration::from_secs(5),
            post_timeout_mav_guard_until: None,
        })
    }

    /// Attaches the owning `SharedPrologixPool` so any fatal socket error or peer EOF
    /// immediately evicts the dead link from the pool and enables transparent one-shot reconnect.
    pub fn with_pool(mut self, pool: SharedPrologixPool) -> Self {
        self.pool = Some(pool);
        self
    }

    fn invalidate_link(&mut self) {
        {
            let mut st = self.link.lock();
            st.broken = true;
            st.handle.shutdown();
        }
        if let Some(pool) = &self.pool {
            pool.evict_link(&self.endpoint, &self.link);
        }
    }

    fn reconnect_after_stale_io(&mut self) -> Result<(), TransportError> {
        self.invalidate_link();
        let Some(pool) = self.pool.clone() else {
            return Err(TransportError::Io(
                "Prologix link lost (no connection pool available for reconnect)".into(),
            ));
        };
        let fresh = pool.get_or_connect(&self.endpoint)?;
        self.link = fresh;
        self.desync_suspected = false;
        Ok(())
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
        validate_prologix_address(self.pad, self.sad)?;

        for attempt in 0..2 {
            let start = Instant::now();
            let step_err: Option<TransportError> = {
                let mut link = self.link.lock();
                if link.broken {
                    Some(TransportError::Io("Prologix link is closed".into()))
                } else if let Err(e) = self.ensure_addr(&mut link) {
                    Some(e)
                } else {
                    let wire: &[u8] = if send_ifc {
                        b"++ifc\n++clr\n"
                    } else {
                        b"++clr\n"
                    };
                    if let Err(e) = link.handle.write_all(wire) {
                        Some(TransportError::Io(format!("Clear write error: {}", e)))
                    } else if let Err(e) = link.handle.flush() {
                        Some(TransportError::Io(format!("Clear flush error: {}", e)))
                    } else {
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
                                        "Prologix gateway closed connection during clear drain"
                                            .into(),
                                    ));
                                    break;
                                }
                                Ok(_) => {
                                    quiet_since = None;
                                }
                                Err(e)
                                    if e.kind() == ErrorKind::WouldBlock
                                        || e.kind() == ErrorKind::TimedOut =>
                                {
                                    let since = quiet_since.get_or_insert_with(Instant::now);
                                    if since.elapsed() >= quiet_target {
                                        break;
                                    }
                                }
                                Err(e) => {
                                    drain_err = Some(TransportError::Io(format!(
                                        "Clear drain error: {}",
                                        e
                                    )));
                                    break;
                                }
                            }
                        }

                        // Always restore sane link timeouts before returning so the shared adapter is never left at 15 ms.
                        let restore_tmo = Duration::from_millis(
                            link.current_tmo_ms.unwrap_or(2000).max(500) as u64,
                        );
                        let _ = link
                            .handle
                            .set_timeouts(restore_tmo, Duration::from_secs(2));
                        if drain_err.is_none() {
                            link.last_used = Instant::now();
                        }
                        drain_err
                    }
                }
            };

            if let Some(err) = step_err {
                if attempt == 0 && self.reconnect_after_stale_io().is_ok() {
                    continue;
                }
                self.invalidate_link();
                self.desync_suspected = true;
                return Err(err);
            }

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
            return Ok(());
        }
        unreachable!()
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

        validate_prologix_address(self.pad, self.sad)?;
        let payload = escape_prologix_payload(cmd);

        let start = Instant::now();
        for attempt in 0..2 {
            let io_err: Option<(TransportError, &'static str)> = {
                let mut link = self.link.lock();
                if link.broken {
                    Some((
                        TransportError::Io("Prologix link is closed".into()),
                        "link closed",
                    ))
                } else if let Err(e) = link.handle.drain_pending_input() {
                    Some((e, "pre-drain failed"))
                } else if let Err(e) = self.ensure_addr(&mut link) {
                    Some((e, "failed"))
                } else if let Err(e) = link.handle.write_all(&payload) {
                    Some((TransportError::Io(format!("Write error: {}", e)), "failed"))
                } else if let Err(e) = link.handle.flush() {
                    Some((TransportError::Io(format!("Flush error: {}", e)), "failed"))
                } else {
                    link.last_used = Instant::now();
                    None
                }
            };

            if let Some((err, stage)) = io_err {
                if attempt == 0 && self.reconnect_after_stale_io().is_ok() {
                    continue;
                }
                self.invalidate_link();
                self.desync_suspected = true;
                self.emit_error(
                    format!("write `{}` {stage}: {err}", cmd.trim()),
                    start.elapsed(),
                );
                return Err(err);
            }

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
            return Ok(());
        }
        unreachable!()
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
                if link.broken {
                    Err(TransportError::Io("Prologix link is closed".into()))
                } else {
                    let pre = if out.is_empty() {
                        link.handle.drain_pending_input()
                    } else {
                        Ok(0)
                    };
                    match pre {
                        Err(e) => Err(e),
                        Ok(_) => match self.ensure_addr(&mut link) {
                            Err(e) => Err(e),
                            Ok(()) => {
                                let tmo_res = if link.current_tmo_ms != Some(tmo_ms) {
                                    let cmd = format!("++read_tmo_ms {}\n", tmo_ms);
                                    link.handle
                                        .write_all(cmd.as_bytes())
                                        .map(|()| {
                                            link.current_tmo_ms = Some(tmo_ms);
                                        })
                                        .map_err(|e| {
                                            TransportError::Io(format!("TMO write error: {}", e))
                                        })
                                } else {
                                    Ok(())
                                };
                                match tmo_res {
                                    Err(e) => Err(e),
                                    Ok(()) => match link.handle.write_all(b"++read eoi\n") {
                                        Err(e) => Err(TransportError::Io(format!(
                                            "Read command error: {}",
                                            e
                                        ))),
                                        Ok(()) => {
                                            let _ = link.handle.flush();
                                            let r = self
                                                .read_until_eot_into(&mut link, step_tmo, &mut out);
                                            if r.is_ok() {
                                                link.last_used = Instant::now();
                                            }
                                            r
                                        }
                                    },
                                }
                            }
                        },
                    }
                }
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
                    if matches!(e, TransportError::Io(_)) {
                        self.invalidate_link();
                    }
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
        validate_prologix_address(self.pad, self.sad)?;
        let start = Instant::now();
        let read_tmo = self.io_timeout.max(Duration::from_secs(1));

        for attempt in 0..2 {
            let step_res: Result<String, (TransportError, bool)> = {
                let mut link = self.link.lock();
                if link.broken {
                    Err((TransportError::Io("Prologix link is closed".into()), true))
                } else if let Err(e) = link.handle.drain_pending_input() {
                    Err((e, true))
                } else if let Err(e) = self.ensure_addr(&mut link) {
                    Err((e, true))
                } else if let Err(e) = link.handle.write_all(b"++spoll\n") {
                    Err((
                        TransportError::Io(format!("Spoll write error: {}", e)),
                        true,
                    ))
                } else if let Err(e) = link.handle.flush() {
                    Err((
                        TransportError::Io(format!("Spoll flush error: {}", e)),
                        true,
                    ))
                } else {
                    match self.read_line(&mut link, read_tmo) {
                        Ok(r) => {
                            link.last_used = Instant::now();
                            Ok(r)
                        }
                        Err(e) => {
                            let is_io = matches!(e, TransportError::Io(_));
                            Err((e, is_io))
                        }
                    }
                }
            };

            let reply = match step_res {
                Ok(r) => r,
                Err((err, is_io)) => {
                    if is_io && attempt == 0 && self.reconnect_after_stale_io().is_ok() {
                        continue;
                    }
                    if is_io {
                        self.invalidate_link();
                    }
                    self.desync_suspected = true;
                    self.emit_error(format!("read_stb failed: {err}"), start.elapsed());
                    return Err(err);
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
            return Ok(val);
        }
        unreachable!()
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        self.clear_with_ifc(false)
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        validate_prologix_address(self.pad, self.sad)?;
        let start = Instant::now();
        let io_err: Option<TransportError> = {
            let mut link = self.link.lock();
            if link.broken {
                Some(TransportError::Io("Prologix link is closed".into()))
            } else if let Err(e) = self.ensure_addr(&mut link) {
                Some(e)
            } else if let Err(e) = link.handle.write_all(b"++loc\n") {
                Some(TransportError::Io(format!("++loc write error: {}", e)))
            } else if let Err(e) = link.handle.flush() {
                Some(TransportError::Io(format!("++loc flush error: {}", e)))
            } else {
                link.last_used = Instant::now();
                None
            }
        };
        if let Some(err) = io_err {
            self.invalidate_link();
            self.emit_error(format!("go_local failed: {err}"), start.elapsed());
            return Err(err);
        }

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

    #[test]
    fn prologix_pool_evicts_peer_closed_socket_and_reconnects_cleanly() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let accepted_srv = accepted.clone();

        // Mock Prologix gateway that handles one query per TCP connection and immediately closes
        // the socket after replying (simulating a gateway idle timeout / peer reset between polls).
        let srv = thread::spawn(move || {
            for conn_idx in 0..2usize {
                let (mut stream, _) = listener.accept().unwrap();
                accepted_srv.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                // Expect full 7-line Prologix init sequence on EVERY fresh connection.
                for _ in 0..7 {
                    line.clear();
                    assert!(
                        reader.read_line(&mut line).unwrap() > 0,
                        "connection {conn_idx}: expected init line"
                    );
                    assert!(
                        line.starts_with("++"),
                        "expected ++ init line, got `{line}`"
                    );
                }
                let mut last_cmd = String::new();
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    let trimmed = line.trim();
                    if trimmed.starts_with("++read eoi") {
                        let reply = format!("HP3458A_CONN_{conn_idx}_{last_cmd}\r\n\x04");
                        stream.write_all(reply.as_bytes()).unwrap();
                        stream.flush().unwrap();
                        // Immediately close the peer socket after the first reply on conn 0
                        // to simulate a peer-closed / reset TCP socket before the next poll.
                        if conn_idx == 0 {
                            let _ = stream.shutdown(Shutdown::Both);
                            break;
                        }
                    } else if trimmed.starts_with("++") {
                        // control directive
                    } else {
                        last_cmd = trimmed.to_string();
                    }
                }
            }
        });

        let pool = SharedPrologixPool::new();
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 22,
            sad: None,
        };

        // Poll 1 opens connection #0 and succeeds.
        let link1 = pool.get_or_connect(&cfg).unwrap();
        let mut sess1 = PrologixSession::new(
            "3458A".into(),
            cfg.clone(),
            WriteGateMode::ReadOnly,
            link1,
            BusMonitor::new(),
        )
        .unwrap()
        .with_pool(pool.clone());
        let r1 = sess1.query("ID?", Duration::from_secs(1)).unwrap();
        assert_eq!(r1, "HP3458A_CONN_0_ID?");
        drop(sess1);

        // Wait briefly for the server's FIN to arrive on the cached socket.
        thread::sleep(Duration::from_millis(50));

        // Poll 2 gets the cached (now peer-closed) handle from the pool, detects EOF/reset,
        // evicts the dead socket, transparently reconnects & re-initializes (connection #1),
        // and succeeds on the first try without app restart.
        let link2 = pool.get_or_connect(&cfg).unwrap();
        let mut sess2 = PrologixSession::new(
            "3458A".into(),
            cfg.clone(),
            WriteGateMode::ReadOnly,
            link2,
            BusMonitor::new(),
        )
        .unwrap()
        .with_pool(pool.clone());
        let r2 = sess2.query("ID?", Duration::from_secs(1)).unwrap();
        assert_eq!(r2, "HP3458A_CONN_1_ID?");
        assert_eq!(accepted.load(Ordering::SeqCst), 2);

        drop(sess2);
        // Idle disconnect closes the pooled TCP socket cleanly once no session holds it.
        assert!(pool.disconnect_idle_endpoint(&cfg));
        assert_eq!(pool.active_connection_count(), 0);

        let _ = srv.join();
    }

    #[test]
    fn prologix_pool_idle_disconnect_and_ttl_expiry_release_gateway_socket() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(AtomicUsize::new(0));
        let closed = Arc::new(AtomicUsize::new(0));
        let accepted_srv = accepted.clone();
        let closed_srv = closed.clone();

        let srv = thread::spawn(move || {
            for _ in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                accepted_srv.fetch_add(1, Ordering::SeqCst);
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                for _ in 0..7 {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                }
                loop {
                    line.clear();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        break;
                    }
                    if line.trim().starts_with("++read eoi") {
                        let _ = stream.write_all(b"HP3458A\r\n\x04");
                        let _ = stream.flush();
                    }
                }
                closed_srv.fetch_add(1, Ordering::SeqCst);
            }
        });

        let pool = SharedPrologixPool::with_tcp_idle_ttl(Some(Duration::from_millis(60)));
        let cfg = EndpointConfig::PrologixEthernet {
            host: "127.0.0.1".into(),
            port,
            pad: 22,
            sad: None,
        };

        // Active session prevents premature idle disconnect.
        let link1 = pool.get_or_connect(&cfg).unwrap();
        let mut sess1 = PrologixSession::new(
            "3458A".into(),
            cfg.clone(),
            WriteGateMode::ReadOnly,
            link1,
            BusMonitor::new(),
        )
        .unwrap()
        .with_pool(pool.clone());
        assert_eq!(
            sess1.query("ID?", Duration::from_secs(1)).unwrap(),
            "HP3458A"
        );
        assert!(
            !pool.disconnect_idle_endpoint(&cfg),
            "must not disconnect while a PrologixSession still holds the link"
        );
        assert_eq!(pool.active_connection_count(), 1);
        drop(sess1);

        // Once the session is dropped, idle disconnect closes the socket cleanly.
        assert!(pool.disconnect_idle_endpoint(&cfg));
        assert_eq!(pool.active_connection_count(), 0);
        let deadline = Instant::now() + Duration::from_secs(1);
        while closed.load(Ordering::SeqCst) < 1 && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(closed.load(Ordering::SeqCst), 1);

        // Next poll opens connection #2 cleanly.
        let link2 = pool.get_or_connect(&cfg).unwrap();
        let mut sess2 = PrologixSession::new(
            "3458A".into(),
            cfg.clone(),
            WriteGateMode::ReadOnly,
            link2,
            BusMonitor::new(),
        )
        .unwrap()
        .with_pool(pool.clone());
        assert_eq!(
            sess2.query("ID?", Duration::from_secs(1)).unwrap(),
            "HP3458A"
        );
        drop(sess2);

        // Sleeping past tcp_idle_ttl causes the next get_or_connect to drop the idle socket
        // and open connection #3 automatically.
        thread::sleep(Duration::from_millis(80));
        let link3 = pool.get_or_connect(&cfg).unwrap();
        let mut sess3 = PrologixSession::new(
            "3458A".into(),
            cfg.clone(),
            WriteGateMode::ReadOnly,
            link3,
            BusMonitor::new(),
        )
        .unwrap()
        .with_pool(pool.clone());
        assert_eq!(
            sess3.query("ID?", Duration::from_secs(1)).unwrap(),
            "HP3458A"
        );
        drop(sess3);
        assert!(pool.disconnect_idle_endpoint(&cfg));

        let _ = srv.join();
        assert_eq!(accepted.load(Ordering::SeqCst), 3);
        assert_eq!(closed.load(Ordering::SeqCst), 3);
    }
}
