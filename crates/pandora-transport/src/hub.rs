use crate::gate::{
    check_datron_r2d2_stateful_with_envelope, check_gate_with_envelope, DatronSessionGateState,
    ProtectionEnvelope,
};
use crate::journal::BusMonitor;
use crate::lxi::LxiRawSession;
use crate::prologix::{PrologixSession, SharedPrologixPool};
use crate::sim::{SimBench, SimSession};
use crate::visa::{scan_visa_resources, VisaSession};
use crate::vxi11::{Vxi11ConnectionPool, Vxi11InterfaceSession};
use crate::{DiscoveredResource, EndpointConfig, GpibSession, TransportError, WriteGateMode};
use parking_lot::{Mutex, ReentrantMutex};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

/// Thin session wrapper that enforces two transport-wide invariants across every backend:
/// 1. Per-physical-bus serialization via `ReentrantMutex` at atomic GPIB call boundaries, so
///    out-of-band emergency standby and background monitors cannot race mid-transaction with
///    campaign workers (while allowing threads already holding `bus_lock_for` to re-enter safely).
/// 2. Stateful Datron R2D2 safety-gate tracking across separate writes (`F<n>` / `R<n>` / `M<v>` /
///    `A<n>` / `H<f>` / `O1`).
struct BusSerializedSession {
    inner: Box<dyn GpibSession>,
    bus_lock: Arc<ReentrantMutex<()>>,
    datron_state: DatronSessionGateState,
    protection_envelope: Option<ProtectionEnvelope>,
}

impl GpibSession for BusSerializedSession {
    fn target_name(&self) -> &str {
        self.inner.target_name()
    }

    fn endpoint(&self) -> &EndpointConfig {
        self.inner.endpoint()
    }

    fn gate_mode(&self) -> WriteGateMode {
        self.inner.gate_mode()
    }

    fn set_gate_mode(&mut self, mode: WriteGateMode) {
        self.inner.set_gate_mode(mode);
    }

    fn is_desync_suspected(&self) -> bool {
        self.inner.is_desync_suspected()
    }

    fn write(&mut self, cmd: &str, timeout: Duration) -> Result<(), TransportError> {
        let _guard = self.bus_lock.lock();
        let mode = self.inner.gate_mode();
        if self.protection_envelope.is_some() {
            check_gate_with_envelope(cmd, mode, self.protection_envelope.as_ref())?;
        }
        check_datron_r2d2_stateful_with_envelope(
            cmd,
            mode,
            &mut self.datron_state,
            self.protection_envelope.as_ref(),
        )?;
        self.inner.write(cmd, timeout)
    }

    fn read_to_eoi(&mut self, timeout: Duration) -> Result<String, TransportError> {
        let _guard = self.bus_lock.lock();
        self.inner.read_to_eoi(timeout)
    }

    fn read_bytes_to_eoi(&mut self, timeout: Duration) -> Result<Vec<u8>, TransportError> {
        let _guard = self.bus_lock.lock();
        self.inner.read_bytes_to_eoi(timeout)
    }

    fn query(&mut self, cmd: &str, timeout: Duration) -> Result<String, TransportError> {
        let _guard = self.bus_lock.lock();
        let mode = self.inner.gate_mode();
        if self.protection_envelope.is_some() {
            check_gate_with_envelope(cmd, mode, self.protection_envelope.as_ref())?;
        }
        check_datron_r2d2_stateful_with_envelope(
            cmd,
            mode,
            &mut self.datron_state,
            self.protection_envelope.as_ref(),
        )?;
        let reply = self.inner.query(cmd, timeout)?;
        if cmd.trim().eq_ignore_ascii_case("V2=") {
            self.datron_state.observe_v2_reply(&reply);
        }
        Ok(reply)
    }

    fn read_stb(&mut self) -> Result<u8, TransportError> {
        let _guard = self.bus_lock.lock();
        self.inner.read_stb()
    }

    fn read_stb_with_timeout(&mut self, timeout: Duration) -> Result<u8, TransportError> {
        let _guard = self.bus_lock.lock();
        self.inner.read_stb_with_timeout(timeout)
    }

    fn clear(&mut self) -> Result<(), TransportError> {
        let _guard = self.bus_lock.lock();
        self.datron_state.reset();
        self.inner.clear()
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let _guard = self.bus_lock.lock();
        self.inner.go_local()
    }

    fn set_protection_envelope(&mut self, envelope: Option<ProtectionEnvelope>) {
        let _guard = self.bus_lock.lock();
        self.protection_envelope = envelope;
    }
}

#[derive(Clone)]
pub struct TransportHub {
    pub monitor: BusMonitor,
    pub prologix_pool: SharedPrologixPool,
    pub vxi11_pool: Vxi11ConnectionPool,
    pub sim_bench: Arc<Mutex<SimBench>>,
    bus_locks: Arc<Mutex<HashMap<String, Arc<ReentrantMutex<()>>>>>,
}

