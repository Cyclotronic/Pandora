//! Embedded HTTP/1.1 + JSON Web Server and shared headless runtime for **Pandora Parametric Analyzer (PPA)**.
//!
//! Designed to run cleanly on headless Linux/Windows/macOS servers (including Raspberry Pi / ARM64)
//! alongside the interactive CLI-TUI or desktop GUI, hosting the complete interactive PPA web UI
//! on a TCP port (`127.0.0.1:6381` by default, or any `--web ADDR:PORT`).
//!
//! Security model mirrors `crates/pandora-gui/src/web_server.rs`:
//! - By default no Control PIN is set, and both loopback and non-loopback binds (`0.0.0.0:...`)
//!   serve state and control routes without sign-in.
//! - The operator may enable an optional Control PIN (`--set-pin`). Once configured, every state
//!   and control route requires `X-Pandora-Token` or `X-Pandora-Pin`.
//! - `POST /api/emergency-off` remains PIN-free for operator safety while enforcing `Host` and
//!   `Origin` checks.

use crate::updater::APP_VERSION_TAG;
use crate::web_server::validate_lan_bind_security;
use pandora_core::vi_export::{export_family_pdf, export_family_xlsx};
use pandora_core::vi_tracer::{
    export_family_csv, extract_vi_parameters, spawn_vi_tracer_worker, ManualBusOpKind,
    ViCurveFamily, ViCurveTrace, ViSamplePoint, ViTestTopology, ViTracerChannels, ViTracerCommand,
    ViTracerConfig, ViTracerEvent, DEFAULT_PPA_WEB_PORT,
};
use pandora_instruments::scanner::GpibScanHit;
use pandora_instruments::smu::sim_dut::SimDutProfile;
use pandora_instruments::smu::SmuFamily;
use pandora_instruments::HardwareStateCertainty;
use pandora_transport::{resolve_app_path, BusEvent};
use serde::Deserialize;
use std::collections::hash_map::RandomState;
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, UNIX_EPOCH};

const PPA_WEB_UI_HTML: &str = include_str!("ppa_web_ui.html");
const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_ACTIVE_CONNECTIONS: usize = 64;
const LOOPBACK_EMERGENCY_RESERVE: usize = 16;
const HEADER_DEADLINE: Duration = Duration::from_secs(3);
const TOTAL_DEADLINE: Duration = Duration::from_secs(10);
const SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
const MAX_SESSIONS: usize = 32;
const MAX_RETAINED_BUS_EVENTS: usize = 10_000;
const CSP_HEADER: &str = "default-src 'self' 'unsafe-inline'; frame-ancestors 'none'";

static PPA_TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Default all-interfaces TCP bind address for `Pandora-PPA`.
pub fn default_ppa_web_bind() -> String {
    format!("0.0.0.0:{DEFAULT_PPA_WEB_PORT}")
}

/// Loads `Pandora-PPA` config from `custom_path` or default `Pandora-PPA.local.json`
/// (with automatic fallback migration from `Pandora-Characterization.local.json`).
pub fn load_ppa_config(custom_path: Option<&Path>) -> ViTracerConfig {
    if let Some(p) = custom_path {
        if let Ok(text) = std::fs::read_to_string(p) {
            if let Some(cfg) = parse_ppa_config_text(&text) {
                return cfg;
            }
        }
        return ViTracerConfig::default();
    }
    let primary = resolve_app_path(Path::new("Pandora-PPA.local.json"));
    if let Ok(text) = std::fs::read_to_string(&primary) {
        if let Some(cfg) = parse_ppa_config_text(&text) {
            return cfg;
        }
    }
    let legacy = resolve_app_path(Path::new("Pandora-Characterization.local.json"));
    if let Ok(text) = std::fs::read_to_string(&legacy) {
        if let Some(cfg) = parse_ppa_config_text(&text) {
            return cfg;
        }
    }
    ViTracerConfig::default()
}

pub fn parse_ppa_config_text(text: &str) -> Option<ViTracerConfig> {
    let raw: serde_json::Value = serde_json::from_str(text).ok()?;
    match pandora_core::record_upgrade::upgrade_ppa_settings_value(raw) {
        Ok((v, _)) => serde_json::from_value(v).ok(),
        Err(e) => {
            eprintln!("Pandora-PPA.local.json: not loaded: {e}");
            None
        }
    }
}

/// Atomically persists `ViTracerConfig` to `path` (temp file + rename).
pub fn save_ppa_config_to(cfg: &ViTracerConfig, path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &json).map_err(|e| e.to_string())?;
    if let Err(err) = std::fs::rename(&tmp, path) {
        // On Windows, rename fails if target already exists; fall back to direct write.
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(path, &json).map_err(|e| format!("{err}; fallback write failed: {e}"))?;
    }
    Ok(())
}

/// Thread-safe live PPA state shared between the background `ViTracerWorker`,
/// the embedded HTTP/JSON Web UI server, and the interactive CLI-TUI.
#[derive(Debug, Clone)]
pub struct SharedPpaState {
    pub config: ViTracerConfig,
    pub config_path: PathBuf,
    pub running: bool,
    pub state_certainty: HardwareStateCertainty,
    pub last_idn: String,
    pub status_banner: String,
    pub last_error: Option<String>,
    pub active_family: Option<ViCurveFamily>,
    pub live_traces: Vec<ViCurveTrace>,
    pub last_sample: Option<ViSamplePoint>,
    pub bus_events: VecDeque<BusEvent>,
    pub scan_running: bool,
    pub scan_progress_pad: u8,
    pub scan_hits: Vec<GpibScanHit>,
    pub manual_last_reply: Option<(bool, String)>,
    pub control_seq: u64,
}

impl SharedPpaState {
    pub fn new(config: ViTracerConfig, config_path: PathBuf) -> Self {
        Self {
            config,
            config_path,
            running: false,
            state_certainty: HardwareStateCertainty::Verified,
            last_idn: "Not queried yet (Simulated ready)".to_string(),
            status_banner:
                "STANDBY — Select instrument, verify channel mapping & compliance, then Run Sweep."
                    .to_string(),
            last_error: None,
            active_family: None,
            live_traces: Vec::new(),
            last_sample: None,
            bus_events: VecDeque::new(),
            scan_running: false,
            scan_progress_pad: 0,
            scan_hits: Vec::new(),
            manual_last_reply: None,
            control_seq: 1,
        }
    }

