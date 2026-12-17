use crate::gate::{check_datron_r2d2_stateful, DatronSessionGateState};
use crate::journal::BusMonitor;
use crate::prologix::{PrologixSession, SharedPrologixPool};
use crate::sim::{SimBench, SimSession};
use crate::visa::{scan_visa_resources, VisaSession};
use crate::vxi11::Vxi11Session;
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
        check_datron_r2d2_stateful(cmd, mode, &mut self.datron_state)?;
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
        check_datron_r2d2_stateful(cmd, mode, &mut self.datron_state)?;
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

    fn clear(&mut self) -> Result<(), TransportError> {
        let _guard = self.bus_lock.lock();
        self.datron_state.reset();
        self.inner.clear()
    }

    fn go_local(&mut self) -> Result<(), TransportError> {
        let _guard = self.bus_lock.lock();
        self.inner.go_local()
    }
}

#[derive(Clone)]
pub struct TransportHub {
    pub monitor: BusMonitor,
    pub prologix_pool: SharedPrologixPool,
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

    /// Closes any pooled gateway sockets or COM port handles (e.g. Prologix TCP/USB) so external
    /// applications can claim the adapter after disconnecting.
    pub fn close_pooled_connections(&self) {
        self.prologix_pool.disconnect_all();
    }

    /// Opens a `GpibSession` for any supported backend (`Visa`, `PrologixEthernet`,
    /// `PrologixUsb`, `Vxi11Lan`, or `Simulated`), automatically wiring `BusMonitor`
    /// and sharing Prologix sockets/handles when multiple instruments share one gateway.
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
            } => {
                let mut sess = Vxi11Session::new_for_target_with_timeout(
                    target_name,
                    host,
                    interface,
                    pad,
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
        }))
    }
}
