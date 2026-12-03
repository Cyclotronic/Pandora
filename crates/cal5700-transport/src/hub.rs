use crate::journal::BusMonitor;
use crate::prologix::{PrologixSession, SharedPrologixPool};
use crate::sim::{SimBench, SimSession};
use crate::visa::{scan_visa_resources, VisaSession};
use crate::vxi11::Vxi11Session;
use crate::{DiscoveredResource, EndpointConfig, GpibSession, TransportError, WriteGateMode};
use parking_lot::Mutex;
use std::sync::Arc;

#[derive(Clone)]
pub struct TransportHub {
    pub monitor: BusMonitor,
    pub prologix_pool: SharedPrologixPool,
    pub sim_bench: Arc<Mutex<SimBench>>,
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
        }
    }

    /// Scans Host VISA (`?*::INSTR`) and returns discovered endpoints for the GUI picker.
    pub fn discover_visa_resources(&self) -> Result<Vec<DiscoveredResource>, TransportError> {
        scan_visa_resources()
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
        match endpoint {
            EndpointConfig::Visa { ref resource } => {
                let mut sess =
                    VisaSession::new_for_target(target_name, resource, Some(self.monitor.clone()))?;
                sess.set_gate_mode(initial_gate);
                Ok(Box::new(sess))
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
                Ok(Box::new(sess))
            }
            EndpointConfig::Vxi11Lan {
                ref host,
                ref interface,
                pad,
            } => {
                let mut sess = Vxi11Session::new_for_target(
                    target_name,
                    host,
                    interface,
                    pad,
                    self.monitor.clone(),
                )?;
                sess.set_gate_mode(initial_gate);
                Ok(Box::new(sess))
            }
            EndpointConfig::Simulated { pad, .. } => Ok(Box::new(SimSession::with_monitor(
                target_name,
                endpoint,
                initial_gate,
                self.sim_bench.clone(),
                pad,
                self.monitor.clone(),
            ))),
        }
    }
}