    pub fn apply_event(&mut self, ev: ViTracerEvent) {
        match ev {
            ViTracerEvent::RunStarted { run_id, config } => {
                self.running = true;
                self.last_error = None;
                self.live_traces.clear();
                self.last_sample = None;
                self.status_banner = format!(
                    "SWEEPING Run #{run_id} — {} ({})",
                    config.active_instrument_summary(),
                    config.topology.label()
                );
                self.control_seq = self.control_seq.saturating_add(1);
            }
            ViTracerEvent::TraceStarted {
                trace_idx,
                step_value,
                label,
                ..
            } => {
                if self.live_traces.len() <= trace_idx {
                    self.live_traces.push(ViCurveTrace {
                        trace_idx,
                        step_value,
                        label,
                        points: Vec::new(),
                    });
                }
            }
            ViTracerEvent::SampleMeasured(pt) => {
                if let Some(tr) = self.live_traces.get_mut(pt.trace_idx) {
                    tr.points.push(pt.clone());
                } else {
                    self.live_traces.push(ViCurveTrace {
                        trace_idx: pt.trace_idx,
                        step_value: pt.step_value,
                        label: format!("Trace #{}", pt.trace_idx + 1),
                        points: vec![pt.clone()],
                    });
                }
                self.last_sample = Some(pt);
            }
            ViTracerEvent::RunFinished {
                run_id,
                family,
                aborted,
            } => {
                self.running = false;
                self.live_traces = family.traces.clone();
                let total = family.extracted.total_points;
                self.active_family = Some(family);
                self.status_banner = if aborted {
                    if let Some(err) = self.last_error.as_deref() {
                        format!(
                            "ABORTED Run #{run_id} ({err}) — outputs OFF ({total} points captured)."
                        )
                    } else {
                        format!("ABORTED Run #{run_id} — outputs OFF ({total} points captured).")
                    }
                } else {
                    format!("COMPLETE Run #{run_id} — {total} points captured; outputs OFF.")
                };
                self.control_seq = self.control_seq.saturating_add(1);
            }
            ViTracerEvent::IdentityResult { idn, hp4142_slots } => {
                self.last_idn = idn.clone();
                if let Some(slots) = hp4142_slots {
                    self.config.hp4142_slots = slots;
                }
                self.status_banner = format!("Identity verified: {idn}");
                self.last_error = None;
                self.control_seq = self.control_seq.saturating_add(1);
            }
            ViTracerEvent::ManualBusResult {
                op,
                target,
                reply,
                elapsed_ms,
            } => match reply {
                Ok(text) => {
                    self.manual_last_reply =
                        Some((true, format!("[{op} {target} {elapsed_ms} ms] {text}")));
                }
                Err(err) => {
                    self.manual_last_reply = Some((
                        false,
                        format!("[{op} {target} FAILED {elapsed_ms} ms] {err}"),
                    ));
                }
            },
            ViTracerEvent::GpibScanProgress { pad, hit, .. } => {
                self.scan_progress_pad = pad;
                if let Some(h) = hit {
                    self.scan_hits.push(h);
                }
            }
            ViTracerEvent::GpibScanFinished {
                total_hits,
                cancelled,
            } => {
                self.scan_running = false;
                self.status_banner = if cancelled {
                    format!("GPIB bus scan cancelled ({total_hits} device(s) found).")
                } else {
                    format!("GPIB bus scan complete ({total_hits} device(s) found).")
                };
            }
            ViTracerEvent::HardwareState(cert) => {
                self.state_certainty = cert;
            }
            ViTracerEvent::Bus(b) => {
                if self.bus_events.len() >= MAX_RETAINED_BUS_EVENTS {
                    self.bus_events.pop_front();
                }
                self.bus_events.push_back(b);
            }
            ViTracerEvent::ServiceResult(res) => {
                self.status_banner = res.summary.clone();
                if !res.passed {
                    self.last_error = Some(res.summary);
                }
                self.control_seq = self.control_seq.saturating_add(1);
            }
            ViTracerEvent::FaultRecorded(fault) => {
                self.last_error = Some(format!(
                    "[{}] {}: {}",
                    fault.instrument_label, fault.code, fault.message
                ));
                self.control_seq = self.control_seq.saturating_add(1);
            }
            ViTracerEvent::StatusMessage(msg) => {
                self.status_banner = msg;
            }
            ViTracerEvent::Error(err) => {
                self.running = false;
                self.last_error = Some(err.clone());
                self.status_banner = format!("ERROR: {err}");
                self.control_seq = self.control_seq.saturating_add(1);
            }
        }
    }

    pub fn current_family_for_export(&self) -> Option<ViCurveFamily> {
        if let Some(fam) = &self.active_family {
            return Some(fam.clone());
        }
        if self.live_traces.is_empty() {
            return None;
        }
        let extracted = extract_vi_parameters(self.config.topology, &self.live_traces);
        Some(ViCurveFamily {
            run_id: 0,
            started_at: chrono::Utc::now(),
            completed_at: Some(chrono::Utc::now()),
            family: self.config.family,
            topology: self.config.topology,
            simulated: matches!(
                self.config.endpoint,
                pandora_transport::EndpointConfig::Simulated { .. }
            ),
            traces: self.live_traces.clone(),
            extracted,
        })
    }

    pub fn to_json_value(&self) -> serde_json::Value {
        let extracted = self
            .active_family
            .as_ref()
            .map(|f| f.extracted.clone())
            .unwrap_or_else(|| extract_vi_parameters(self.config.topology, &self.live_traces));
        let validation_issues = self.config.validate();
        let active_channels: Vec<serde_json::Value> = self
            .config
            .active_channels()
            .into_iter()
            .map(|ch| {
                serde_json::json!({
                    "channel_id": ch.channel_id,
                    "name": ch.label,
                    "max_v": ch.envelope.max_voltage_v,
                    "max_i": ch.envelope.max_current_a,
                    "supports_guard": ch.envelope.supports_guard,
                })
            })
            .collect();
        let certainty_str = match &self.state_certainty {
            HardwareStateCertainty::Verified => "Verified".to_string(),
            HardwareStateCertainty::LocalControlUnknown => "LocalControlUnknown".to_string(),
            HardwareStateCertainty::Unknown { reason } => format!("Unknown ({reason})"),
        };
        let families: Vec<serde_json::Value> = SmuFamily::ALL
            .iter()
            .map(|f| {
                serde_json::json!({
                    "id": serde_json::to_value(f).unwrap_or_default(),
                    "label": f.short_label(),
                })
            })
            .collect();
        let topologies: Vec<serde_json::Value> = ViTestTopology::ALL
            .iter()
            .map(|t| {
                serde_json::json!({
                    "id": serde_json::to_value(t).unwrap_or_default(),
                    "label": t.label(),
                })
            })
            .collect();
        let sim_duts: Vec<serde_json::Value> = SimDutProfile::ALL
            .iter()
            .map(|d| {
                serde_json::json!({
                    "id": serde_json::to_value(d).unwrap_or_default(),
                    "label": d.label(),
                })
            })
            .collect();
        let bus_tail: Vec<serde_json::Value> = self
            .bus_events
            .iter()
            .map(|ev| {
                serde_json::json!({
                    "seq": ev.seq,
                    "direction": format!("{:?}", ev.direction),
                    "target": ev.target,
                    "payload": ev.payload,
                })
            })
            .collect();

        serde_json::json!({
            "version": APP_VERSION_TAG,
            "control_seq": self.control_seq,
            "running": self.running,
            "state_certainty": certainty_str,
            "last_idn": self.last_idn,
            "status_banner": self.status_banner,
            "last_error": self.last_error,
            "instrument_summary": self.config.active_instrument_summary(),
            "topology_label": self.config.topology.label(),
            "endpoint_summary": self.config.endpoint.bus_summary(),
            "x_axis_label": self.config.topology.x_axis_label(),
            "y_axis_label": self.config.topology.y_axis_label(),
            "config": self.config,
            "live_traces": self.live_traces,
            "last_sample": self.last_sample,
            "extracted": extracted,
            "validation_issues": validation_issues,
            "active_channels": active_channels,
            "scan_running": self.scan_running,
            "scan_progress_pad": self.scan_progress_pad,
            "scan_hits": self.scan_hits,
            "manual_last_reply": self.manual_last_reply,
            "bus_events_total": self.bus_events.len(),
            "bus_events": bus_tail,
            "meta": {
                "families": families,
                "topologies": topologies,
                "sim_duts": sim_duts,
            }
        })
    }
}

/// Shared headless runtime connecting `ViTracerWorker`, `SharedPpaState`, Web UI, and CLI-TUI.
pub struct PpaRuntime {
    pub shared: Arc<RwLock<SharedPpaState>>,
    pub channels: ViTracerChannels,
    pump_stop: Arc<AtomicBool>,
    _pump_handle: Option<JoinHandle<()>>,
}

impl PpaRuntime {
    pub fn spawn(config: ViTracerConfig, config_path: PathBuf) -> Self {
        let channels = spawn_vi_tracer_worker();
        let shared = Arc::new(RwLock::new(SharedPpaState::new(config, config_path)));
        let pump_stop = Arc::new(AtomicBool::new(false));
        let pump_stop_clone = Arc::clone(&pump_stop);
        let shared_clone = Arc::clone(&shared);
        let ev_rx = channels.ev_rx.clone();

        let handle = thread::Builder::new()
            .name("pandora-ppa-event-pump".to_string())
            .spawn(move || {
                while !pump_stop_clone.load(Ordering::Relaxed) {
                    let mut drained = false;
                    while let Ok(ev) = ev_rx.try_recv() {
                        drained = true;
                        let mut g = shared_clone.write().unwrap_or_else(|e| e.into_inner());
                        g.apply_event(ev);
                    }
                    if !drained {
                        thread::sleep(Duration::from_millis(15));
                    }
                }
            })
            .ok();

        Self {
            shared,
            channels,
            pump_stop,
            _pump_handle: handle,
        }
    }