impl Default for TransportHub {
    fn default() -> Self {
        Self::new()
    }
}

impl TransportHub {
    pub fn new() -> Self {
        Self {
            monitor: BusMonitor::new(),
            prologix_pool: SharedPrologixPool::new(),
            vxi11_pool: Vxi11ConnectionPool::new(),
            sim_bench: Arc::new(Mutex::new(SimBench::new())),
            bus_locks: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns a per-physical-bus mutex so concurrent background workers (such as continuous
    /// `CAL? 72` monitoring running alongside foreground bench polls or calibration campaigns)
    /// serialize cleanly when two instruments share the same GPIB interface or gateway.
    pub fn bus_lock_for(&self, endpoint: &EndpointConfig) -> Arc<ReentrantMutex<()>> {
        let key = match endpoint {
            EndpointConfig::Visa { resource } => {
                let r = resource.trim().to_ascii_lowercase();
                let parts: Vec<&str> = r.split("::").collect();
                if r.starts_with("tcpip") && parts.len() >= 3 {
                    let sub = parts[2].split(',').next().unwrap_or(parts[2]);
                    format!("visa://{}::{}::{sub}", parts[0], parts[1])
                } else {
                    let intf = parts.first().copied().unwrap_or("gpib0");
                    format!("visa://{intf}")
                }
            }
            EndpointConfig::PrologixEthernet { host, port, .. } => {
                format!("plx_tcp://{}:{port}", host.trim().to_ascii_lowercase())
            }
            EndpointConfig::PrologixUsb { port_name, .. } => {
                format!("plx_usb://{}", port_name.trim().to_ascii_lowercase())
            }
            EndpointConfig::Vxi11Lan {
                host, interface, ..
            } => format!(
                "vxi11://{}/{}",
                host.trim().to_ascii_lowercase(),
                interface.trim().to_ascii_lowercase()
            ),
            EndpointConfig::LxiRaw { host, port, .. } => {
                format!("lxi_raw://{}:{port}", host.trim().to_ascii_lowercase())
            }
            EndpointConfig::LxiVxi11 { host, device } => {
                let dev = device.trim();
                let dev_norm = if dev.is_empty() {
                    "inst0".to_string()
                } else {
                    dev.to_ascii_lowercase()
                };
                format!(
                    "lxi_vxi11://{}/{}",
                    host.trim().to_ascii_lowercase(),
                    dev_norm
                )
            }
            EndpointConfig::Simulated { .. } => "sim://bus".to_string(),
        };
        let mut map = self.bus_locks.lock();
        map.entry(key)
            .or_insert_with(|| Arc::new(ReentrantMutex::new(())))
            .clone()
    }

    /// Scans Host VISA (`?*::INSTR`) and returns discovered endpoints for the GUI picker.
    pub fn discover_visa_resources(&self) -> Result<Vec<DiscoveredResource>, TransportError> {
        scan_visa_resources()
    }

    /// Closes any pooled gateway sockets or COM port handles (e.g. Prologix TCP/USB, VXI-11)
    /// so external applications can claim the adapter after disconnecting.
    pub fn close_pooled_connections(&self) {
        self.prologix_pool.disconnect_all();
        self.vxi11_pool.disconnect_all();
    }

    /// Opens a VXI-11.2 GPIB Interface Session (e.g. `"gpib0"`) sharing the hub's connection pool.
    pub fn open_vxi11_interface_session(
        &self,
        host: &str,
        interface: &str,
        connect_timeout: Duration,
    ) -> Result<Vxi11InterfaceSession, TransportError> {
        self.vxi11_pool.open_interface_session(
            host,
            interface,
            connect_timeout,
            self.monitor.clone(),
        )
    }

    /// Opens a `GpibSession` for any supported backend (`Visa`, `PrologixEthernet`,
    /// `PrologixUsb`, `Vxi11Lan`, `LxiRaw`, `LxiVxi11`, or `Simulated`), automatically wiring
    /// `BusMonitor` and sharing Prologix sockets/handles when multiple instruments share one gateway.
    pub fn open_session(
        &self,
        target_name: &str,
        endpoint: EndpointConfig,
        initial_gate: WriteGateMode,
    ) -> Result<Box<dyn GpibSession>, TransportError> {
        self.open_session_with_timeout(
            target_name,
            endpoint,
            initial_gate,
            std::time::Duration::from_secs(6),
        )
    }

    pub fn open_session_with_timeout(
        &self,
        target_name: &str,
        endpoint: EndpointConfig,
        initial_gate: WriteGateMode,
        connect_timeout: std::time::Duration,
    ) -> Result<Box<dyn GpibSession>, TransportError> {
        let bus_lock = self.bus_lock_for(&endpoint);
        let inner: Box<dyn GpibSession> = match endpoint {
            EndpointConfig::Visa { ref resource } => {
                let mut sess =
                    VisaSession::new_for_target(target_name, resource, Some(self.monitor.clone()))?;
                sess.set_gate_mode(initial_gate);
                Box::new(sess)
            }
            EndpointConfig::PrologixEthernet { .. } | EndpointConfig::PrologixUsb { .. } => {
                let link = self.prologix_pool.get_or_connect(&endpoint)?;
                let sess = PrologixSession::new(
                    target_name.to_string(),
                    endpoint,
                    initial_gate,
                    link,
                    self.monitor.clone(),
                )?;
                Box::new(sess)
            }
            EndpointConfig::Vxi11Lan {
                ref host,
                ref interface,
                pad,
                sad,
            } => {
                let mut sess = self.vxi11_pool.open_gateway_session(
                    target_name,
                    host,
                    interface,
                    pad,
                    sad,
                    connect_timeout,
                    self.monitor.clone(),
                )?;
                sess.set_gate_mode(initial_gate);
                Box::new(sess)
            }
            EndpointConfig::LxiRaw {
                ref host,
                port,
                terminator,
            } => {
                let mut sess = LxiRawSession::new_for_target_with_timeout(
                    target_name,
                    host,
                    port,
                    terminator,
                    connect_timeout,
                    self.monitor.clone(),
                )?;
                sess.set_gate_mode(initial_gate);
                Box::new(sess)
            }
            EndpointConfig::LxiVxi11 {
                ref host,
                ref device,
            } => {
                let mut sess = self.vxi11_pool.open_direct_lxi_session(
                    target_name,
                    host,
                    device,
                    connect_timeout,
                    self.monitor.clone(),
                )?;
                sess.set_gate_mode(initial_gate);
                Box::new(sess)
            }
            EndpointConfig::Simulated { pad, .. } => Box::new(SimSession::with_monitor(
                target_name,
                endpoint,
                initial_gate,
                self.sim_bench.clone(),
                pad,
                self.monitor.clone(),
            )),
        };
        Ok(Box::new(BusSerializedSession {
            inner,
            bus_lock,
            datron_state: DatronSessionGateState::default(),
            protection_envelope: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LxiTerminator;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    #[test]
    fn bus_lock_keys_distinct_for_lxi_raw_and_lxi_vxi11_endpoints() {
        let hub = TransportHub::new();

        let raw_a1 = hub.bus_lock_for(&EndpointConfig::LxiRaw {
            host: "192.0.2.10".to_string(),
            port: 5025,
            terminator: LxiTerminator::Lf,
        });
        let raw_a2 = hub.bus_lock_for(&EndpointConfig::LxiRaw {
            host: " 192.0.2.10 ".to_string(),
            port: 5025,
            terminator: LxiTerminator::CrLf,
        });
        let raw_b = hub.bus_lock_for(&EndpointConfig::LxiRaw {
            host: "192.0.2.10".to_string(),
            port: 5026,
            terminator: LxiTerminator::Lf,
        });
        assert!(Arc::ptr_eq(&raw_a1, &raw_a2));
        assert!(!Arc::ptr_eq(&raw_a1, &raw_b));

        let vxi_a1 = hub.bus_lock_for(&EndpointConfig::LxiVxi11 {
            host: "192.0.2.11".to_string(),
            device: "inst0".to_string(),
        });
        let vxi_a2 = hub.bus_lock_for(&EndpointConfig::LxiVxi11 {
            host: "192.0.2.11".to_string(),
            device: " INST0 ".to_string(),
        });
        let vxi_b = hub.bus_lock_for(&EndpointConfig::LxiVxi11 {
            host: "192.0.2.11".to_string(),
            device: "inst1".to_string(),
        });
        assert!(Arc::ptr_eq(&vxi_a1, &vxi_a2));
        assert!(!Arc::ptr_eq(&vxi_a1, &vxi_b));
        assert!(!Arc::ptr_eq(&raw_a1, &vxi_a1));
    }

    #[test]
    fn hub_opens_lxi_raw_session_with_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) > 0 {
                let _ = stream.write_all(b"KEYSIGHT,34465A,MY59000001,A.02.17\n");
            }
        });

        let hub = TransportHub::new();
        let mut sess = hub
            .open_session_with_timeout(
                "34465A",
                EndpointConfig::LxiRaw {
                    host: "127.0.0.1".to_string(),
                    port,
                    terminator: LxiTerminator::Lf,
                },
                WriteGateMode::ReadOnly,
                Duration::from_secs(2),
            )
            .unwrap();
        let idn = sess.query("*IDN?", Duration::from_secs(1)).unwrap();
        assert_eq!(idn, "KEYSIGHT,34465A,MY59000001,A.02.17");
        drop(sess);
        handle.join().unwrap();
    }
}