    pub fn snapshot(&self) -> SharedPpaState {
        self.shared
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn start_sweep(&self) -> Result<(), String> {
        let cfg = {
            let g = self.shared.read().unwrap_or_else(|e| e.into_inner());
            if g.running {
                return Err("Sweep is already running.".to_string());
            }
            g.config.clone()
        };
        if !cfg.family.is_smu() || !cfg.has_any_smu() {
            let msg = "At least one source is required to run.".to_string();
            let mut g = self.shared.write().unwrap_or_else(|e| e.into_inner());
            g.last_error = Some(msg.clone());
            g.status_banner = format!("BLOCKED: {msg}");
            return Err(msg);
        }
        let issues = cfg.validate();
        let errors: Vec<String> = issues
            .into_iter()
            .filter(|i| i.is_error)
            .map(|i| i.message)
            .collect();
        if !errors.is_empty() {
            let joined = errors.join("; ");
            let mut g = self.shared.write().unwrap_or_else(|e| e.into_inner());
            g.last_error = Some(joined.clone());
            g.status_banner = format!("Pre-launch check failed: {joined}");
            return Err(joined);
        }
        self.channels.emergency_stop.store(false, Ordering::SeqCst);
        self.channels
            .cmd_tx
            .send(ViTracerCommand::RunSweep(Box::new(cfg)))
            .map_err(|e| format!("Failed sending RunSweep command: {e}"))
    }

    pub fn stop_sweep(&self) {
        self.channels.emergency_stop.store(true, Ordering::SeqCst);
        let _ = self.channels.cmd_tx.send(ViTracerCommand::StopSweep);
    }

    pub fn emergency_outputs_off(&self) {
        self.channels.emergency_stop.store(true, Ordering::SeqCst);
        let (fam, ep) = {
            let g = self.shared.read().unwrap_or_else(|e| e.into_inner());
            (g.config.family, g.config.endpoint.clone())
        };
        let _ = self
            .channels
            .cmd_tx
            .send(ViTracerCommand::EmergencyOutputsOff(fam, ep));
    }

    pub fn query_idn(&self) {
        let (fam, ep) = {
            let g = self.shared.read().unwrap_or_else(|e| e.into_inner());
            (g.config.family, g.config.endpoint.clone())
        };
        let _ = self
            .channels
            .cmd_tx
            .send(ViTracerCommand::QueryIdentity(fam, ep));
    }

    pub fn clear_data(&self) {
        let mut g = self.shared.write().unwrap_or_else(|e| e.into_inner());
        g.active_family = None;
        g.live_traces.clear();
        g.last_sample = None;
        g.status_banner = "Captured trace data cleared.".to_string();
        g.control_seq = g.control_seq.saturating_add(1);
    }

    pub fn apply_preset(&self, family: SmuFamily, topology: ViTestTopology) {
        let mut g = self.shared.write().unwrap_or_else(|e| e.into_inner());
        let prev_sec = g.config.web_security.clone();
        let prev_lab = g.config.lab_config.clone();
        let mut cfg = ViTracerConfig::preset_for(family, topology);
        cfg.web_security = prev_sec;
        cfg.lab_config = prev_lab;
        g.config = cfg.clone();
        g.status_banner = format!(
            "Loaded OEM preset: {} — {}",
            cfg.active_instrument_summary(),
            cfg.topology.label()
        );
        g.control_seq = g.control_seq.saturating_add(1);
        let path = g.config_path.clone();
        drop(g);
        let _ = save_ppa_config_to(&cfg, &path);
    }

    pub fn update_config(&self, mut new_cfg: ViTracerConfig) -> Result<(), String> {
        let (path, prev_sec) = {
            let g = self.shared.read().unwrap_or_else(|e| e.into_inner());
            (g.config_path.clone(), g.config.web_security.clone())
        };
        // Preserve existing web_security PIN hash/salt so web clients cannot overwrite PIN remotely.
        new_cfg.web_security = prev_sec;
        {
            let mut g = self.shared.write().unwrap_or_else(|e| e.into_inner());
            g.config = new_cfg.clone();
            g.status_banner = format!(
                "Configuration updated: {} ({})",
                new_cfg.active_instrument_summary(),
                new_cfg.endpoint.bus_summary()
            );
            g.last_error = None;
            g.control_seq = g.control_seq.saturating_add(1);
        }
        save_ppa_config_to(&new_cfg, &path)
    }

    pub fn start_bus_scan(&self, start_pad: u8, end_pad: u8, probe_scpi_idn: bool) {
        let ep = {
            let mut g = self.shared.write().unwrap_or_else(|e| e.into_inner());
            g.scan_running = true;
            g.scan_hits.clear();
            g.scan_progress_pad = start_pad;
            g.config.endpoint.clone()
        };
        self.channels.scan_cancel.store(false, Ordering::SeqCst);
        let _ = self.channels.cmd_tx.send(ViTracerCommand::ScanGpibBus {
            base_endpoint: ep,
            start_pad: start_pad.clamp(1, 30),
            end_pad: end_pad.clamp(1, 30),
            probe_scpi_idn,
        });
    }

    pub fn cancel_bus_scan(&self) {
        self.channels.scan_cancel.store(true, Ordering::SeqCst);
        let _ = self.channels.cmd_tx.send(ViTracerCommand::CancelBusScan);
    }

    pub fn manual_bus_op(&self, op: ManualBusOpKind, command: String, timeout_ms: u64) {
        let (label, ep) = {
            let g = self.shared.read().unwrap_or_else(|e| e.into_inner());
            (
                g.config.active_instrument_summary(),
                g.config.endpoint.clone(),
            )
        };
        let _ = self.channels.cmd_tx.send(ViTracerCommand::ManualBusOp {
            target_label: label,
            endpoint: ep,
            op,
            command,
            timeout_ms,
        });
    }

    pub fn export_to_path(&self, fmt: &str, out_path: &Path) -> Result<usize, String> {
        let (fam, cfg) = {
            let g = self.shared.read().unwrap_or_else(|e| e.into_inner());
            let fam = g
                .current_family_for_export()
                .ok_or_else(|| "No sweep data available to export.".to_string())?;
            (fam, g.config.clone())
        };
        export_family_to_path(&fam, &cfg, fmt, out_path)
    }
}

impl Drop for PpaRuntime {
    fn drop(&mut self) {
        self.pump_stop.store(true, Ordering::SeqCst);
    }
}

/// Writes `ViCurveFamily` in `"csv"`, `"json"`, `"pdf"`, or `"xlsx"` format to `out_path`.
pub fn export_family_to_path(
    fam: &ViCurveFamily,
    cfg: &ViTracerConfig,
    fmt: &str,
    out_path: &Path,
) -> Result<usize, String> {
    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    match fmt.to_ascii_lowercase().as_str() {
        "csv" => {
            let csv = export_family_csv(fam);
            std::fs::write(out_path, csv.as_bytes()).map_err(|e| e.to_string())?;
            Ok(csv.len())
        }
        "json" => {
            let json = serde_json::to_string_pretty(fam).map_err(|e| e.to_string())?;
            std::fs::write(out_path, json.as_bytes()).map_err(|e| e.to_string())?;
            Ok(json.len())
        }
        "pdf" => {
            export_family_pdf(fam, cfg, out_path)?;
            let meta = std::fs::metadata(out_path).map_err(|e| e.to_string())?;
            Ok(meta.len() as usize)
        }
        "xlsx" => {
            export_family_xlsx(fam, cfg, out_path)?;
            let meta = std::fs::metadata(out_path).map_err(|e| e.to_string())?;
            Ok(meta.len() as usize)
        }
        other => Err(format!(
            "Unsupported export format '{other}'. Use csv, json, pdf, or xlsx."
        )),
    }
}

/// Handle to the running embedded TCP HTTP/JSON Web UI server for `Pandora-PPA`.
pub struct PpaWebServer {
    pub local_addr: SocketAddr,
    pub bind_addr: String,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl PpaWebServer {
    pub fn start(runtime: Arc<PpaRuntime>, bind_addr: &str) -> Result<Self, String> {
        let sec = {
            let g = runtime.shared.read().unwrap_or_else(|e| e.into_inner());
            g.config.web_security.clone()
        };
        validate_lan_bind_security(&sec, bind_addr)?;

        let listener = TcpListener::bind(bind_addr)
            .map_err(|e| format!("Failed to bind Pandora-PPA Web UI on {bind_addr}: {e}"))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| format!("Failed reading local_addr: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Failed configuring nonblocking listener: {e}"))?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let sessions: Arc<Mutex<Vec<(String, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
        let active_conns = Arc::new(AtomicUsize::new(0));
        let is_loopback_bind = local_addr.ip().is_loopback();
        let bind_port = local_addr.port();

        let handle = thread::Builder::new()
            .name("pandora-ppa-web".to_string())
            .spawn(move || {
                while !stop_clone.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            if stop_clone.load(Ordering::Relaxed) {
                                break;
                            }
                            let cap = if peer.ip().is_loopback() {
                                MAX_ACTIVE_CONNECTIONS + LOOPBACK_EMERGENCY_RESERVE
                            } else {
                                MAX_ACTIVE_CONNECTIONS
                            };
                            let cur = active_conns.fetch_add(1, Ordering::SeqCst);
                            if cur >= cap {
                                active_conns.fetch_sub(1, Ordering::SeqCst);
                                let _ = stream.set_nonblocking(false);
                                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                                let _ = write_json(&mut stream, 503, r#"{"error":"Server busy"}"#);
                                continue;
                            }
                            let rt = Arc::clone(&runtime);
                            let sess = Arc::clone(&sessions);
                            let ac = Arc::clone(&active_conns);
                            if thread::Builder::new()
                                .name("pandora-ppa-http".to_string())
                                .spawn(move || {
                                    let _ = handle_http_connection(
                                        stream,
                                        rt,
                                        sess,
                                        is_loopback_bind,
                                        bind_port,
                                    );
                                    ac.fetch_sub(1, Ordering::SeqCst);
                                })
                                .is_err()
                            {
                                active_conns.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => {
                            thread::sleep(Duration::from_millis(25));
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed spawning PPA web server thread: {e}"))?;

        Ok(Self {
            local_addr,
            bind_addr: bind_addr.to_string(),
            stop_flag,
            handle: Some(handle),
        })
    }

    pub fn display_url(&self) -> String {
        crate::service_manager::format_reachable_web_url(&self.local_addr.to_string())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for PpaWebServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn generate_session_token() -> String {
    let mut h = RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    h.write_u128(nanos);
    let seq = PPA_TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    h.write_u64(seq);
    let a = h.finish();
    let mut h2 = RandomState::new().build_hasher();
    h2.write_u64(a ^ 0x9E37_79B9_7F4A_7C15);
    h2.write_u64(seq.wrapping_mul(6364136223846793005));
    let b = h2.finish();
    format!("{a:016x}{b:016x}")
}

fn is_valid_host(host_header: Option<&str>, is_loopback_bind: bool, bind_port: u16) -> bool {
    let Some(h) = host_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let host_only = h
        .strip_prefix('[')
        .and_then(|s| s.split(']').next())
        .unwrap_or_else(|| h.split(':').next().unwrap_or(h));
    if is_loopback_bind {
        matches!(host_only, "127.0.0.1" | "localhost" | "::1")
    } else {
        // For non-loopback binds, reject obviously malformed Host headers or mismatched ports.
        if let Some((_, p)) = h.rsplit_once(':') {
            if let Ok(port) = p.parse::<u16>() {
                return port == bind_port;
            }
        }
        !host_only.contains('/') && !host_only.contains(' ')
    }
}

fn is_same_origin(origin_header: Option<&str>, host_header: Option<&str>) -> bool {
    let Some(orig) = origin_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some(host) = host_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let stripped = orig
        .strip_prefix("http://")
        .or_else(|| orig.strip_prefix("https://"))
        .unwrap_or(orig);
    stripped.eq_ignore_ascii_case(host)
}

fn check_auth(
    runtime: &PpaRuntime,
    sessions: &Arc<Mutex<Vec<(String, Instant)>>>,
    headers: &[(String, String)],
    _is_loopback_bind: bool,
) -> bool {
    let sec = {
        let g = runtime.shared.read().unwrap_or_else(|e| e.into_inner());
        g.config.web_security.clone()
    };
    if !sec.has_pin() {
        return true;
    }
    let find_hdr = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
    };
    if let Some(pin) = find_hdr("X-Pandora-Pin") {
        if sec.verify_pin(pin) {
            return true;
        }
    }
    if let Some(tok) = find_hdr("X-Pandora-Token") {
        let now = Instant::now();
        let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner());
        s.retain(|(_, exp)| *exp > now);
        if s.iter().any(|(t, _)| t == tok) {
            return true;
        }
    }
    false
}

fn handle_http_connection(
    mut stream: TcpStream,
    runtime: Arc<PpaRuntime>,
    sessions: Arc<Mutex<Vec<(String, Instant)>>>,
    is_loopback_bind: bool,
    bind_port: u16,
) -> std::io::Result<()> {
    // Accepted sockets inherit nonblocking mode from the listener on Windows/macOS;
    // switch back to blocking before setting read/write timeouts so `read()` waits
    // for request bytes instead of returning `WouldBlock` and dropping the connection.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(HEADER_DEADLINE));
    let _ = stream.set_write_timeout(Some(TOTAL_DEADLINE));

    let mut raw = Vec::with_capacity(2048);
    let mut buf = [0u8; 2048];
    let header_end;
    let started = Instant::now();
    loop {
        if started.elapsed() > HEADER_DEADLINE || raw.len() > MAX_HEADER_BYTES {
            return write_json(
                &mut stream,
                400,
                r#"{"error":"Malformed or oversized headers"}"#,
            );
        }
        match stream.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                    header_end = pos + 4;
                    break;
                }
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    }

    let head_str = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let full_target = parts.next().unwrap_or("/");
    let (path, query) = full_target.split_once('?').unwrap_or((full_target, ""));

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut content_length: usize = 0;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_string();
            let val = v.trim().to_string();
            if key.eq_ignore_ascii_case("Content-Length") {
                content_length = val.parse::<usize>().unwrap_or(0);
            }
            headers.push((key, val));
        }
    }

    let host_hdr = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Host"))
        .map(|(_, v)| v.as_str());
    let origin_hdr = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("Origin"))
        .map(|(_, v)| v.as_str());

    if !is_valid_host(host_hdr, is_loopback_bind, bind_port) {
        return write_json(&mut stream, 403, r#"{"error":"Invalid Host header"}"#);
    }
    if method == "POST" && !is_same_origin(origin_hdr, host_hdr) {
        return write_json(
            &mut stream,
            403,
            r#"{"error":"Cross-origin POST rejected"}"#,
        );
    }

    if content_length > MAX_HTTP_BODY_BYTES {
        return write_json(&mut stream, 413, r#"{"error":"Payload too large"}"#);
    }
    let mut body = raw[header_end..].to_vec();
    while body.len() < content_length {
        if started.elapsed() > TOTAL_DEADLINE {
            return write_json(&mut stream, 408, r#"{"error":"Request timeout"}"#);
        }
        let n = stream.read(&mut buf)?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    body.truncate(content_length);

    // Public routes: Web UI shell, PIN auth, and PIN-free Emergency Outputs Off
    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => {
            return write_response(
                &mut stream,
                200,
                "text/html; charset=utf-8",
                PPA_WEB_UI_HTML.as_bytes(),
                None,
            );
        }
        ("GET", "/favicon.ico") => {
            return write_response(
                &mut stream,
                200,
                "image/x-icon",
                crate::branding::ICON_ICO,
                None,
            );
        }
        ("GET", "/assets/icon.svg") => {
            return write_response(
                &mut stream,
                200,
                "image/svg+xml",
                crate::branding::ICON_SVG,
                None,
            );
        }
        ("GET", "/assets/icon.png") => {
            return write_response(
                &mut stream,
                200,
                "image/png",
                crate::branding::ICON_PNG,
                None,
            );
        }
        ("GET", "/assets/logo-dark.svg") => {
            return write_response(
                &mut stream,
                200,
                "image/svg+xml",
                crate::branding::HORIZONTAL_DARK_SVG,
                None,
            );
        }
        ("GET", "/assets/logo-light.svg") => {
            return write_response(
                &mut stream,
                200,
                "image/svg+xml",
                crate::branding::HORIZONTAL_LIGHT_SVG,
                None,
            );
        }
        ("POST", "/api/auth") => {
            #[derive(Deserialize)]
            struct AuthReq {
                pin: String,
            }
            let Ok(req) = serde_json::from_slice::<AuthReq>(&body) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid JSON"}"#);
            };
            let ok = {
                let g = runtime.shared.read().unwrap_or_else(|e| e.into_inner());
                !g.config.web_security.has_pin() || g.config.web_security.verify_pin(&req.pin)
            };
            if !ok {
                return write_json(&mut stream, 401, r#"{"error":"Invalid Control PIN"}"#);
            }
            let token = generate_session_token();
            let exp = Instant::now() + SESSION_TTL;
            {
                let mut s = sessions.lock().unwrap_or_else(|e| e.into_inner());
                if s.len() >= MAX_SESSIONS {
                    s.remove(0);
                }
                s.push((token.clone(), exp));
            }
            return write_json(
                &mut stream,
                200,
                &serde_json::json!({ "ok": true, "token": token }).to_string(),
            );
        }
        ("POST", "/api/emergency-off") => {
            runtime.emergency_outputs_off();
            return write_json(&mut stream, 200, r#"{"ok":true}"#);
        }
        _ => {}
    }

    // Authenticated routes
    if !check_auth(&runtime, &sessions, &headers, is_loopback_bind) {
        return write_json(&mut stream, 401, r#"{"error":"PIN unlock required"}"#);
    }

    let client_seq: Option<u64> = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("X-Pandora-Control-Seq"))
        .and_then(|(_, v)| v.trim().parse::<u64>().ok())
        .or_else(|| {
            serde_json::from_slice::<serde_json::Value>(&body)
                .ok()
                .and_then(|v| v.get("control_seq").and_then(|s| s.as_u64()))
        });

    let claim_ppa_seq = |stream: &mut TcpStream| -> std::io::Result<Option<u64>> {
        let mut g = runtime.shared.write().unwrap_or_else(|e| e.into_inner());
        let expected = g.control_seq;
        if client_seq != Some(expected) {
            let msg = if client_seq.is_none() {
                "Missing control_seq — reload state before sending control commands"
            } else {
                "Stale control_seq — another tab or client updated state; refresh and retry"
            };
            let err = serde_json::json!({
                "error": msg,
                "control_seq": expected,
            })
            .to_string();
            drop(g);
            write_json(stream, 409, &err)?;
            return Ok(None);
        }
        g.control_seq = g.control_seq.saturating_add(1);
        Ok(Some(g.control_seq))
    };

    match (method, path) {
        ("GET", "/api/state") => {
            let val = {
                let g = runtime.shared.read().unwrap_or_else(|e| e.into_inner());
                g.to_json_value()
            };
            write_json(&mut stream, 200, &val.to_string())
        }
        ("GET", "/api/docs") => {
            let mut fam_str = "keithley2600_series".to_string();
            let mut tab_str = "operation".to_string();
            for kv in query.split('&') {
                if let Some((k, v)) = kv.split_once('=') {
                    if k == "family" {
                        fam_str = v.to_string();
                    } else if k == "tab" {
                        tab_str = v.to_string();
                    }
                }
            }
            let fam: SmuFamily = serde_json::from_value(serde_json::Value::String(fam_str))
                .unwrap_or(SmuFamily::Keithley2600Series);
            let docs = fam.reference_docs();
            let md = match tab_str.as_str() {
                "communication" => docs.communication_md,
                "service" => docs.service_md,
                _ => docs.operation_md,
            };
            write_json(
                &mut stream,
                200,
                &serde_json::json!({ "family": fam.short_label(), "tab": tab_str, "markdown": md })
                    .to_string(),
            )
        }
        ("POST", "/api/run") => {
            let Some(seq) = claim_ppa_seq(&mut stream)? else {
                return Ok(());
            };
            match runtime.start_sweep() {
                Ok(()) => write_json(
                    &mut stream,
                    200,
                    &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
                ),
                Err(e) => write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": e, "control_seq": seq }).to_string(),
                ),
            }
        }
        ("POST", "/api/stop") => {
            runtime.stop_sweep();
            let seq = {
                let mut g = runtime.shared.write().unwrap_or_else(|e| e.into_inner());
                g.control_seq = g.control_seq.saturating_add(1);
                g.control_seq
            };
            write_json(
                &mut stream,
                200,
                &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
            )
        }
        ("POST", "/api/idn") => {
            let Some(seq) = claim_ppa_seq(&mut stream)? else {
                return Ok(());
            };
            runtime.query_idn();
            write_json(
                &mut stream,
                200,
                &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
            )
        }
        ("POST", "/api/clear-data") => {
            let Some(_) = claim_ppa_seq(&mut stream)? else {
                return Ok(());
            };
            runtime.clear_data();
            let seq = runtime.snapshot().control_seq;
            write_json(
                &mut stream,
                200,
                &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
            )
        }
        ("POST", "/api/preset") => {
            #[derive(Deserialize)]
            struct PresetReq {
                family: SmuFamily,
                topology: ViTestTopology,
            }
            match serde_json::from_slice::<PresetReq>(&body) {
                Ok(req) => {
                    let Some(_) = claim_ppa_seq(&mut stream)? else {
                        return Ok(());
                    };
                    runtime.apply_preset(req.family, req.topology);
                    let seq = runtime.snapshot().control_seq;
                    write_json(
                        &mut stream,
                        200,
                        &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
                    )
                }
                Err(e) => write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": format!("Invalid preset payload: {e}") })
                        .to_string(),
                ),
            }
        }
        ("POST", "/api/config") => {
            #[derive(Deserialize)]
            struct CfgReq {
                config: ViTracerConfig,
            }
            match serde_json::from_slice::<CfgReq>(&body) {
                Ok(req) => {
                    if let Err(msg) = validate_ppa_config_bounds(&req.config) {
                        return write_json(
                            &mut stream,
                            400,
                            &serde_json::json!({ "error": msg }).to_string(),
                        );
                    }
                    let Some(_) = claim_ppa_seq(&mut stream)? else {
                        return Ok(());
                    };
                    match runtime.update_config(req.config) {
                        Ok(()) => {
                            let seq = runtime.snapshot().control_seq;
                            write_json(
                                &mut stream,
                                200,
                                &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
                            )
                        }
                        Err(e) => write_json(
                            &mut stream,
                            500,
                            &serde_json::json!({ "error": e }).to_string(),
                        ),
                    }
                }
                Err(e) => write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": format!("Invalid config payload: {e}") })
                        .to_string(),
                ),
            }
        }
        ("POST", "/api/bus-scan") => {
            #[derive(Deserialize)]
            struct ScanReq {
                start_pad: u8,
                end_pad: u8,
                probe_scpi_idn: bool,
            }
            match serde_json::from_slice::<ScanReq>(&body) {
                Ok(req) => {
                    if !(1..=30).contains(&req.start_pad) || !(1..=30).contains(&req.end_pad) {
                        return write_json(
                            &mut stream,
                            400,
                            &serde_json::json!({
                                "error": format!(
                                    "GPIB scan start_pad ({}) and end_pad ({}) must be between 1 and 30.",
                                    req.start_pad, req.end_pad
                                )
                            })
                            .to_string(),
                        );
                    }
                    let Some(seq) = claim_ppa_seq(&mut stream)? else {
                        return Ok(());
                    };
                    runtime.start_bus_scan(req.start_pad, req.end_pad, req.probe_scpi_idn);
                    write_json(
                        &mut stream,
                        200,
                        &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
                    )
                }
                Err(e) => write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": format!("Invalid scan payload: {e}") })
                        .to_string(),
                ),
            }
        }
        ("POST", "/api/bus-scan-cancel") => {
            runtime.cancel_bus_scan();
            let seq = {
                let mut g = runtime.shared.write().unwrap_or_else(|e| e.into_inner());
                g.control_seq = g.control_seq.saturating_add(1);
                g.control_seq
            };
            write_json(
                &mut stream,
                200,
                &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
            )
        }
        ("POST", "/api/manual-io") => {
            #[derive(Deserialize)]
            struct IoReq {
                op: String,
                command: String,
                timeout_ms: Option<u64>,
            }
            match serde_json::from_slice::<IoReq>(&body) {
                Ok(req) => {
                    let Some(seq) = claim_ppa_seq(&mut stream)? else {
                        return Ok(());
                    };
                    let kind = match req.op.to_ascii_lowercase().as_str() {
                        "write" => ManualBusOpKind::Write,
                        "read" => ManualBusOpKind::Read,
                        "clear" => ManualBusOpKind::Clear,
                        _ => ManualBusOpKind::Query,
                    };
                    runtime.manual_bus_op(kind, req.command, req.timeout_ms.unwrap_or(3000));
                    write_json(
                        &mut stream,
                        200,
                        &serde_json::json!({ "ok": true, "control_seq": seq }).to_string(),
                    )
                }
                Err(e) => write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": format!("Invalid manual I/O payload: {e}") })
                        .to_string(),
                ),
            }
        }
        ("GET", p) if p.starts_with("/api/export/") => {
            let fmt = p.trim_start_matches("/api/export/");
            handle_export_download(&mut stream, &runtime, fmt)
        }
        _ => write_json(&mut stream, 404, r#"{"error":"Not found"}"#),
    }
}

fn validate_endpoint_gpib_pad(
    ep: &pandora_transport::EndpointConfig,
    label: &str,
) -> Result<(), String> {
    use pandora_transport::EndpointConfig;
    let pad = match ep {
        EndpointConfig::PrologixEthernet { pad, .. }
        | EndpointConfig::PrologixUsb { pad, .. }
        | EndpointConfig::Vxi11Lan { pad, .. }
        | EndpointConfig::Simulated { pad, .. } => Some(*pad),
        EndpointConfig::Visa { .. }
        | EndpointConfig::LxiRaw { .. }
        | EndpointConfig::LxiVxi11 { .. } => None,
    };
    if let Some(p) = pad {
        if !(1..=30).contains(&p) {
            return Err(format!("{label} GPIB PAD ({p}) must be between 1 and 30."));
        }
    }
    Ok(())
}

/// Validates numeric bounds of a PPA configuration against desktop UI limits so
/// web API updates cannot store out-of-range compliance, NPLC, or sweep parameters.
pub fn validate_ppa_config_bounds(cfg: &ViTracerConfig) -> Result<(), String> {
    validate_endpoint_gpib_pad(&cfg.endpoint, "Instrument")?;
    validate_endpoint_gpib_pad(&cfg.delta_mode.detector_endpoint, "Delta-mode detector")?;
    if !cfg.primary.start.is_finite() || !cfg.primary.stop.is_finite() {
        return Err("Primary sweep start and stop must be finite numbers.".to_string());
    }
    if !(2..=1001).contains(&cfg.primary.points) {
        return Err(format!(
            "Primary sweep points ({}) must be between 2 and 1001.",
            cfg.primary.points
        ));
    }
    if !cfg.primary.compliance_limit.is_finite()
        || !(1e-6..=1000.0).contains(&cfg.primary.compliance_limit)
    {
        return Err(format!(
            "Primary compliance limit ({}) must be between 1e-6 and 1000.",
            cfg.primary.compliance_limit
        ));
    }
    if !cfg.primary.nplc.is_finite() || !(0.001..=255.0).contains(&cfg.primary.nplc) {
        return Err(format!(
            "Primary NPLC ({}) must be between 0.001 and 255.",
            cfg.primary.nplc
        ));
    }
    if !cfg.secondary.start.is_finite() || !cfg.secondary.step.is_finite() {
        return Err("Secondary start and step must be finite numbers.".to_string());
    }
    if !(1..=15).contains(&cfg.secondary.count) {
        return Err(format!(
            "Secondary step count ({}) must be between 1 and 15.",
            cfg.secondary.count
        ));
    }
    if !cfg.secondary.compliance_limit.is_finite()
        || !(1e-6..=200.0).contains(&cfg.secondary.compliance_limit)
    {
        return Err(format!(
            "Secondary compliance limit ({}) must be between 1e-6 and 200.",
            cfg.secondary.compliance_limit
        ));
    }
    if !cfg.delta_mode.detector_nplc.is_finite()
        || !(0.01..=50.0).contains(&cfg.delta_mode.detector_nplc)
    {
        return Err(format!(
            "Detector NPLC ({}) must be between 0.01 and 50.",
            cfg.delta_mode.detector_nplc
        ));
    }
    if !(1..=20).contains(&cfg.delta_mode.alternating_cycles) {
        return Err(format!(
            "Delta-mode alternating cycles ({}) must be between 1 and 20.",
            cfg.delta_mode.alternating_cycles
        ));
    }
    if cfg.delta_mode.source_delay_ms > 5000 {
        return Err(format!(
            "Delta-mode source delay ({} ms) must be between 0 and 5000 ms.",
            cfg.delta_mode.source_delay_ms
        ));
    }
    Ok(())
}

fn handle_export_download(
    stream: &mut TcpStream,
    runtime: &PpaRuntime,
    fmt: &str,
) -> std::io::Result<()> {
    let (fam, cfg) = {
        let g = runtime.shared.read().unwrap_or_else(|e| e.into_inner());
        let Some(fam) = g.current_family_for_export() else {
            return write_json(
                stream,
                404,
                r#"{"error":"No captured sweep data to export"}"#,
            );
        };
        (fam, g.config.clone())
    };
    match fmt {
        "csv" => {
            let csv = export_family_csv(&fam);
            write_response(
                stream,
                200,
                "text/csv; charset=utf-8",
                csv.as_bytes(),
                Some("attachment; filename=\"pandora_ppa_sweep.csv\""),
            )
        }
        "json" => {
            let json = serde_json::to_string_pretty(&fam).unwrap_or_else(|_| "{}".to_string());
            write_response(
                stream,
                200,
                "application/json; charset=utf-8",
                json.as_bytes(),
                Some("attachment; filename=\"pandora_ppa_sweep.json\""),
            )
        }
        "pdf" | "xlsx" => {
            let tmp = std::env::temp_dir().join(format!(
                "pandora_ppa_export_{}_{}.{fmt}",
                std::process::id(),
                PPA_TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let res = export_family_to_path(&fam, &cfg, fmt, &tmp);
            let bytes = match res {
                Ok(_) => std::fs::read(&tmp).map_err(|e| e.to_string()),
                Err(e) => Err(e),
            };
            let _ = std::fs::remove_file(&tmp);
            match bytes {
                Ok(data) => {
                    let mime = if fmt == "pdf" {
                        "application/pdf"
                    } else {
                        "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                    };
                    let disp = format!("attachment; filename=\"pandora_ppa_sweep.{fmt}\"");
                    write_response(stream, 200, mime, &data, Some(&disp))
                }
                Err(e) => write_json(stream, 500, &serde_json::json!({ "error": e }).to_string()),
            }
        }
        _ => write_json(stream, 400, r#"{"error":"Unknown export format"}"#),
    }
}

fn write_json(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    write_response(
        stream,
        status,
        "application/json; charset=utf-8",
        body.as_bytes(),
        None,
    )
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
    disposition: Option<&str>,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        408 => "Request Timeout",
        409 => "Conflict",
        413 => "Payload Too Large",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let mut header = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nContent-Security-Policy: {CSP_HEADER}\r\nX-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n",
        body.len()
    );
    if let Some(d) = disposition {
        header.push_str(&format!("Content-Disposition: {d}\r\n"));
    }
    header.push_str("\r\n");
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()?;
    let _ = stream.shutdown(std::net::Shutdown::Write);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn http_get(addr: SocketAddr, path: &str, headers: &[(&str, &str)]) -> (u16, String) {
        let mut s = TcpStream::connect(addr).expect("connect to PPA web server");
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\n", addr.port());
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        let status = resp
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let body = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (status, body.to_string())
    }

    fn http_post(
        addr: SocketAddr,
        path: &str,
        body_str: &str,
        headers: &[(&str, &str)],
    ) -> (u16, String) {
        let mut s = TcpStream::connect(addr).expect("connect to PPA web server");
        let mut req = format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            addr.port(),
            body_str.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        req.push_str(body_str);
        s.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        let status = resp
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|c| c.parse::<u16>().ok())
            .unwrap_or(0);
        let body = resp.split_once("\r\n\r\n").map(|(_, b)| b).unwrap_or("");
        (status, body.to_string())
    }

    #[test]
    fn ppa_web_server_serves_ui_runs_sweep_and_exports() {
        let mut cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::TwoTerminalResistor,
        );
        cfg.primary.points = 11;
        cfg.primary.settling_ms = 0;
        let tmp_cfg =
            std::env::temp_dir().join(format!("pandora_ppa_web_test_{}.json", std::process::id()));
        let rt = Arc::new(PpaRuntime::spawn(cfg, tmp_cfg.clone()));
        let mut srv = PpaWebServer::start(Arc::clone(&rt), "127.0.0.1:0")
            .expect("PPA web server binds on ephemeral localhost port");
        let addr = srv.local_addr;

        // 1. HTML shell served on GET /
        let (st, html) = http_get(addr, "/", &[]);
        assert_eq!(st, 200);
        assert!(html.contains("Pandora Parametric Analyzer (PPA)"));

        // 2. State JSON served on GET /api/state
        let (st, state_json) = http_get(addr, "/api/state", &[]);
        assert_eq!(st, 200);
        let v: serde_json::Value = serde_json::from_str(&state_json).unwrap();
        assert_eq!(v["running"], false);

        // 3. Offline docs endpoint works
        let (st, docs_json) = http_get(addr, "/api/docs?family=hp4142b&tab=operation", &[]);
        assert_eq!(st, 200);
        assert!(docs_json.contains("markdown"));

        // 4. Stale / missing control_seq is rejected with 409 Conflict
        let (st_stale, _) = http_post(addr, "/api/run", r#"{"control_seq": 999}"#, &[]);
        assert_eq!(st_stale, 409);
        let (st_missing, _) = http_post(addr, "/api/run", "{}", &[]);
        assert_eq!(st_missing, 409);

        // Trigger simulated sweep via POST /api/run with current control_seq and wait for completion
        let cur_seq = v["control_seq"].as_u64().unwrap();
        let (st, _) = http_post(
            addr,
            "/api/run",
            &serde_json::json!({ "control_seq": cur_seq }).to_string(),
            &[],
        );
        assert_eq!(st, 200);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            let snap = rt.snapshot();
            if snap.active_family.is_some() && !snap.running {
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        assert!(
            rt.snapshot().active_family.is_some(),
            "Simulated sweep should complete promptly"
        );

        // 5. CSV & JSON exports return captured data
        let (st, csv) = http_get(addr, "/api/export/csv", &[]);
        assert_eq!(st, 200);
        assert!(csv.lines().count() >= 11);
        let (st, json_exp) = http_get(addr, "/api/export/json", &[]);
        assert_eq!(st, 200);
        assert!(json_exp.contains("traces"));

        // 6. Emergency outputs OFF endpoint succeeds without control_seq
        let (st, _) = http_post(addr, "/api/emergency-off", "{}", &[]);
        assert_eq!(st, 200);

        // 7. Web UI HTML exposes both native LXI transport choices and /api/config round-trips them
        let (st, html) = http_get(addr, "/", &[]);
        assert_eq!(st, 200);
        assert!(html.contains(r#"value="lxi_raw">LXI Raw TCP (5025)"#));
        assert!(html.contains(r#"value="lxi_vxi11">LXI VXI-11 Direct (inst0)"#));

        let snap = rt.snapshot();
        let mut lxi_cfg = snap.config;
        lxi_cfg.endpoint = pandora_transport::EndpointConfig::LxiRaw {
            host: "192.0.2.40".to_string(),
            port: 5025,
            terminator: pandora_transport::LxiTerminator::Lf,
        };
        let body = serde_json::json!({
            "control_seq": snap.control_seq,
            "config": lxi_cfg
        })
        .to_string();
        let (st, _) = http_post(addr, "/api/config", &body, &[]);
        assert_eq!(st, 200);
        let (st, state_json2) = http_get(addr, "/api/state", &[]);
        assert_eq!(st, 200);
        assert!(state_json2.contains("LXI Raw 192.0.2.40:5025"));

        let snap2 = rt.snapshot();
        let mut lxi_vxi_cfg = snap2.config;
        lxi_vxi_cfg.endpoint = pandora_transport::EndpointConfig::LxiVxi11 {
            host: "192.0.2.41".to_string(),
            device: "inst0".to_string(),
        };
        let body2 = serde_json::json!({
            "control_seq": snap2.control_seq,
            "config": lxi_vxi_cfg
        })
        .to_string();
        let (st, _) = http_post(addr, "/api/config", &body2, &[]);
        assert_eq!(st, 200);
        let (st, state_json3) = http_get(addr, "/api/state", &[]);
        assert_eq!(st, 200);
        assert!(state_json3.contains("LXI VXI-11 192.0.2.41 (inst0)"));

        // Verify desktop-matching captions in PPA web UI HTML
        let (st, html_check) = http_get(addr, "/", &[]);
        assert_eq!(st, 200);
        for caption in [
            "Reset All (Esc)",
            "HV &gt;100V Unlock",
            "<label>Traces</label>",
            "<label>Step Limit</label>",
            "<label>Transport</label>",
            "Save CSV",
            "Save JSON",
            "Channel Mapping &amp; Rewiring",
            "I/O Stream Log",
        ] {
            assert!(
                html_check.contains(caption),
                "PPA web UI missing desktop-parity caption: {caption}"
            );
        }

        srv.stop();
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[test]
    fn ppa_web_server_allows_lan_bind_without_pin_and_enforces_pin_when_set() {
        let cfg = ViTracerConfig::default();
        assert!(!cfg.web_security.has_pin());
        let tmp_cfg =
            std::env::temp_dir().join(format!("pandora_ppa_lan_test_{}.json", std::process::id()));
        let rt = Arc::new(PpaRuntime::spawn(cfg, tmp_cfg.clone()));
        let mut srv = PpaWebServer::start(Arc::clone(&rt), "0.0.0.0:0")
            .expect("0.0.0.0 bind with no PIN must succeed");
        let local = SocketAddr::from(([127, 0, 0, 1], srv.local_addr.port()));
        let (st, _) = http_get(local, "/api/state", &[]);
        assert_eq!(st, 200, "state route works without PIN by default");
        srv.stop();

        // Once operator sets a PIN (even factory 901), state/control routes require it
        {
            let mut g = rt.shared.write().unwrap();
            g.config.web_security.reset_default_pin();
        }
        let mut srv2 = PpaWebServer::start(Arc::clone(&rt), "0.0.0.0:0")
            .expect("0.0.0.0 bind with factory PIN must succeed");
        let local2 = SocketAddr::from(([127, 0, 0, 1], srv2.local_addr.port()));
        let (st_unauth, _) = http_get(local2, "/api/state", &[]);
        assert_eq!(st_unauth, 401, "configured PIN must lock /api/state");
        let (st_emg, _) = http_post(local2, "/api/emergency-off", "{}", &[]);
        assert_eq!(st_emg, 200, "emergency-off remains PIN-free");
        srv2.stop();
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[test]
    fn ppa_web_config_rejects_out_of_range_bounds_and_accepts_internally_tagged_endpoint() {
        let cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::TwoTerminalResistor,
        );
        let tmp_cfg = std::env::temp_dir().join(format!(
            "pandora_ppa_bounds_test_{}.json",
            std::process::id()
        ));
        let rt = Arc::new(PpaRuntime::spawn(cfg.clone(), tmp_cfg.clone()));
        let mut srv = PpaWebServer::start(Arc::clone(&rt), "127.0.0.1:0").expect("bind PPA");
        let addr = srv.local_addr;

        // Every out-of-range case for the desktop-bounded fields must return 400 and leave config unchanged
        type Mutator = fn(&mut ViTracerConfig);
        let cases: [(&str, Mutator); 15] = [
            ("primary compliance low", |c| {
                c.primary.compliance_limit = 5e-7
            }),
            ("primary compliance high", |c| {
                c.primary.compliance_limit = 1010.0
            }),
            ("primary nplc low", |c| c.primary.nplc = 0.0005),
            ("primary nplc high", |c| c.primary.nplc = 257.55),
            ("primary points low", |c| c.primary.points = 1),
            ("primary points high", |c| c.primary.points = 1002),
            ("secondary count low", |c| c.secondary.count = 0),
            ("secondary count high", |c| c.secondary.count = 16),
            ("secondary compliance low", |c| {
                c.secondary.compliance_limit = 5e-7
            }),
            ("secondary compliance high", |c| {
                c.secondary.compliance_limit = 202.0
            }),
            ("detector nplc low", |c| c.delta_mode.detector_nplc = 0.005),
            ("detector nplc high", |c| c.delta_mode.detector_nplc = 51.0),
            ("delta source delay high", |c| {
                c.delta_mode.source_delay_ms = 5001
            }),
            ("endpoint gpib pad 0", |c| {
                c.endpoint = pandora_transport::EndpointConfig::Simulated {
                    profile: "keithley2600_series".into(),
                    pad: 0,
                }
            }),
            ("endpoint gpib pad 31", |c| {
                c.endpoint = pandora_transport::EndpointConfig::Simulated {
                    profile: "keithley2600_series".into(),
                    pad: 31,
                }
            }),
        ];
        for (label, mutate) in cases {
            let mut bad = cfg.clone();
            mutate(&mut bad);
            let snap = rt.snapshot();
            let body = serde_json::json!({
                "control_seq": snap.control_seq,
                "config": bad,
            })
            .to_string();
            let (st, resp) = http_post(addr, "/api/config", &body, &[]);
            assert_eq!(
                st, 400,
                "{label} should be rejected with 400, got {st}: {resp}"
            );
        }

        // Bus scan rejects out-of-range GPIB PADs (0 or > 30)
        for (sp, ep) in [(0u8, 30u8), (1, 31), (0, 0)] {
            let snap = rt.snapshot();
            let body = serde_json::json!({
                "control_seq": snap.control_seq,
                "start_pad": sp,
                "end_pad": ep,
                "probe_scpi_idn": false,
            })
            .to_string();
            let (st, resp) = http_post(addr, "/api/bus-scan", &body, &[]);
            assert_eq!(
                st, 400,
                "bus scan ({sp}..={ep}) should be rejected with 400, got {st}: {resp}"
            );
        }

        // HTML enforces matching desktop min/max attributes for all 6 PPA boxes
        for snippet in [
            r#"id="cfgSCount" type="number" min="1" max="15""#,
            r#"id="cfgPPts" type="number" min="2" max="1001""#,
            r#"id="cfgGpibPad" type="number" min="1" max="30""#,
            r#"id="scanStart" type="number" min="1" max="30""#,
            r#"id="scanEnd" type="number" min="1" max="30""#,
            r#"id="cfgDeltaDelay" type="number" min="0" max="5000""#,
        ] {
            assert!(
                PPA_WEB_UI_HTML.contains(snippet),
                "Missing expected desktop-aligned input bounds in ppa_web_ui.html: {snippet}"
            );
        }

        // Valid internally-tagged Simulated endpoint update succeeds and persists
        let mut good = cfg.clone();
        good.primary.stop = 150.0;
        good.primary.points = 5;
        let snap = rt.snapshot();
        let mut cfg_val = serde_json::to_value(&good).unwrap();
        cfg_val["endpoint"] = serde_json::json!({
            "backend": "simulated",
            "profile": "keithley2600_series",
            "pad": 26
        });
        let body = serde_json::json!({
            "control_seq": snap.control_seq,
            "config": cfg_val,
        })
        .to_string();
        let (st, resp) = http_post(addr, "/api/config", &body, &[]);
        assert_eq!(st, 200, "valid config save failed: {resp}");
        let saved = rt.snapshot().config;
        assert_eq!(saved.primary.stop, 150.0);
        assert_eq!(saved.primary.points, 5);

        // HTML uses /favicon.ico (no CSP-blocked data:,) and internally-tagged backend
        assert!(PPA_WEB_UI_HTML.contains(r#"href="/favicon.ico""#));
        assert!(!PPA_WEB_UI_HTML.contains(r#"href="data:,""#));
        assert!(PPA_WEB_UI_HTML.contains("backend: 'simulated'"));

        srv.stop();
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[test]
    fn ppa_web_server_answers_rapid_and_concurrent_state_requests_without_resets() {
        let cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2600Series,
            ViTestTopology::TwoTerminalResistor,
        );
        let tmp_cfg = std::env::temp_dir().join(format!(
            "pandora_ppa_web_burst_test_{}.json",
            std::process::id()
        ));
        let rt = Arc::new(PpaRuntime::spawn(cfg, tmp_cfg.clone()));
        let mut srv = PpaWebServer::start(Arc::clone(&rt), "127.0.0.1:0")
            .expect("PPA web server binds on ephemeral localhost port");
        let addr = srv.local_addr;

        // 1. Back-to-back sequential burst (fresh TCP connection per request)
        for i in 0..80 {
            let (st, body) = http_get(addr, "/api/state", &[]);
            assert_eq!(st, 200, "sequential request #{i} failed with status {st}");
            assert!(body.contains("\"running\""));
        }

        // 2. Concurrent burst across 4 worker threads (fresh TCP connection per request)
        let mut workers = Vec::new();
        for w in 0..4 {
            workers.push(thread::spawn(move || {
                for i in 0..30 {
                    let (st, body) = http_get(addr, "/api/state", &[]);
                    assert_eq!(
                        st, 200,
                        "concurrent worker {w} request #{i} failed with status {st}"
                    );
                    assert!(body.contains("\"running\""));
                }
            }));
        }
        for w in workers {
            w.join().expect("worker thread completed without panic");
        }

        srv.stop();
        let _ = std::fs::remove_file(&tmp_cfg);
    }

    #[test]
    fn ppa_runtime_start_sweep_refuses_external_dmm_without_source() {
        let mut cfg = ViTracerConfig::preset_for(
            SmuFamily::Keithley2400,
            ViTestTopology::TwoTerminalResistor,
        );
        cfg.family = SmuFamily::ExternalDmm;
        if let Some(inst) = cfg.instruments.first_mut() {
            inst.family = SmuFamily::ExternalDmm;
        }
        cfg.primary.stop = 150.0;
        let tmp_cfg = std::env::temp_dir().join(format!(
            "pandora_ppa_no_source_test_{}.json",
            std::process::id()
        ));
        let rt = PpaRuntime::spawn(cfg, tmp_cfg.clone());
        let err = rt
            .start_sweep()
            .expect_err("ExternalDmm without an SMU source must be rejected");
        assert!(
            err.to_ascii_lowercase()
                .contains("at least one source is required to run"),
            "unexpected error: {err}"
        );
        let _ = std::fs::remove_file(&tmp_cfg);
    }
}
