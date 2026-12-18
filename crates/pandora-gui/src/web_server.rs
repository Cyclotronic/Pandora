//! Lightweight, zero-async-bloat embedded HTTP/1.1 + JSON web server (`std::net::TcpListener`).
//! Designed to run cleanly on low-end hardware (Raspberry Pi Zero 2W / Pi 3 / Pi 4 / Linux SBCs)
//! in `--headless --web` mode (`< 15 MB` RAM) as well as alongside the desktop GUI on Windows/Linux.
//!
//! Security model:
//! - When a Control PIN is configured in `WebSecurityConfig`, telemetry (`/api/state`), Deep
//!   Analyzer slicing (`/api/deep`), CSV downloads (`/api/csv/*`), and all mutating operations
//!   require `X-Pandora-Token` (legacy alias `X-Cal5700-Token`) or `X-Pandora-Pin`.
//! - Physical `EMERGENCY STANDBY` (`/api/emergency-standby`, `/api/reset-all`) remains PIN-free
//!   while enforcing `Host` and `Origin` checks against cross-origin web pages.

use crate::presets::UserProfilesStore;
use crate::updater::{
    fetch_latest_release, platform_label, UpdateCheckReport, APP_GIT_HASH, APP_VERSION,
};
use crate::AppFlavor;
use chrono::{DateTime, Utc};
use pandora_core::{
    analyze_slot_deep, analyze_slot_with_limit, ingest_external_log_str_with_format,
    renormalize_samples, AnalysisWindowMode, AnalysisWindowSpec, CableHarnessMode,
    Cal72MonitorConfig, Cal72Sample, Cal72SlotAnalysis, CalibrationPhase, EngineChannels,
    EngineCommand, EngineEvent, ExternalLogFormat, GateDecision, LogLevel, OperatorGate,
    RangePointResult, RunConfiguration, WebSecurityConfig, CAL72_CSV_HEADER, DEFAULT_WEB_PORT,
};
use pandora_instruments::{
    CalibratorLiveState, Fluke5790ALiveState, GpibScanHit, Meter3458ALiveState,
};
use pandora_transport::{BusEvent, DiscoveredResource};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::RandomState;
use std::collections::VecDeque;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    Arc, Mutex, RwLock,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, UNIX_EPOCH};

const WEB_UI_HTML: &str = include_str!("web_ui.html");
pub const WIRING_HELP_HTML: &str = include_str!("wiring_help.html");
const MAX_HTTP_BODY_BYTES: usize = 4 * 1024 * 1024; // 4 MB max authenticated upload
const MAX_AUTH_BODY_BYTES: usize = 1024; // 1 KB max /api/auth body
const MAX_HEADER_BYTES: usize = 8 * 1024; // 8 KB max HTTP headers
const MAX_ACTIVE_CONNECTIONS: usize = 64;
const MAX_CONNS_PER_IP: usize = 8;
const LOOPBACK_EMERGENCY_RESERVE: usize = 8;
const HEADER_DEADLINE: Duration = Duration::from_secs(3);
const TOTAL_DEADLINE: Duration = Duration::from_secs(10);
const SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
const MAX_SESSIONS: usize = 32;
const CSP_HEADER: &str = "default-src 'self' 'unsafe-inline'; frame-ancestors 'none'";

static TOKEN_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Serialize)]
pub struct WebSlotView {
    pub slot_id: String,
    pub label: String,
    pub enabled: bool,
    pub samples: Vec<Cal72Sample>,
    pub samples_epoch: u64,
    pub analysis: Cal72SlotAnalysis,
}

fn samples_prefix_unchanged(old: &[Cal72Sample], new: &[Cal72Sample]) -> bool {
    if new.len() < old.len() {
        return false;
    }
    old.iter().zip(new.iter()).all(|(a, b)| {
        a.timestamp_utc == b.timestamp_utc
            && a.cal72.to_bits() == b.cal72.to_bits()
            && a.cal72_ppm.to_bits() == b.cal72_ppm.to_bits()
            && a.temp_c.to_bits() == b.temp_c.to_bits()
            && a.event_kind == b.event_kind
            && a.annotation == b.annotation
            && a.err_codes == b.err_codes
    })
}

/// Ensures non-loopback binds always require a custom (non-empty, non-factory-default) Control PIN.
pub fn validate_lan_bind_security(sec: &WebSecurityConfig, bind_addr: &str) -> Result<(), String> {
    let mut check_sec = sec.clone();
    check_sec.bind_addr = bind_addr.to_string();
    if !check_sec.is_localhost() && (!check_sec.has_pin() || check_sec.is_using_default_pin()) {
        return Err("Refusing non-loopback bind while Control PIN is unset or at factory default (901). Set a custom PIN first.".to_string());
    }
    Ok(())
}

/// Why a control request was refused by the command-sequence check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSeqError {
    /// The request carried no sequence number at all.
    Missing,
    /// The request carried a sequence other than the current one (stale tab or replay).
    Stale { current: u64 },
}

impl ControlSeqError {
    fn body(self, current_hint: u64) -> String {
        match self {
            Self::Missing => serde_json::json!({
                "error": "This tab is out of date — reload",
                "code": "missing_control_seq",
                "control_seq": current_hint,
            }),
            Self::Stale { current } => serde_json::json!({
                "error": "This tab is out of date — reload",
                "code": "stale_control_seq",
                "control_seq": current,
            }),
        }
        .to_string()
    }
}

/// Claims the control sequence for a request, or writes the 409 and returns `None`.
fn claim_seq_or_reject(
    stream: &mut TcpStream,
    shared: &Arc<RwLock<SharedWebSnapshot>>,
    client_seq: Option<u64>,
) -> std::io::Result<Option<u64>> {
    let outcome = {
        let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
        g.claim_control_seq(client_seq)
            .map_err(|e| (e, g.control_seq))
    };
    match outcome {
        Ok(next) => Ok(Some(next)),
        Err((err, cur)) => {
            write_json(stream, 409, &err.body(cur))?;
            Ok(None)
        }
    }
}

fn bump_seq(shared: &Arc<RwLock<SharedWebSnapshot>>) -> u64 {
    let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
    let seq = g.bump_control_seq();
    let wake = g.ui_wake.clone();
    drop(g);
    if let Some(w) = wake {
        w.wake();
    }
    seq
}

/// Event-driven wake-up callback invoked by the embedded Web/MCP server when a request mutates
/// state, removing the need for a fixed 100 ms idle GUI repaint loop.
#[derive(Clone)]
pub struct UiWakeHandle(Arc<dyn Fn() + Send + Sync>);

impl UiWakeHandle {
    pub fn new<F: Fn() + Send + Sync + 'static>(f: F) -> Self {
        Self(Arc::new(f))
    }

    pub fn wake(&self) {
        (self.0)();
    }
}

impl std::fmt::Debug for UiWakeHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("UiWakeHandle(..)")
    }
}

fn write_ok_with_seq(stream: &mut TcpStream, seq: u64) -> std::io::Result<()> {
    write_json(
        stream,
        200,
        &format!(r#"{{"ok":true,"control_seq":{seq}}}"#),
    )
}

/// Thread-safe live state mirror shared between the Engine/Desktop loop and the Web Server.
#[derive(Debug, Clone)]
pub struct SharedWebSnapshot {
    pub app_flavor: AppFlavor,
    pub security: WebSecurityConfig,
    pub run_config: RunConfiguration,
    pub calibrator_state: Option<CalibratorLiveState>,
    pub meter_state: Option<Meter3458ALiveState>,
    pub meter_5790a_state: Option<Fluke5790ALiveState>,
    pub discovered_visa: Vec<DiscoveredResource>,
    pub gpib_scan_hits: Vec<GpibScanHit>,
    pub precheck_summary: Option<(bool, Vec<String>)>,
    pub last_manual_reply: Option<Result<String, String>>,
    pub mcp_config_dirty: bool,
    pub phase_status: (Option<CalibrationPhase>, String, f32, bool),
    pub settling_countdown: Option<(String, f64, f64)>,
    pub pending_gate: Option<(u64, OperatorGate)>,
    pub pending_gate_context: pandora_core::GateContext,
    pub completed_results: Vec<RangePointResult>,
    pub completed_results_epoch: u64,
    pub activity_log: VecDeque<(DateTime<Utc>, LogLevel, String)>,
    pub activity_log_seq: u64,
    pub bus_events: VecDeque<BusEvent>,
    pub cal72_config: Cal72MonitorConfig,
    pub cal72_active: bool,
    pub cal72_polling_now: bool,
    pub cal72_status_text: String,
    pub cal72_last_cycle_utc: Option<DateTime<Utc>>,
    pub cal72_next_due_utc: Option<DateTime<Utc>>,
    pub cal72_slots: Vec<WebSlotView>,
    pub graph_time_axis_mode: pandora_core::GraphTimeAxisMode,
    pub config_export_json: String,
    pub cached_update_check: Option<(Instant, Result<UpdateCheckReport, String>)>,
    /// Monotonic control-command sequence. Starts at 1, advances on every accepted control
    /// request (web or MCP) and is published in the state snapshot; a control request must
    /// carry the value its page last saw, so stale tabs and replayed requests are rejected.
    pub control_seq: u64,
    /// Optional event-driven UI repaint wake handle (populated in desktop GUI mode).
    pub ui_wake: Option<UiWakeHandle>,
}

impl SharedWebSnapshot {
    pub fn new(app_flavor: AppFlavor, start_in_sim: bool) -> Self {
        let cal72_config = Cal72MonitorConfig::new_with_mode(start_in_sim);
        let lim = cal72_config.drift_limit_ppm_per_day;
        let cal72_slots = cal72_config
            .slots
            .iter()
            .map(|s| WebSlotView {
                slot_id: s.slot_id.clone(),
                label: s.label.clone(),
                enabled: s.enabled,
                samples: Vec::new(),
                samples_epoch: 1,
                analysis: analyze_slot_with_limit(&s.slot_id, &[], lim),
            })
            .collect();
        let security = WebSecurityConfig {
            bind_addr: app_flavor.default_web_bind().to_string(),
            ..Default::default()
        };
        let cal_form = match app_flavor {
            AppFlavor::Datron4708 => crate::app::EndpointFormState::default_datron(start_in_sim),
            _ => crate::app::EndpointFormState::default_calibrator(start_in_sim),
        };
        let meter_form = crate::app::EndpointFormState::default_meter(start_in_sim);
        let run_config = RunConfiguration {
            calibrator_endpoint: cal_form.to_endpoint(),
            meter_endpoint: meter_form.to_endpoint(),
            calibrator_family: match app_flavor {
                AppFlavor::Datron4708 => pandora_core::CalibratorFamily::Datron4808,
                _ => pandora_core::CalibratorFamily::Fluke5720A,
            },
            ..RunConfiguration::default()
        };
        Self {
            app_flavor,
            security,
            run_config,
            calibrator_state: None,
            meter_state: None,
            meter_5790a_state: None,
            discovered_visa: Vec::new(),
            gpib_scan_hits: Vec::new(),
            precheck_summary: None,
            last_manual_reply: None,
            mcp_config_dirty: false,
            phase_status: (None, "Ready".into(), 0.0, false),
            settling_countdown: None,
            pending_gate: None,
            pending_gate_context: Default::default(),
            completed_results: Vec::new(),
            completed_results_epoch: 1,
            activity_log: VecDeque::new(),
            activity_log_seq: 0,
            bus_events: VecDeque::new(),
            cal72_config,
            cal72_active: false,
            cal72_polling_now: false,
            cal72_status_text: "Idle".into(),
            cal72_last_cycle_utc: None,
            cal72_next_due_utc: None,
            cal72_slots,
            graph_time_axis_mode: pandora_core::GraphTimeAxisMode::ElapsedSinceEpoch,
            config_export_json: "{}".into(),
            cached_update_check: None,
            control_seq: 1,
            ui_wake: None,
        }
    }

    /// Validates the sequence a control request carried against the current one and, when it
    /// matches, advances it. Returns the new sequence the client must use next.
    pub fn claim_control_seq(&mut self, client_seq: Option<u64>) -> Result<u64, ControlSeqError> {
        match client_seq {
            None => Err(ControlSeqError::Missing),
            Some(n) if n == self.control_seq => {
                self.control_seq += 1;
                if let Some(ref w) = self.ui_wake {
                    w.wake();
                }
                Ok(self.control_seq)
            }
            Some(_) => Err(ControlSeqError::Stale {
                current: self.control_seq,
            }),
        }
    }

    /// Advances the sequence for a command that is always accepted (Stop, emergency stop) so
    /// that other open tabs learn the state changed under them.
    pub fn bump_control_seq(&mut self) -> u64 {
        self.control_seq += 1;
        self.control_seq
    }

    pub fn apply_engine_event(&mut self, ev: &EngineEvent) {
        match ev {
            EngineEvent::Bus(b) => {
                self.bus_events.push_front(b.clone());
            }
            EngineEvent::Log {
                timestamp,
                level,
                message,
            } => {
                self.activity_log
                    .push_front((*timestamp, *level, message.clone()));
                self.activity_log_seq = self.activity_log_seq.wrapping_add(1);
            }
            EngineEvent::CalibratorState(s) => self.calibrator_state = Some(s.clone()),
            EngineEvent::MeterState(s) => self.meter_state = Some(s.clone()),
            EngineEvent::Meter5790AState(s) => self.meter_5790a_state = Some(s.clone()),
            EngineEvent::BenchDisconnected => {
                if let Some(ref mut c) = self.calibrator_state {
                    c.state_certainty =
                        pandora_instruments::HardwareStateCertainty::LocalControlUnknown;
                    c.operate = false;
                }
                if let Some(ref mut m) = self.meter_state {
                    m.state_certainty =
                        pandora_instruments::HardwareStateCertainty::LocalControlUnknown;
                }
                if let Some(ref mut f) = self.meter_5790a_state {
                    f.state_certainty =
                        pandora_instruments::HardwareStateCertainty::LocalControlUnknown;
                }
                self.settling_countdown = None;
                self.phase_status = (None, "Disconnected (Local)".into(), 0.0, false);
            }
            EngineEvent::PhaseStatus {
                phase,
                step_title,
                progress_0_to_1,
                running,
            } => {
                self.phase_status = (*phase, step_title.clone(), *progress_0_to_1, *running);
                if !*running {
                    self.settling_countdown = None;
                }
            }
            EngineEvent::SettlingCountdown {
                point_label,
                remaining_secs,
                total_secs,
            } => {
                if *remaining_secs <= 0.02 {
                    self.settling_countdown = None;
                } else {
                    self.settling_countdown =
                        Some((point_label.clone(), *remaining_secs, *total_secs));
                }
            }
            EngineEvent::GatePending {
                gate_id,
                gate,
                context,
            } => {
                self.pending_gate_context = *context;
                self.pending_gate = Some((*gate_id, gate.clone()));
            }
            EngineEvent::PointCompleted(r) => {
                self.pending_gate = None;
                self.completed_results.push(r.clone());
            }
            EngineEvent::CampaignFinished { summary, .. } => {
                self.pending_gate = None;
                self.settling_countdown = None;
                self.phase_status = (None, summary.clone(), 1.0, false);
            }
            EngineEvent::Cal72SessionLoaded {
                config,
                active,
                next_due_utc,
                slot_data,
            } => {
                if let Some(cfg) = config {
                    let lim = cfg.drift_limit_ppm_per_day;
                    let prev_epochs: Vec<(String, u64)> = self
                        .cal72_slots
                        .iter()
                        .map(|x| (x.slot_id.clone(), x.samples_epoch))
                        .collect();
                    self.cal72_config = cfg.clone();
                    self.cal72_slots = cfg
                        .slots
                        .iter()
                        .map(|s| {
                            let next_epoch = prev_epochs
                                .iter()
                                .find(|(id, _)| id == &s.slot_id)
                                .map(|(_, ep)| ep.wrapping_add(1).max(1))
                                .unwrap_or(1);
                            WebSlotView {
                                slot_id: s.slot_id.clone(),
                                label: s.label.clone(),
                                enabled: s.enabled,
                                samples: Vec::new(),
                                samples_epoch: next_epoch,
                                analysis: analyze_slot_with_limit(&s.slot_id, &[], lim),
                            }
                        })
                        .collect();
                }
                for (sid, _, samples, analysis) in slot_data {
                    if let Some(slot) = self.cal72_slots.iter_mut().find(|x| &x.slot_id == sid) {
                        if !samples_prefix_unchanged(&slot.samples, samples) {
                            slot.samples_epoch = slot.samples_epoch.wrapping_add(1).max(1);
                        }
                        slot.samples = samples.clone();
                        slot.analysis = analysis.clone();
                    }
                }
                self.cal72_active = *active;
                self.cal72_next_due_utc = *next_due_utc;
            }
            EngineEvent::Cal72SlotUpdated {
                slot_id,
                samples,
                analysis,
                ..
            } => {
                if let Some(slot) = self.cal72_slots.iter_mut().find(|x| &x.slot_id == slot_id) {
                    if !samples_prefix_unchanged(&slot.samples, samples) {
                        slot.samples_epoch = slot.samples_epoch.wrapping_add(1).max(1);
                    }
                    slot.samples = samples.clone();
                    slot.analysis = analysis.clone();
                }
            }
            EngineEvent::Cal72Status {
                active,
                polling_now,
                status_text,
                last_cycle_utc,
                next_due_utc,
            } => {
                self.cal72_active = *active;
                self.cal72_polling_now = *polling_now;
                self.cal72_status_text = status_text.clone();
                self.cal72_last_cycle_utc = *last_cycle_utc;
                self.cal72_next_due_utc = *next_due_utc;
            }
            EngineEvent::VisaResourcesDiscovered(Ok(list)) => {
                self.discovered_visa = list.clone();
            }
            EngineEvent::GpibScanProgress {
                latest_hit: Some(h),
                ..
            } => {
                if let Some(ex) = self.gpib_scan_hits.iter_mut().find(|x| x.pad == h.pad) {
                    *ex = h.clone();
                } else {
                    self.gpib_scan_hits.push(h.clone());
                }
            }
            EngineEvent::GpibScanCompleted { hits, .. } => {
                self.gpib_scan_hits = hits.clone();
            }
            EngineEvent::PrecheckCompleted { ok, summary_lines } => {
                self.precheck_summary = Some((*ok, summary_lines.clone()));
            }
            EngineEvent::ManualQueryReply { reply, .. } => {
                self.last_manual_reply = Some(reply.clone());
            }
            _ => {}
        }
    }
}

struct WebMcpSync(Arc<RwLock<SharedWebSnapshot>>);

impl pandora_core::mcp::McpStateSync for WebMcpSync {
    fn pull_into(&self, state: &mut pandora_core::mcp::McpTrackedState) {
        let g = self.0.read().unwrap_or_else(|e| e.into_inner());
        state.run_config = g.run_config.clone();
        state.calibrator_state = g.calibrator_state.clone();
        state.meter_state = g.meter_state.clone();
        state.meter_5790a_state = g.meter_5790a_state.clone();
        state.phase_status = g.phase_status.clone();
        state.pending_gate = g.pending_gate.clone();
        state.completed_results = g.completed_results.clone();
        state.activity_log = g.activity_log.clone();
        state.bus_events = g.bus_events.clone();
        state.discovered_visa = g.discovered_visa.clone();
        state.gpib_scan_hits = g.gpib_scan_hits.clone();
        state.precheck_summary = g.precheck_summary.clone();
        state.last_manual_reply = g.last_manual_reply.clone();
        state.cal72_config = g.cal72_config.clone();
        state.cal72_active = g.cal72_active;
        state.cal72_status_text = g.cal72_status_text.clone();
        state.cal72_slots = g
            .cal72_slots
            .iter()
            .zip(g.cal72_config.slots.iter())
            .map(|(v, cfg_s)| pandora_core::mcp::McpCal72SlotSnapshot {
                slot_id: v.slot_id.clone(),
                label: v.label.clone(),
                enabled: v.enabled,
                endpoint: cfg_s.endpoint.clone(),
                sample_count: v.samples.len(),
                latest_sample: v.samples.last().cloned(),
                analysis: v.analysis.clone(),
            })
            .collect();
    }

    fn push_from(&self, state: &pandora_core::mcp::McpTrackedState) {
        let mut g = self.0.write().unwrap_or_else(|e| e.into_inner());
        if g.run_config.calibrator_endpoint != state.run_config.calibrator_endpoint
            || g.run_config.meter_endpoint != state.run_config.meter_endpoint
            || g.run_config.meter_5790a_endpoint != state.run_config.meter_5790a_endpoint
            || g.run_config.calibrator_family != state.run_config.calibrator_family
            || g.run_config.meter_3458a_enabled != state.run_config.meter_3458a_enabled
        {
            g.mcp_config_dirty = true;
        }
        g.run_config = state.run_config.clone();
        g.calibrator_state = state.calibrator_state.clone();
        g.meter_state = state.meter_state.clone();
        g.meter_5790a_state = state.meter_5790a_state.clone();
        g.phase_status = state.phase_status.clone();
        g.gpib_scan_hits = state.gpib_scan_hits.clone();
        g.precheck_summary = state.precheck_summary.clone();
        g.last_manual_reply = state.last_manual_reply.clone();
    }
}

pub struct WebServerHandle {
    pub bound_addr: String,
    stop_flag: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl WebServerHandle {
    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(&self.bound_addr);
        if let Some(jh) = self.join_handle.take() {
            let _ = jh.join();
        }
    }
}

impl Drop for WebServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Starts the embedded HTTP/JSON web server, automatically stepping to `6381..=6389` if the default
/// port `6380` is already bound by a sibling tool or background OS service.
pub fn spawn_web_server_with_port_fallback(
    bind_addr: &str,
    shared: Arc<RwLock<SharedWebSnapshot>>,
    channels: EngineChannels,
) -> Result<(WebServerHandle, Option<String>), String> {
    match spawn_web_server(bind_addr, shared.clone(), channels.clone()) {
        Ok(h) => Ok((h, None)),
        Err(first_err) => {
            if let Some((host, port_s)) = bind_addr.rsplit_once(':') {
                if port_s.trim().parse::<u16>() == Ok(DEFAULT_WEB_PORT) {
                    for alt_p in (DEFAULT_WEB_PORT + 1)..=(DEFAULT_WEB_PORT + 9) {
                        let candidate = format!("{}:{alt_p}", host.trim());
                        if let Ok(h) =
                            spawn_web_server(&candidate, shared.clone(), channels.clone())
                        {
                            let note = format!(
                                "Port {DEFAULT_WEB_PORT} already in use; bound Web UI on {}",
                                h.bound_addr
                            );
                            return Ok((h, Some(note)));
                        }
                    }
                }
            }
            Err(first_err)
        }
    }
}

/// Starts the embedded HTTP/JSON web server on `bind_addr` (e.g. `"127.0.0.1:6380"` or `"0.0.0.0:6380"`).
pub fn spawn_web_server(
    bind_addr: &str,
    shared: Arc<RwLock<SharedWebSnapshot>>,
    channels: EngineChannels,
) -> Result<WebServerHandle, String> {
    {
        let g = shared.read().unwrap_or_else(|e| e.into_inner());
        validate_lan_bind_security(&g.security, bind_addr)?;
    }

    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("Failed to bind web interface on {bind_addr}: {e}"))?;
    let bound_socket_addr = listener.local_addr().ok();
    let actual_addr = bound_socket_addr
        .map(|a| a.to_string())
        .unwrap_or_else(|| bind_addr.to_string());
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking failed: {e}"))?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = stop_flag.clone();
    let sessions: Arc<Mutex<Vec<(String, Instant)>>> = Arc::new(Mutex::new(Vec::new()));
    let pin_lockout: Arc<Mutex<(u32, Option<Instant>)>> = Arc::new(Mutex::new((0, None)));
    let active_conns = Arc::new(AtomicUsize::new(0));
    let conns_per_ip: Arc<Mutex<std::collections::HashMap<std::net::IpAddr, usize>>> =
        Arc::new(Mutex::new(std::collections::HashMap::new()));

    let jh = thread::Builder::new()
        .name("cal5700-web-srv".into())
        .spawn(move || {
            while !stop_clone.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((mut stream, peer)) => {
                        if stop_clone.load(Ordering::SeqCst) {
                            break;
                        }
                        let peer_ip = peer.ip();
                        let is_loopback = peer_ip.is_loopback();
                        let cap = if is_loopback {
                            MAX_ACTIVE_CONNECTIONS + LOOPBACK_EMERGENCY_RESERVE
                        } else {
                            MAX_ACTIVE_CONNECTIONS
                        };
                        let per_ip_exceeded = if is_loopback {
                            false
                        } else {
                            let mut map = conns_per_ip.lock().unwrap_or_else(|e| e.into_inner());
                            let cnt = map.entry(peer_ip).or_insert(0);
                            if *cnt >= MAX_CONNS_PER_IP {
                                true
                            } else {
                                *cnt += 1;
                                false
                            }
                        };
                        if per_ip_exceeded || active_conns.load(Ordering::SeqCst) >= cap {
                            if !is_loopback && !per_ip_exceeded {
                                let mut map =
                                    conns_per_ip.lock().unwrap_or_else(|e| e.into_inner());
                                if let Some(c) = map.get_mut(&peer_ip) {
                                    *c = c.saturating_sub(1);
                                    if *c == 0 {
                                        map.remove(&peer_ip);
                                    }
                                }
                            }
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                            let _ = write_json(&mut stream, 503, r#"{"error":"Server busy"}"#);
                            continue;
                        }
                        active_conns.fetch_add(1, Ordering::SeqCst);
                        let conns_ctr = active_conns.clone();
                        let ip_map = conns_per_ip.clone();
                        let st = shared.clone();
                        let ch = channels.clone();
                        let sess = sessions.clone();
                        let lock = pin_lockout.clone();
                        // Handle each short HTTP request on a bounded worker
                        thread::spawn(move || {
                            struct ActiveConnGuard {
                                total: Arc<AtomicUsize>,
                                ip_map:
                                    Arc<Mutex<std::collections::HashMap<std::net::IpAddr, usize>>>,
                                peer_ip: Option<std::net::IpAddr>,
                            }
                            impl Drop for ActiveConnGuard {
                                fn drop(&mut self) {
                                    self.total.fetch_sub(1, Ordering::SeqCst);
                                    if let Some(ip) = self.peer_ip {
                                        let mut map =
                                            self.ip_map.lock().unwrap_or_else(|e| e.into_inner());
                                        if let Some(c) = map.get_mut(&ip) {
                                            *c = c.saturating_sub(1);
                                            if *c == 0 {
                                                map.remove(&ip);
                                            }
                                        }
                                    }
                                }
                            }
                            let _guard = ActiveConnGuard {
                                total: conns_ctr,
                                ip_map,
                                peer_ip: if is_loopback { None } else { Some(peer_ip) },
                            };
                            let _ = handle_http_connection(
                                stream,
                                &st,
                                &ch,
                                bound_socket_addr,
                                &sess,
                                &lock,
                            );
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => {
                        thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })
        .map_err(|e| format!("Failed to spawn web server thread: {e}"))?;

    Ok(WebServerHandle {
        bound_addr: actual_addr,
        stop_flag,
        join_handle: Some(jh),
    })
}

/// Runs `cal5700` in pure headless daemon mode (no X11/Wayland/OpenGL required — ideal for
/// Raspberry Pi, Linux `systemd`, or Windows Services), serving the Web UI until `stop_signal` or termination.
pub fn run_headless_web_daemon(
    flavor: AppFlavor,
    bind_override: Option<String>,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: PathBuf,
) -> Result<(), String> {
    run_headless_web_daemon_until_stop(
        flavor,
        bind_override,
        start_in_sim,
        fresh_session,
        store_path,
        Arc::new(AtomicBool::new(false)),
    )
}

pub fn run_headless_web_daemon_until_stop(
    flavor: AppFlavor,
    bind_override: Option<String>,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: PathBuf,
    stop_signal: Arc<AtomicBool>,
) -> Result<(), String> {
    let store = UserProfilesStore::load_for_flavor(&store_path, flavor);
    let channels = pandora_core::spawn_engine();
    let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(flavor, start_in_sim)));

    {
        let mut guard = shared.write().unwrap_or_else(|e| e.into_inner());
        if let Ok(js) = serde_json::to_string_pretty(&store) {
            guard.config_export_json = redact_config_export_json(&js);
        }
        if let Some(ref snap) = store.last_session {
            guard.security = snap.web_security.clone();
            if !start_in_sim {
                guard.run_config.calibrator_endpoint = snap.calibrator.to_endpoint();
                guard.run_config.meter_endpoint = snap.meter.to_endpoint();
            }
            if let Some(saved_fam) = snap.calibrator_family {
                let fam_ok = match flavor {
                    AppFlavor::Datron4708 => saved_fam.is_datron(),
                    AppFlavor::Cal57xx => !saved_fam.is_datron(),
                    AppFlavor::Study3458a => true,
                };
                if fam_ok {
                    guard.run_config.calibrator_family = saved_fam;
                }
            }
            guard.run_config.datron_opt_20_acv = snap.datron_opt_20_acv;
            guard.run_config.datron_opt_30_hv_1000v = snap.datron_opt_30_hv_1000v;
            guard.run_config.datron_opt_40_current = snap.datron_opt_40_current;
            guard.run_config.datron_opt_50_resistance = snap.datron_opt_50_resistance;
            guard.run_config.datron_opt_60_current_10a = snap.datron_opt_60_current_10a;
            guard.run_config.datron_opt_70_wideband = snap.datron_opt_70_wideband;
            guard.run_config.meter_has_opt002 = snap.meter_has_opt002;
            guard.graph_time_axis_mode = snap.graph_time_axis_mode;
            if let Some(ref c72) = snap.cal72_monitor {
                guard.cal72_config = c72.clone();
            } else {
                guard.cal72_config.log_dir = PathBuf::from(snap.cal72_log_dir_text.trim());
            }
        }
    }

    let (log_dir, auto_res, cal72_cfg, default_bind, has_pin) = {
        let g = shared.read().unwrap_or_else(|e| e.into_inner());
        (
            g.cal72_config.log_dir.clone(),
            g.cal72_config.auto_resume_on_launch,
            g.cal72_config.clone(),
            g.security.bind_addr.clone(),
            g.security.has_pin(),
        )
    };
    if fresh_session && flavor == AppFlavor::Study3458a {
        let _ = channels
            .cmd_tx
            .send(EngineCommand::ArchiveAndResetAllCal72 {
                config: cal72_cfg,
                start_immediately: false,
            });
    } else if flavor == AppFlavor::Study3458a {
        let _ = channels
            .cmd_tx
            .send(EngineCommand::LoadOrResumeCal72Session {
                log_dir,
                allow_auto_resume: auto_res,
            });
    }

    let bind = bind_override.unwrap_or(default_bind);
    let (mut srv, _) =
        spawn_web_server_with_port_fallback(&bind, shared.clone(), channels.clone())?;
    println!("{}", flavor.window_title());
    println!("{}", crate::CLI_CREDITS_LINE);
    println!(
        "{} headless server listening on http://{} (PIN required: {})",
        flavor.bin_name(),
        srv.bound_addr,
        has_pin
    );

    while !stop_signal.load(Ordering::SeqCst) {
        match channels.recv_event_timeout(Duration::from_millis(200)) {
            Ok(Some(ev)) => {
                shared
                    .write()
                    .unwrap_or_else(|e| e.into_inner())
                    .apply_engine_event(&ev);
            }
            Ok(None) => {}
            Err(_) => break,
        }
    }

    // Graceful service shutdown: place instruments in LOCAL / STANDBY and close HTTP socket
    channels.trigger_emergency_standby();
    let _ = channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
    srv.stop();
    Ok(())
}

// ============================================================================
// Minimal, Auditable Pure-Rust HTTP/1.1 Parser & JSON Router
// ============================================================================

#[derive(Serialize)]
struct ApiSlotResponse<'a> {
    slot_id: &'a str,
    label: &'a str,
    enabled: bool,
    samples: &'a [Cal72Sample],
    samples_delta: bool,
    samples_epoch: u64,
    samples_total: usize,
    analysis: &'a Cal72SlotAnalysis,
}

#[derive(Serialize)]
struct ApiStateResponse<'a> {
    app_flavor: AppFlavor,
    app_version: &'static str,
    git_hash: &'static str,
    platform: &'static str,
    pin_required: bool,
    authenticated: bool,
    calibrator_state: &'a Option<CalibratorLiveState>,
    meter_state: &'a Option<Meter3458ALiveState>,
    phase_title: &'a str,
    phase_progress: f32,
    phase_running: bool,
    settling_countdown: &'a Option<(String, f64, f64)>,
    control_seq: u64,
    pending_gate_id: Option<u64>,
    pending_gate: Option<&'a OperatorGate>,
    pending_gate_context: pandora_core::GateContext,
    cable_harness: CableHarnessMode,
    completed_results: &'a [RangePointResult],
    completed_results_delta: bool,
    completed_results_epoch: u64,
    completed_results_total: usize,
    activity_log: Vec<(String, String, String)>,
    activity_log_seq: u64,
    activity_log_delta: bool,
    cal72_active: bool,
    cal72_polling_now: bool,
    cal72_status_text: &'a str,
    cal72_next_due_secs: Option<i64>,
    cal72_interval_minutes: u32,
    graph_time_axis_mode: pandora_core::GraphTimeAxisMode,
    cal72_slots: Vec<ApiSlotResponse<'a>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PinCheckOutcome {
    Valid,
    Invalid,
    LockedOut,
}

/// Shared PIN verification and brute-force lockout accounting used by both `POST /api/auth`
/// and the `X-Pandora-Pin` / `X-Cal5700-Pin` request header path.
fn verify_pin_with_lockout(
    security: &WebSecurityConfig,
    candidate_pin: &str,
    pin_lockout: &Arc<Mutex<(u32, Option<Instant>)>>,
) -> PinCheckOutcome {
    {
        let lock = pin_lockout.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(until) = lock.1 {
            if Instant::now() < until {
                return PinCheckOutcome::LockedOut;
            }
        }
    }
    if security.verify_pin(candidate_pin) {
        let mut lock = pin_lockout.lock().unwrap_or_else(|e| e.into_inner());
        *lock = (0, None);
        PinCheckOutcome::Valid
    } else {
        {
            let mut lock = pin_lockout.lock().unwrap_or_else(|e| e.into_inner());
            lock.0 = lock.0.saturating_add(1);
            if lock.0 >= 5 {
                let secs = match lock.0 - 5 {
                    0 => 2,
                    1 => 5,
                    2 => 15,
                    _ => 60,
                };
                lock.1 = Some(Instant::now() + Duration::from_secs(secs));
            }
        }
        // Brief constant back-off against PIN brute-force (outside any lock)
        thread::sleep(Duration::from_millis(350));
        PinCheckOutcome::Invalid
    }
}

#[derive(Deserialize)]
struct AuthPinReq {
    pin: String,
}

#[derive(Deserialize)]
struct DeepReq {
    slot_idx: usize,
    #[serde(default = "default_const_key")]
    constant_key: String,
    #[serde(default = "default_true")]
    compensate_ltz_steps: bool,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    param_a: f64,
    #[serde(default)]
    param_b: f64,
    #[serde(default)]
    rezero: bool,
    ref_temp_c: Option<f64>,
    iso_target_c: Option<f64>,
    #[serde(default = "default_iso_tol")]
    iso_tol_c: f64,
    #[serde(default)]
    epoch_origin_idx: Option<usize>,
}

fn default_const_key() -> String {
    "CAL72".to_string()
}

fn default_true() -> bool {
    true
}

fn default_iso_tol() -> f64 {
    0.055
}

#[derive(Deserialize)]
struct WebImportCsvReq {
    slot_idx: usize,
    #[serde(default)]
    format: String,
    #[serde(default)]
    merge: bool,
    #[serde(default)]
    start_session: bool,
    csv_text: String,
}

#[derive(Deserialize)]
struct GateResolveReq {
    #[serde(default)]
    gate_id: Option<u64>,
    decision: String,
    #[serde(default)]
    cable_harness: Option<CableHarnessMode>,
}

#[derive(Deserialize)]
struct SessionResetReq {
    #[serde(default)]
    start_immediately: bool,
}

fn handle_http_connection(
    mut stream: TcpStream,
    shared: &Arc<RwLock<SharedWebSnapshot>>,
    channels: &EngineChannels,
    bound_socket_addr: Option<SocketAddr>,
    sessions: &Arc<Mutex<Vec<(String, Instant)>>>,
    pin_lockout: &Arc<Mutex<(u32, Option<Instant>)>>,
) -> std::io::Result<()> {
    let req_start = Instant::now();
    // On BSD / macOS (XNU), sockets accepted from a non-blocking TcpListener inherit O_NONBLOCK;
    // explicitly switch accepted client streams to blocking mode so read/write timeouts govern I/O.
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(HEADER_DEADLINE));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let Some(rem) = HEADER_DEADLINE.checked_sub(req_start.elapsed()) else {
            return write_json(&mut stream, 408, r#"{"error":"Request header timeout"}"#);
        };
        let _ = stream.set_read_timeout(Some(rem.max(Duration::from_millis(1))));
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return write_json(&mut stream, 400, r#"{"error":"Header too large"}"#);
        }
    };

    let header_str = String::from_utf8_lossy(&buf[..header_end]).to_string();
    let mut lines = header_str.lines();
    let req_line = lines.next().unwrap_or("");
    let mut req_parts = req_line.split_whitespace();
    let method = req_parts.next().unwrap_or("GET");
    let raw_path = req_parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or("/");

    let mut content_len = 0usize;
    let mut client_token = String::new();
    let mut client_seq: Option<u64> = None;
    let mut client_pin = String::new();
    let mut host_header = String::new();
    let mut origin_header: Option<String> = None;
    for hdr in lines {
        if let Some((k, v)) = hdr.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            if kl == "content-length" {
                content_len = v.trim().parse::<usize>().unwrap_or(0);
            } else if kl == "x-pandora-token" || kl == "x-cal5700-token" {
                // `X-Pandora-Token` is the primary name; `X-Cal5700-Token` is the legacy alias.
                client_token = v.trim().to_string();
            } else if kl == "x-pandora-seq" {
                client_seq = v.trim().parse::<u64>().ok();
            } else if kl == "x-pandora-pin" || kl == "x-cal5700-pin" {
                client_pin = v.trim().to_string();
            } else if kl == "host" {
                host_header = v.trim().to_string();
            } else if kl == "origin" {
                origin_header = Some(v.trim().to_string());
            }
        }
    }

    // D4: Validate Host header (and Origin on all POST routes) before reading body
    let effective_bound = match bound_socket_addr {
        Some(b) if b.ip().is_unspecified() => stream.local_addr().ok().or(Some(b)),
        other => other,
    };
    if let Err(msg) = validate_host_and_origin(
        effective_bound,
        &host_header,
        method,
        path,
        origin_header.as_deref(),
    ) {
        let body = serde_json::json!({ "error": msg }).to_string();
        return write_json(&mut stream, 403, &body);
    }

    // D5: Reset All / Emergency standby is always allowed without PIN and reads 0 body bytes
    if method == "POST" && (path == "/api/emergency-standby" || path == "/api/reset-all") {
        channels.trigger_emergency_standby();
        bump_seq(shared);
        return write_json(&mut stream, 200, r#"{"ok":true,"action":"reset_all"}"#);
    }

    // D2/D3/D5: Check authentication BEFORE reading any POST body for protected endpoints
    let (pin_required, is_authed, pin_locked_out) = {
        let security_opt = {
            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            if g.security.has_pin() {
                Some(g.security.clone())
            } else {
                None
            }
        };
        if let Some(sec) = security_opt {
            let mut matched = false;
            if !client_token.is_empty() {
                let mut sess = sessions.lock().unwrap_or_else(|e| e.into_inner());
                sess.retain(|(_, ts)| ts.elapsed() < SESSION_TTL);
                for (tok, _) in sess.iter() {
                    if constant_time_eq(tok.as_bytes(), client_token.as_bytes()) {
                        matched = true;
                    }
                }
            }
            let mut locked_out = false;
            if !matched && !client_pin.is_empty() {
                match verify_pin_with_lockout(&sec, &client_pin, pin_lockout) {
                    PinCheckOutcome::Valid => matched = true,
                    PinCheckOutcome::LockedOut => locked_out = true,
                    PinCheckOutcome::Invalid => {}
                }
            }
            (true, matched, locked_out)
        } else {
            (false, true, false)
        }
    };

    if pin_locked_out {
        return write_json(
            &mut stream,
            429,
            r#"{"ok":false,"error":"Too many failed PIN attempts. Try again later."}"#,
        );
    }

    let is_public_route = matches!(
        (method, path),
        ("GET", "/")
            | ("GET", "/index.html")
            | ("GET", "/help")
            | ("GET", "/help.html")
            | ("GET", "/api/version")
            | ("POST", "/api/auth")
            | ("POST", "/api/check-updates")
            | ("POST", "/mcp")
    );

    if !is_public_route && !is_authed {
        return write_json(
            &mut stream,
            401,
            r#"{"error":"Control locked — enter your configured PIN to unlock"}"#,
        );
    }

    let max_body = if method == "POST" && path == "/api/auth" {
        MAX_AUTH_BODY_BYTES
    } else {
        MAX_HTTP_BODY_BYTES
    };
    if content_len > max_body {
        return write_json(&mut stream, 413, r#"{"error":"Payload too large"}"#);
    }

    let body_start = header_end + 4;
    while buf.len() < body_start + content_len {
        let Some(rem) = TOTAL_DEADLINE.checked_sub(req_start.elapsed()) else {
            return write_json(&mut stream, 408, r#"{"error":"Request body timeout"}"#);
        };
        let _ = stream.set_read_timeout(Some(rem.max(Duration::from_millis(1))));
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body_bytes = if buf.len() >= body_start {
        &buf[body_start..(body_start + content_len).min(buf.len())]
    } else {
        &[]
    };

    match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => write_response(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            WEB_UI_HTML.as_bytes(),
        ),
        ("GET", "/help") | ("GET", "/help.html") => write_response(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            WIRING_HELP_HTML.as_bytes(),
        ),
        ("GET", "/api/state") => {
            let mut known_seq: Option<u64> = None;
            let mut known_slot_counts: Option<Vec<usize>> = None;
            let mut known_slot_epochs: Option<Vec<u64>> = None;
            let mut known_results_len: Option<usize> = None;
            let mut known_results_epoch: Option<u64> = None;
            if let Some((_, qs)) = raw_path.split_once('?') {
                for kv in qs.split('&') {
                    if let Some((k, v)) = kv.split_once('=') {
                        match k {
                            "log_seq" => known_seq = v.parse::<u64>().ok(),
                            "slot_counts" => {
                                let parsed: Option<Vec<usize>> = if v.is_empty() {
                                    Some(Vec::new())
                                } else {
                                    v.split(',').map(|s| s.parse::<usize>().ok()).collect()
                                };
                                known_slot_counts = parsed;
                            }
                            "slot_epochs" => {
                                let parsed: Option<Vec<u64>> = if v.is_empty() {
                                    Some(Vec::new())
                                } else {
                                    v.split(',').map(|s| s.parse::<u64>().ok()).collect()
                                };
                                known_slot_epochs = parsed;
                            }
                            "results_len" => known_results_len = v.parse::<usize>().ok(),
                            "results_epoch" => known_results_epoch = v.parse::<u64>().ok(),
                            _ => {}
                        }
                    }
                }
            }
            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            let next_secs = g
                .cal72_next_due_utc
                .map(|d| (d - Utc::now()).num_seconds().max(0));
            let (activity_log_delta, take_n) = match known_seq {
                Some(seq)
                    if seq <= g.activity_log_seq
                        && (g.activity_log_seq - seq) as usize <= g.activity_log.len() =>
                {
                    (true, (g.activity_log_seq - seq) as usize)
                }
                _ => (false, g.activity_log.len()),
            };
            let log_items: Vec<(String, String, String)> = g
                .activity_log
                .iter()
                .take(take_n)
                .map(|(ts, lvl, msg)| {
                    (
                        ts.format("%H:%M:%S").to_string(),
                        format!("{lvl:?}"),
                        msg.clone(),
                    )
                })
                .collect();
            let (completed_results_slice, completed_results_delta) =
                match (known_results_len, known_results_epoch) {
                    (Some(len), Some(ep))
                        if ep == g.completed_results_epoch && len <= g.completed_results.len() =>
                    {
                        (&g.completed_results[len..], true)
                    }
                    _ => (&g.completed_results[..], false),
                };
            let cal72_slots: Vec<ApiSlotResponse<'_>> = g
                .cal72_slots
                .iter()
                .enumerate()
                .map(|(idx, slot)| {
                    let client_cnt = known_slot_counts.as_ref().and_then(|v| v.get(idx).copied());
                    let client_ep = known_slot_epochs.as_ref().and_then(|v| v.get(idx).copied());
                    let (samples_slice, samples_delta) = match (client_cnt, client_ep) {
                        (Some(cnt), Some(ep))
                            if ep == slot.samples_epoch && cnt <= slot.samples.len() =>
                        {
                            (&slot.samples[cnt..], true)
                        }
                        _ => (&slot.samples[..], false),
                    };
                    ApiSlotResponse {
                        slot_id: &slot.slot_id,
                        label: &slot.label,
                        enabled: slot.enabled,
                        samples: samples_slice,
                        samples_delta,
                        samples_epoch: slot.samples_epoch,
                        samples_total: slot.samples.len(),
                        analysis: &slot.analysis,
                    }
                })
                .collect();
            let resp = ApiStateResponse {
                app_flavor: g.app_flavor,
                app_version: APP_VERSION,
                git_hash: APP_GIT_HASH,
                platform: platform_label(),
                pin_required,
                authenticated: is_authed,
                calibrator_state: &g.calibrator_state,
                meter_state: &g.meter_state,
                phase_title: &g.phase_status.1,
                phase_progress: g.phase_status.2,
                phase_running: g.phase_status.3,
                settling_countdown: &g.settling_countdown,
                control_seq: g.control_seq,
                pending_gate_id: g.pending_gate.as_ref().map(|(id, _)| *id),
                pending_gate: g.pending_gate.as_ref().map(|(_, gate)| gate),
                pending_gate_context: g.pending_gate_context,
                cable_harness: g.run_config.cable_harness,
                completed_results: completed_results_slice,
                completed_results_delta,
                completed_results_epoch: g.completed_results_epoch,
                completed_results_total: g.completed_results.len(),
                activity_log: log_items,
                activity_log_seq: g.activity_log_seq,
                activity_log_delta,
                cal72_active: g.cal72_active,
                cal72_polling_now: g.cal72_polling_now,
                cal72_status_text: &g.cal72_status_text,
                cal72_next_due_secs: next_secs,
                cal72_interval_minutes: g.cal72_config.interval_minutes,
                graph_time_axis_mode: g.graph_time_axis_mode,
                cal72_slots,
            };
            let js = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".into());
            write_json(&mut stream, 200, &js)
        }
        ("POST", "/api/deep") => {
            let Ok(req) = serde_json::from_slice::<DeepReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid deep request JSON"}"#);
            };
            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            let Some(slot) = g.cal72_slots.get(req.slot_idx) else {
                return write_json(&mut stream, 404, r#"{"error":"Slot not found"}"#);
            };
            let win_mode = match req.mode.as_str() {
                "skip_h" => AnalysisWindowMode::SkipInitialHours(req.param_a),
                "trail_h" => AnalysisWindowMode::TrailingHours(req.param_a),
                "custom_d" => AnalysisWindowMode::ElapsedHoursRange {
                    start_h: req.param_a * 24.0,
                    end_h: req.param_b * 24.0,
                },
                _ => AnalysisWindowMode::FullSession,
            };
            let spec = AnalysisWindowSpec {
                mode: win_mode,
                rezero_to_window_start: req.rezero,
                reference_temp_c: req.ref_temp_c,
                iso_target_temp_c: req.iso_target_c,
                iso_tolerance_c: req.iso_tol_c.clamp(0.01, 2.0),
                lab_temp_guard_plus_minus_c: 1.0,
                constant_key: req.constant_key,
                compensate_ltz_steps: req.compensate_ltz_steps,
                drift_limit_ppm_per_day: g.cal72_config.drift_limit_ppm_per_day,
                ..AnalysisWindowSpec::default()
            };
            let eff_samples =
                pandora_core::reanchor_samples_at_epoch(&slot.samples, req.epoch_origin_idx);
            let deep = analyze_slot_deep(&slot.slot_id, &eff_samples, &spec);
            let js = serde_json::to_string(&deep).unwrap_or_else(|_| "{}".into());
            write_json(&mut stream, 200, &js)
        }
        ("GET", p) if p.starts_with("/api/csv/") => {
            let idx_str = p.trim_start_matches("/api/csv/");
            let Ok(idx) = idx_str.parse::<usize>() else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid slot index"}"#);
            };
            let (slot_id, samples) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let Some(s) = g.cal72_slots.get(idx) else {
                    return write_json(&mut stream, 404, r#"{"error":"Slot not found"}"#);
                };
                (s.slot_id.clone(), s.samples.clone())
            };
            let safe_slot_id = sanitize_slot_id(&slot_id);
            let mut csv = String::with_capacity(CAL72_CSV_HEADER.len() + samples.len() * 120 + 2);
            csv.push_str(CAL72_CSV_HEADER);
            csv.push('\n');
            for s in &samples {
                csv.push_str(&s.to_csv_line());
                csv.push('\n');
            }
            let filename = format!("{safe_slot_id}_cal72.csv");
            write_download_response(
                &mut stream,
                "text/csv; charset=utf-8",
                &filename,
                csv.as_bytes(),
            )
        }
        ("POST", "/api/auth") => {
            let Ok(req) = serde_json::from_slice::<AuthPinReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"ok":false,"error":"Invalid JSON"}"#);
            };
            let sec = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                g.security.clone()
            };
            match verify_pin_with_lockout(&sec, &req.pin, pin_lockout) {
                PinCheckOutcome::LockedOut => write_json(
                    &mut stream,
                    429,
                    r#"{"ok":false,"error":"Too many failed PIN attempts. Try again later."}"#,
                ),
                PinCheckOutcome::Valid => {
                    let tok = generate_session_token();
                    {
                        let mut sess = sessions.lock().unwrap_or_else(|e| e.into_inner());
                        sess.retain(|(_, ts)| ts.elapsed() < SESSION_TTL);
                        if sess.len() >= MAX_SESSIONS {
                            sess.remove(0);
                        }
                        sess.push((tok.clone(), Instant::now()));
                    }
                    write_json(
                        &mut stream,
                        200,
                        &format!(r#"{{"ok":true,"token":"{tok}"}}"#),
                    )
                }
                PinCheckOutcome::Invalid => {
                    write_json(&mut stream, 401, r#"{"ok":false,"error":"Incorrect PIN"}"#)
                }
            }
        }
        // Public read-only version & on-demand GitHub release check (15s cache to protect rate limit)
        ("GET", "/api/version") => {
            let flavor = shared.read().unwrap_or_else(|e| e.into_inner()).app_flavor;
            let body = serde_json::json!({
                "app": flavor.bin_name(),
                "version": APP_VERSION,
                "git_hash": APP_GIT_HASH,
                "platform": platform_label(),
            });
            write_json(&mut stream, 200, &body.to_string())
        }
        ("POST", "/api/check-updates") => {
            let force = raw_path.contains("force=1");
            let (flavor, cached) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let hit = if force {
                    None
                } else {
                    g.cached_update_check.as_ref().and_then(|(ts, res)| {
                        (ts.elapsed() < Duration::from_secs(15)).then(|| res.clone())
                    })
                };
                (g.app_flavor, hit)
            };
            let result = match cached {
                Some(r) => r,
                None => {
                    let fresh = fetch_latest_release(flavor);
                    let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                    g.cached_update_check = Some((Instant::now(), fresh.clone()));
                    fresh
                }
            };
            match result {
                Ok(report) => {
                    let body = serde_json::json!({ "ok": true, "report": report });
                    write_json(&mut stream, 200, &body.to_string())
                }
                Err(err_msg) => {
                    let body = serde_json::json!({ "ok": false, "error": err_msg });
                    write_json(&mut stream, 200, &body.to_string())
                }
            }
        }
        // Built-in Model Context Protocol (MCP) JSON-RPC 2.0 endpoint (`POST /mcp`):
        // Allows AI agents (or `Pandora-57xx --mcp --attach`) to inspect and drive the live app!
        ("POST", "/mcp") => {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
            let Ok(req_val) = serde_json::from_slice::<serde_json::Value>(body_bytes) else {
                let err_body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": { "code": -32700, "message": "Parse error: invalid JSON" }
                });
                return write_json(&mut stream, 400, &err_body.to_string());
            };
            if pin_required
                && !is_authed
                && !pandora_core::mcp::McpEngineSession::is_readonly_or_emergency_request(&req_val)
            {
                let err_body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_val.get("id").cloned().unwrap_or(serde_json::Value::Null),
                    "error": {
                        "code": -32001,
                        "message": "Control locked — supply configured PIN via X-Pandora-Pin header or `--pin <PIN>`"
                    }
                });
                return write_json(&mut stream, 200, &err_body.to_string());
            }
            if !pandora_core::mcp::McpEngineSession::is_readonly_or_emergency_request(&req_val) {
                // An MCP control action changes state under any open browser tab.
                bump_seq(shared);
            }
            let (flavor, default_fam) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                (g.app_flavor, g.run_config.calibrator_family)
            };
            let mcp_sess = pandora_core::mcp::McpEngineSession::with_external_sync(
                flavor.bin_name(),
                APP_VERSION,
                channels.clone(),
                default_fam,
                Arc::new(WebMcpSync(Arc::clone(shared))),
            );
            match mcp_sess.handle_jsonrpc_value(&req_val) {
                Some(resp_val) => write_json(&mut stream, 200, &resp_val.to_string()),
                None => write_response(&mut stream, 202, "application/json", b""),
            }
        }
        // Physical safety: Reset All / Emergency Standby is ALWAYS allowed even without PIN unlock!
        ("POST", "/api/emergency-standby") | ("POST", "/api/reset-all") => {
            channels.trigger_emergency_standby();
            bump_seq(shared);
            write_json(&mut stream, 200, r#"{"ok":true,"action":"reset_all"}"#)
        }
        // All remaining mutating endpoints require PIN unlock when a PIN is configured:
        _ if !is_authed => write_json(
            &mut stream,
            401,
            r#"{"error":"Control locked — enter your configured PIN to unlock"}"#,
        ),
        ("POST", "/api/cal72/start") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            let _ = channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                config: cfg,
                capture_immediately: true,
            });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/cal72/stop") => {
            // Safety: Stop is always accepted, whatever sequence the tab carries.
            let _ = channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
            let seq = bump_seq(shared);
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/cal72/poll-now") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            let _ = channels
                .cmd_tx
                .send(EngineCommand::TriggerCal72PollNow { config: cfg });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/cal72/annotate") => {
            #[derive(Deserialize)]
            struct WebAnnotateReq {
                slot_id: String,
                sample_index: usize,
                #[serde(default)]
                annotation: Option<String>,
            }
            let Ok(req) = serde_json::from_slice::<WebAnnotateReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid annotate JSON"}"#);
            };
            let cleaned = req
                .annotation
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if let Ok(mut g) = shared.write() {
                if let Some(slot) = g.cal72_slots.iter_mut().find(|s| s.slot_id == req.slot_id) {
                    if let Some(sample) = slot.samples.get_mut(req.sample_index) {
                        sample.annotation = cleaned.clone();
                    }
                }
            }
            let _ = channels
                .cmd_tx
                .send(EngineCommand::SetCal72SampleAnnotation {
                    slot_id: req.slot_id,
                    sample_index: req.sample_index,
                    annotation: cleaned,
                });
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("POST", "/api/cal72/import") => {
            let Ok(req) = serde_json::from_slice::<WebImportCsvReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid import JSON"}"#);
            };
            let fmt = match req.format.as_str() {
                "wingpib" => ExternalLogFormat::IanJohnstonWinGpib,
                "3458a_diag" => ExternalLogFormat::Tin3458aDiag,
                "x18" => ExternalLogFormat::XdevsX18Dsv,
                "xdevs_legacy" => ExternalLogFormat::XdevsLegacyKeyValDsv,
                "testcontroller" => ExternalLogFormat::TestController,
                "generic" => ExternalLogFormat::GenericDelimited,
                _ => ExternalLogFormat::AutoDetect,
            };
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            let Some(slot_cfg) = cfg.slots.get(req.slot_idx) else {
                return write_json(&mut stream, 404, r#"{"error":"Invalid slot"}"#);
            };
            // Verify parse upfront so browser gets immediate validation feedback
            if let Err(e) =
                ingest_external_log_str_with_format(&req.csv_text, &slot_cfg.slot_id, fmt)
            {
                let msg = serde_json::to_string(&e.to_string())
                    .unwrap_or_else(|_| "\"parse error\"".into());
                return write_json(&mut stream, 400, &format!(r#"{{"error":{msg}}}"#));
            }
            let safe_slot_id = sanitize_slot_id(&slot_cfg.slot_id);
            let rand_suffix = &generate_session_token()[..16];
            let staging_path = std::env::temp_dir().join(format!(
                "cal5700_web_upload_{safe_slot_id}_{rand_suffix}.log",
            ));
            if let Err(e) = std::fs::write(&staging_path, req.csv_text.as_bytes()) {
                return write_json(&mut stream, 500, &format!(r#"{{"error":"{e}"}}"#));
            }
            let _ = channels.cmd_tx.send(EngineCommand::ImportExternalCal72Log {
                config: cfg,
                slot_index: req.slot_idx,
                external_path: staging_path,
                format: fmt,
                merge_with_existing: req.merge,
                start_session_after_import: req.start_session,
            });
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("POST", "/api/bench/connect") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            let _ = channels
                .cmd_tx
                .send(EngineCommand::ConnectAndPoll { config: cfg });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/bench/disconnect") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            let _ = channels
                .cmd_tx
                .send(EngineCommand::DisconnectBench { config: cfg });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/gate/resolve") => {
            let Ok(req) = serde_json::from_slice::<GateResolveReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid JSON"}"#);
            };
            let dec = match req.decision.as_str() {
                "proceed" => match req.cable_harness {
                    Some(h_mode) => GateDecision::ProceedWithHarness(h_mode),
                    None => GateDecision::Proceed,
                },
                "acal" => GateDecision::RunAcalThenProceed,
                "skip" => GateDecision::SkipStep,
                _ => GateDecision::AbortToStandby,
            };
            let (active_gate_id, seq) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                let Some(&(expected_id, _)) = g.pending_gate.as_ref() else {
                    return write_json(
                        &mut stream,
                        409,
                        r#"{"error":"No operator gate currently pending"}"#,
                    );
                };
                if req.gate_id != Some(expected_id) {
                    return write_json(
                        &mut stream,
                        409,
                        r#"{"error":"Stale or missing gate_id for active operator gate"}"#,
                    );
                }
                // Aborting to standby is a safety action and is always accepted; any other
                // decision must carry the current control sequence.
                let seq = if matches!(dec, GateDecision::AbortToStandby) {
                    g.bump_control_seq()
                } else {
                    match g.claim_control_seq(client_seq) {
                        Ok(next) => next,
                        Err(err) => {
                            let body = err.body(g.control_seq);
                            drop(g);
                            return write_json(&mut stream, 409, &body);
                        }
                    }
                };
                if let Some(h_mode) = req.cable_harness {
                    g.run_config.cable_harness = h_mode;
                }
                g.pending_gate = None;
                (expected_id, seq)
            };
            let _ = channels.cmd_tx.send(EngineCommand::ResolveGate {
                gate_id: active_gate_id,
                decision: dec,
            });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/session/reset") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let req =
                serde_json::from_slice::<SessionResetReq>(body_bytes).unwrap_or(SessionResetReq {
                    start_immediately: false,
                });
            let (flavor, cfg, was_running, prior_results, out_dir) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                let running = g.phase_status.3;
                let prior = g.completed_results.clone();
                let o_dir = g.run_config.output_dir.clone();
                if g.app_flavor == AppFlavor::Cal57xx {
                    g.completed_results.clear();
                    g.pending_gate = None;
                    g.settling_countdown = None;
                    g.phase_status = (None, "Fresh session ready".into(), 0.0, false);
                }
                (g.app_flavor, g.cal72_config.clone(), running, prior, o_dir)
            };
            if flavor == AppFlavor::Study3458a {
                let _ = channels
                    .cmd_tx
                    .send(EngineCommand::ArchiveAndResetAllCal72 {
                        config: cfg,
                        start_immediately: req.start_immediately,
                    });
            } else {
                if was_running {
                    channels.trigger_emergency_standby();
                }
                if !prior_results.is_empty() {
                    let ts = Utc::now().format("%Y%m%dT%H%M%SZ");
                    let arch_dir = out_dir.join(format!("archive_{ts}"));
                    let _ = std::fs::create_dir_all(&arch_dir);
                    let _ = channels.cmd_tx.send(EngineCommand::ExportCsvJson {
                        results: prior_results,
                        csv_path: arch_dir.join(format!("57xxCal_archived_{ts}.csv")),
                        json_path: arch_dir.join(format!("57xxCal_archived_{ts}.json")),
                    });
                }
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("GET", "/api/config/export") => {
            let (raw_js, dl_name) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                (
                    g.config_export_json.clone(),
                    g.app_flavor.default_bundle_filename(),
                )
            };
            let js = redact_config_export_json(&raw_js);
            write_download_response(&mut stream, "application/json", dl_name, js.as_bytes())
        }
        _ => write_json(&mut stream, 404, r#"{"error":"Not found"}"#),
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn write_json(stream: &mut TcpStream, status: u16, json_body: &str) -> std::io::Result<()> {
    write_response(
        stream,
        status,
        "application/json; charset=utf-8",
        json_body.as_bytes(),
    )
}

fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    body: &[u8],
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
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    };
    let hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {CSP_HEADER}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn write_download_response(
    stream: &mut TcpStream,
    content_type: &str,
    filename: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let hdr = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Disposition: attachment; filename=\"{filename}\"\r\nContent-Length: {}\r\nX-Frame-Options: DENY\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: {CSP_HEADER}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn sanitize_slot_id(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if clean.is_empty() {
        "slot".to_string()
    } else {
        clean
    }
}

fn redact_config_export_json(raw: &str) -> String {
    let Ok(mut val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.to_string();
    };
    if let Some(obj) = val.as_object_mut() {
        if let Some(ls) = obj.get_mut("last_session").and_then(|v| v.as_object_mut()) {
            if let Some(ws) = ls.get_mut("web_security").and_then(|v| v.as_object_mut()) {
                ws.remove("pin_sha256_hex");
                ws.remove("pin_salt_hex");
            }
            if let Some(a34) = ls.get_mut("artifact_3458a").and_then(|v| v.as_object_mut()) {
                a34.insert(
                    "security_code".to_string(),
                    serde_json::Value::String(String::new()),
                );
            }
        }
        if let Some(ws) = obj.get_mut("web_security").and_then(|v| v.as_object_mut()) {
            ws.remove("pin_sha256_hex");
            ws.remove("pin_salt_hex");
        }
    }
    serde_json::to_string_pretty(&val).unwrap_or_else(|_| raw.to_string())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn parse_host_port(authority: &str) -> Option<(&str, Option<u16>)> {
    let s = authority.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('[') {
        let end = rest.find(']')?;
        let host = &rest[..end];
        let after = &rest[end + 1..];
        if after.is_empty() {
            return Some((host, None));
        }
        let port_str = after.strip_prefix(':')?;
        let port = port_str.parse::<u16>().ok()?;
        return Some((host, Some(port)));
    }
    if let Some((h, p)) = s.rsplit_once(':') {
        if !h.contains(':') {
            let port = p.parse::<u16>().ok()?;
            return Some((h, Some(port)));
        }
    }
    Some((s, None))
}

fn validate_host_and_origin(
    bound: Option<SocketAddr>,
    host_header: &str,
    method: &str,
    path: &str,
    origin_header: Option<&str>,
) -> Result<(), &'static str> {
    let Some((req_host, req_port)) = parse_host_port(host_header) else {
        return Err("Forbidden: missing or invalid Host header");
    };
    if let Some(b) = bound {
        if let Some(p) = req_port {
            if p != b.port() {
                return Err("Forbidden: Host port mismatch");
            }
        }
        if b.ip().is_loopback() {
            let is_local = req_host == "127.0.0.1"
                || req_host.eq_ignore_ascii_case("localhost")
                || req_host == "::1";
            if !is_local {
                return Err("Forbidden: Host rejected by DNS rebinding guard");
            }
        } else if b.ip().is_unspecified() {
            // Unspecified bind without a resolved local socket address: require an explicit IP literal
            // or localhost rather than accepting arbitrary attacker hostnames (DNS rebinding guard).
            let is_ip_or_local = req_host.parse::<std::net::IpAddr>().is_ok()
                || req_host.eq_ignore_ascii_case("localhost");
            if !is_ip_or_local {
                return Err("Forbidden: Host rejected by DNS rebinding guard");
            }
        } else if req_host != b.ip().to_string() {
            return Err("Forbidden: Host does not match bound address");
        }
    }

    let _ = path;
    if method == "POST" {
        if let Some(orig) = origin_header {
            let stripped = orig
                .strip_prefix("http://")
                .or_else(|| orig.strip_prefix("https://"))
                .ok_or("Forbidden: invalid Origin scheme")?;
            let authority = stripped.split('/').next().unwrap_or("");
            let Some((orig_host, orig_port)) = parse_host_port(authority) else {
                return Err("Forbidden: invalid Origin authority");
            };
            if !orig_host.eq_ignore_ascii_case(req_host) {
                return Err("Forbidden: Origin host mismatch");
            }
            if let (Some(op), Some(rp)) = (orig_port, req_port) {
                if op != rp {
                    return Err("Forbidden: Origin port mismatch");
                }
            }
        }
    }
    Ok(())
}

fn generate_session_token() -> String {
    let mut seed = Vec::with_capacity(128);
    let seq = TOKEN_COUNTER.fetch_add(1, Ordering::Relaxed);
    seed.extend_from_slice(&seq.to_le_bytes());
    let nanos = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    seed.extend_from_slice(&nanos.to_le_bytes());
    for i in 0..8u64 {
        let mut h = RandomState::new().build_hasher();
        h.write_u64(seq.wrapping_add(i));
        h.write_u128(nanos);
        seed.extend_from_slice(&h.finish().to_le_bytes());
    }
    #[cfg(unix)]
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let mut os_rand = [0u8; 32];
        if f.read_exact(&mut os_rand).is_ok() {
            seed.extend_from_slice(&os_rand);
        }
    }
    let digest = sha256(&seed);
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

fn sha256(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = data.to_vec();
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        let mut w = [0u32; 64];
        for (i, ch) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([ch[0], ch[1], ch[2], ch[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        let vals = [a, b, c, d, e, f, g, hh];
        for (slot, v) in h.iter_mut().zip(vals) {
            *slot = slot.wrapping_add(v);
        }
    }
    let mut out = [0u8; 32];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

/// Kept public for unit/integration tests verifying `renormalize_samples` + web state.
#[allow(dead_code)]
pub fn _touch_reexports() {
    let mut empty: Vec<Cal72Sample> = Vec::new();
    renormalize_samples(&mut empty);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw_http_call(
        addr: &str,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> (u16, String) {
        let hdr = token.map(|t| format!("X-Pandora-Token: {t}\r\n"));
        raw_http_call_hdr(addr, method, path, hdr.as_deref().unwrap_or(""), body)
    }

    fn raw_http_call_seq(
        addr: &str,
        path: &str,
        token: Option<&str>,
        seq: Option<u64>,
        body: &str,
    ) -> (u16, String) {
        let mut hdr = token
            .map(|t| format!("X-Pandora-Token: {t}\r\n"))
            .unwrap_or_default();
        if let Some(n) = seq {
            hdr.push_str(&format!("X-Pandora-Seq: {n}\r\n"));
        }
        raw_http_call_hdr(addr, "POST", path, &hdr, body)
    }

    fn seq_of(shared: &Arc<RwLock<SharedWebSnapshot>>) -> u64 {
        shared.read().unwrap().control_seq
    }

    fn raw_http_call_hdr(
        addr: &str,
        method: &str,
        path: &str,
        extra_headers: &str,
        body: &str,
    ) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).expect("connect to test web server");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set read timeout");
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).expect("write request");
        let mut resp = String::new();
        stream.read_to_string(&mut resp).expect("read response");
        let (hdrs, resp_body) = resp.split_once("\r\n\r\n").expect("HTTP CRLF split");
        let status_line = hdrs.lines().next().unwrap_or("");
        let code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (code, resp_body.to_string())
    }

    #[test]
    fn web_security_salted_sha256_pin_hash_verify_and_clear() {
        let mut sec = WebSecurityConfig::default();
        // Default port 6380, auto-start OFF by default on launch, with factory-default PIN "901" (and "0901" alias)
        assert!(!sec.enabled);
        assert_eq!(sec.bind_addr, "127.0.0.1:6380");
        assert!(sec.has_pin());
        assert!(sec.is_using_default_pin());
        assert!(sec.verify_pin("901"));
        assert!(sec.verify_pin("0901"));
        assert!(!sec.verify_pin("0000"));

        sec.set_pin("4829");
        assert!(sec.has_pin());
        assert!(!sec.is_using_default_pin());
        assert!(!sec.pin_salt_hex.is_empty());
        assert!(!sec.pin_sha256_hex.as_deref().unwrap_or("").contains("4829"));
        assert!(sec.verify_pin("4829"));
        assert!(sec.verify_pin(" 4829 "));
        assert!(!sec.verify_pin("901"));
        assert!(!sec.verify_pin("0901"));
        assert!(!sec.verify_pin("9999"));
        assert!(!sec.verify_pin("48290"));

        sec.clear_pin();
        assert!(!sec.has_pin());
        assert!(sec.verify_pin(""));
        assert!(sec.pin_sha256_hex.is_none());
    }

    #[test]
    fn embedded_web_server_enforces_pin_gate_and_allows_emergency_standby() {
        let (channels, cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        {
            let mut g = shared.write().unwrap();
            g.security.set_pin("7391");
            g.config_export_json = r#"{"bench_presets":[]}"#.to_string();
        }

        let mut srv = spawn_web_server("127.0.0.1:0", shared.clone(), channels.clone())
            .expect("spawn ephemeral web server");
        let addr = srv.bound_addr.clone();

        // 1. Root HTML, Help, and /api/version work without a PIN; telemetry (/api/state, /api/deep, /api/csv/*) requires PIN when configured
        let (c_html, html) = raw_http_call(&addr, "GET", "/", None, "");
        assert_eq!(c_html, 200);
        assert!(html.contains("data-theme=\"dark\""));

        let (c_state_locked, _) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(c_state_locked, 401);

        let (c_deep_locked, _) =
            raw_http_call(&addr, "POST", "/api/deep", None, r#"{"slot_idx":0}"#);
        assert_eq!(c_deep_locked, 401);

        let (c_csv_locked, _) = raw_http_call(&addr, "GET", "/api/csv/0", None, "");
        assert_eq!(c_csv_locked, 401);

        // Illustrated HTML Wiring & Procedure Help and /api/version are readable without PIN unlock
        let (c_help, help_html) = raw_http_call(&addr, "GET", "/help", None, "");
        assert_eq!(c_help, 200);
        assert!(help_html.contains("Pandora HELP") && help_html.contains("Pentahose"));

        let (c_ver, ver_json) = raw_http_call(&addr, "GET", "/api/version", None, "");
        assert_eq!(c_ver, 200);
        assert!(ver_json.contains(APP_VERSION));

        // 2. Mutating command is rejected with 401 before PIN unlock
        let (c_unauth, _) = raw_http_call(&addr, "POST", "/api/cal72/start", None, "{}");
        assert_eq!(c_unauth, 401);

        // 3. Safety invariant: Emergency STBY ALWAYS succeeds without PIN unlock!
        let (c_stby, _) = raw_http_call(&addr, "POST", "/api/emergency-standby", None, "{}");
        assert_eq!(c_stby, 200);
        assert!(channels.emergency_stop.load(Ordering::SeqCst));
        let stby_cmd = cmd_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("engine received EmergencyStandby");
        assert!(matches!(stby_cmd, EngineCommand::EmergencyStandby));

        // 4. Wrong PIN rejected, right PIN returns session token
        let (c_bad_pin, _) = raw_http_call(&addr, "POST", "/api/auth", None, r#"{"pin":"0000"}"#);
        assert_eq!(c_bad_pin, 401);

        let (c_ok_pin, auth_body) =
            raw_http_call(&addr, "POST", "/api/auth", None, r#"{"pin":"7391"}"#);
        assert_eq!(c_ok_pin, 200);
        let auth_val: serde_json::Value =
            serde_json::from_str(&auth_body).expect("parse auth JSON");
        let tok = auth_val["token"]
            .as_str()
            .expect("session token")
            .to_string();
        assert!(!tok.is_empty());

        // 5. Authenticated /api/state, /api/csv/0, mutating command + config export succeed with valid X-Pandora-Token
        let (c_state, st_json) = raw_http_call(&addr, "GET", "/api/state", Some(&tok), "");
        assert_eq!(c_state, 200);
        assert!(st_json.contains(r#""app_flavor":"study3458a""#));
        assert!(st_json.contains(r#""pin_required":true"#));
        assert!(st_json.contains(r#""authenticated":true"#));

        let (c_csv, _) = raw_http_call(&addr, "GET", "/api/csv/0", Some(&tok), "");
        assert_eq!(c_csv, 200);

        let (c_start, _) = raw_http_call_seq(
            &addr,
            "/api/cal72/start",
            Some(&tok),
            Some(seq_of(&shared)),
            "{}",
        );
        assert_eq!(c_start, 200);
        let cmd = cmd_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("engine received StartCal72Monitor");
        assert!(matches!(cmd, EngineCommand::StartCal72Monitor { .. }));

        let (c_reset, _) = raw_http_call_seq(
            &addr,
            "/api/session/reset",
            Some(&tok),
            Some(seq_of(&shared)),
            r#"{"start_immediately":true}"#,
        );
        assert_eq!(c_reset, 200);
        let reset_cmd = cmd_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("engine received ArchiveAndResetAllCal72");
        assert!(matches!(
            reset_cmd,
            EngineCommand::ArchiveAndResetAllCal72 {
                start_immediately: true,
                ..
            }
        ));

        let (c_exp, exp_body) = raw_http_call(&addr, "GET", "/api/config/export", Some(&tok), "");
        assert_eq!(c_exp, 200);
        assert!(exp_body.contains("bench_presets"));

        // 6. Gate resolution rejects missing/stale gate_id with 409 Conflict, and accepts exact gate_id!
        let (c_no_gate, _) = raw_http_call(
            &addr,
            "POST",
            "/api/gate/resolve",
            Some(&tok),
            r#"{"gate_id":1,"decision":"proceed"}"#,
        );
        assert_eq!(c_no_gate, 409);

        shared.write().unwrap().pending_gate = Some((
            42,
            pandora_core::OperatorGate::ConfirmCalStore {
                shift_report: "DC10V +0.4 ppm".into(),
            },
        ));
        let (c_stale_gate, _) = raw_http_call(
            &addr,
            "POST",
            "/api/gate/resolve",
            Some(&tok),
            r#"{"gate_id":41,"decision":"proceed"}"#,
        );
        assert_eq!(c_stale_gate, 409);
        let (c_ok_gate, _) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            Some(&tok),
            Some(seq_of(&shared)),
            r#"{"gate_id":42,"decision":"proceed"}"#,
        );
        assert_eq!(c_ok_gate, 200);
        let gate_cmd = cmd_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("engine received ResolveGate");
        assert!(matches!(
            gate_cmd,
            EngineCommand::ResolveGate {
                gate_id: 42,
                decision: pandora_core::GateDecision::Proceed,
            }
        ));

        srv.stop();
    }

    type CmdRecv = Box<dyn Fn(u64) -> Option<EngineCommand>>;

    fn spawn_unlocked_test_server() -> (WebServerHandle, Arc<RwLock<SharedWebSnapshot>>, CmdRecv) {
        let (channels, cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        shared.write().unwrap().security.clear_pin();
        let srv = spawn_web_server("127.0.0.1:0", shared.clone(), channels)
            .expect("spawn ephemeral web server");
        let recv = move |ms: u64| cmd_rx.recv_timeout(Duration::from_millis(ms)).ok();
        (srv, shared, Box::new(recv))
    }

    #[test]
    fn control_seq_is_published_and_fresh_request_is_accepted_and_advances() {
        let (mut srv, shared, recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        let (_, st) = raw_http_call(&addr, "GET", "/api/state", None, "");
        let st: serde_json::Value = serde_json::from_str(&st).unwrap();
        let seq = st["control_seq"]
            .as_u64()
            .expect("state publishes control_seq");
        assert_eq!(seq, seq_of(&shared));

        let (code, body) = raw_http_call_seq(&addr, "/api/cal72/start", None, Some(seq), "{}");
        assert_eq!(code, 200, "{body}");
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(body["control_seq"].as_u64(), Some(seq + 1));
        assert_eq!(seq_of(&shared), seq + 1);
        assert!(matches!(
            recv(1000).unwrap(),
            EngineCommand::StartCal72Monitor { .. }
        ));
        srv.stop();
    }

    #[test]
    fn stale_control_seq_is_rejected_with_reload_message_and_sends_nothing() {
        let (mut srv, shared, recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        let old = seq_of(&shared);
        // Another tab acts, so `old` is now stale.
        let (c, _) = raw_http_call_seq(&addr, "/api/cal72/poll-now", None, Some(old), "{}");
        assert_eq!(c, 200);
        let _ = recv(1000).unwrap();

        for path in [
            "/api/cal72/start",
            "/api/cal72/poll-now",
            "/api/bench/connect",
            "/api/bench/disconnect",
            "/api/session/reset",
        ] {
            let (code, body) = raw_http_call_seq(&addr, path, None, Some(old), "{}");
            assert_eq!(code, 409, "{path}: {body}");
            assert!(body.contains("This tab is out of date"), "{path}: {body}");
            assert!(body.contains("stale_control_seq"), "{path}: {body}");
        }
        assert!(recv(200).is_none());
        assert_eq!(
            seq_of(&shared),
            old + 1,
            "rejections must not advance the sequence"
        );

        // A request without any sequence is refused too, as is one from the future.
        let (code, body) = raw_http_call_seq(&addr, "/api/cal72/start", None, None, "{}");
        assert_eq!(code, 409);
        assert!(body.contains("missing_control_seq"));
        let (code, _) = raw_http_call_seq(&addr, "/api/cal72/start", None, Some(old + 50), "{}");
        assert_eq!(code, 409);
        assert!(recv(200).is_none());
        srv.stop();
    }

    #[test]
    fn replayed_start_is_rejected() {
        let (mut srv, shared, recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        let seq = seq_of(&shared);
        let (first, _) = raw_http_call_seq(&addr, "/api/cal72/start", None, Some(seq), "{}");
        assert_eq!(first, 200);
        assert!(matches!(
            recv(1000).unwrap(),
            EngineCommand::StartCal72Monitor { .. }
        ));
        // The identical request, byte for byte, a second time.
        let (replay, body) = raw_http_call_seq(&addr, "/api/cal72/start", None, Some(seq), "{}");
        assert_eq!(replay, 409, "{body}");
        assert!(recv(200).is_none());
        srv.stop();
    }

    #[test]
    fn stop_and_emergency_stop_are_accepted_whatever_the_sequence() {
        let (mut srv, shared, recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        let start = seq_of(&shared);

        for seq in [None, Some(0), Some(start + 99)] {
            let (code, body) = raw_http_call_seq(&addr, "/api/cal72/stop", None, seq, "{}");
            assert_eq!(code, 200, "{seq:?}: {body}");
            assert!(matches!(
                recv(1000).unwrap(),
                EngineCommand::StopCal72Monitor
            ));
        }
        let (code, _) = raw_http_call_seq(&addr, "/api/emergency-standby", None, Some(0), "{}");
        assert_eq!(code, 200);
        assert!(matches!(
            recv(1000).unwrap(),
            EngineCommand::EmergencyStandby
        ));
        assert!(
            seq_of(&shared) > start,
            "accepted stops advance the sequence"
        );

        // Aborting a pending gate is a safety action and is also always accepted.
        shared.write().unwrap().pending_gate = Some((
            9,
            pandora_core::OperatorGate::ConfirmCalStore {
                shift_report: "DC10V +0.4 ppm".into(),
            },
        ));
        let (code, body) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            None,
            Some(0),
            r#"{"gate_id":9,"decision":"abort"}"#,
        );
        assert_eq!(code, 200, "{body}");
        srv.stop();
    }

    #[test]
    fn stale_seq_cannot_resolve_a_gate_with_a_non_abort_decision() {
        let (mut srv, shared, recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        shared.write().unwrap().pending_gate = Some((
            9,
            pandora_core::OperatorGate::ConfirmCalStore {
                shift_report: "DC10V +0.4 ppm".into(),
            },
        ));
        let (code, body) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            None,
            Some(seq_of(&shared) + 5),
            r#"{"gate_id":9,"decision":"proceed"}"#,
        );
        assert_eq!(code, 409, "{body}");
        assert!(body.contains("This tab is out of date"));
        assert!(shared.read().unwrap().pending_gate.is_some());
        assert!(recv(200).is_none());
        srv.stop();
    }

    #[test]
    fn pandora_token_header_is_primary_and_legacy_cal5700_header_still_works() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        shared.write().unwrap().security.set_pin("7391");
        shared.write().unwrap().config_export_json = r#"{"bench_presets":[]}"#.to_string();
        let mut srv = spawn_web_server("127.0.0.1:0", shared.clone(), channels)
            .expect("spawn ephemeral web server");
        let addr = srv.bound_addr.clone();
        let (_, auth) = raw_http_call(&addr, "POST", "/api/auth", None, r#"{"pin":"7391"}"#);
        let auth: serde_json::Value = serde_json::from_str(&auth).unwrap();
        let tok = auth["token"].as_str().unwrap().to_string();

        let (c, _) = raw_http_call_hdr(
            &addr,
            "GET",
            "/api/config/export",
            &format!("X-Pandora-Token: {tok}\r\n"),
            "",
        );
        assert_eq!(c, 200);
        let (c, _) = raw_http_call_hdr(
            &addr,
            "GET",
            "/api/config/export",
            &format!("X-Cal5700-Token: {tok}\r\n"),
            "",
        );
        assert_eq!(c, 200, "legacy alias must keep working");
        let (c, _) = raw_http_call_hdr(&addr, "GET", "/api/config/export", "", "");
        assert_eq!(c, 401);
        srv.stop();
    }

    #[test]
    fn non_loopback_bind_refused_with_default_or_unset_pin() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));

        // Default PIN (901) must refuse non-loopback bind
        let err = spawn_web_server("0.0.0.0:6380", shared.clone(), channels.clone())
            .err()
            .expect("should refuse 0.0.0.0 with default PIN");
        assert!(err.contains("Refusing non-loopback bind"));

        // Unset PIN must also refuse non-loopback bind
        shared.write().unwrap().security.clear_pin();
        let err2 = spawn_web_server("0.0.0.0:6380", shared, channels)
            .err()
            .expect("should refuse 0.0.0.0 with unset PIN");
        assert!(err2.contains("Refusing non-loopback bind"));
    }

    #[test]
    fn dns_rebinding_host_and_origin_rejected_with_403() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        shared.write().unwrap().security.set_pin("7391");

        let mut srv = spawn_web_server("127.0.0.1:0", shared, channels).expect("spawn web server");
        let addr = srv.bound_addr.clone();

        let mut stream = TcpStream::connect(&addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let bad_host_req =
            "GET /api/state HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n";
        stream.write_all(bad_host_req.as_bytes()).unwrap();
        let mut resp = String::new();
        stream.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 403 Forbidden"));

        let mut stream2 = TcpStream::connect(&addr).unwrap();
        stream2
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let bad_origin_req = format!(
            "POST /api/auth HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://evil.example\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        );
        stream2.write_all(bad_origin_req.as_bytes()).unwrap();
        let mut resp2 = String::new();
        stream2.read_to_string(&mut resp2).unwrap();
        assert!(resp2.starts_with("HTTP/1.1 403 Forbidden"));

        // Emergency standby / reset-all must also reject cross-origin POSTs while staying PIN-free for same-origin
        for path in ["/api/emergency-standby", "/api/reset-all"] {
            let mut stream3 = TcpStream::connect(&addr).unwrap();
            stream3
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let bad_stby = format!(
                "POST {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://evil.example\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            stream3.write_all(bad_stby.as_bytes()).unwrap();
            let mut resp3 = String::new();
            stream3.read_to_string(&mut resp3).unwrap();
            assert!(
                resp3.starts_with("HTTP/1.1 403 Forbidden"),
                "expected 403 for cross-origin {path}, got: {resp3}"
            );
        }

        srv.stop();
    }

    #[test]
    fn config_export_redacts_pin_hash_and_salt() {
        let raw = r#"{
            "bench_presets": [],
            "last_session": {
                "web_security": {
                    "enabled": true,
                    "bind_addr": "127.0.0.1:6380",
                    "pin_salt_hex": "deadbeef",
                    "pin_sha256_hex": "cafebabe"
                }
            }
        }"#;
        let redacted = redact_config_export_json(raw);
        assert!(!redacted.contains("pin_sha256_hex"));
        assert!(!redacted.contains("pin_salt_hex"));
        assert!(!redacted.contains("deadbeef"));
        assert!(!redacted.contains("cafebabe"));
        assert!(redacted.contains("bind_addr"));
    }

    #[test]
    fn sha256_matches_nist_vector() {
        let digest = sha256(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(
            hex,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn post_mcp_http_enforces_pin_on_mutating_tools_and_allows_readonly_and_standby() {
        let (channels, cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Cal57xx,
            true,
        )));
        shared.write().unwrap().security.set_pin("7391");

        let mut srv = spawn_web_server("127.0.0.1:0", shared, channels).expect("spawn web server");
        let url = format!("http://{}/mcp", srv.bound_addr);

        let post_mcp = |pin: Option<&str>, body: serde_json::Value| -> serde_json::Value {
            let mut req = ureq::post(&url).set("Content-Type", "application/json");
            if let Some(p) = pin {
                req = req.set("X-Pandora-Pin", p);
            }
            let text = req
                .send_string(&body.to_string())
                .unwrap()
                .into_string()
                .unwrap();
            serde_json::from_str(&text).unwrap()
        };

        // 1. `initialize` and `pandora_get_status` succeed WITHOUT PIN!
        let init_resp = post_mcp(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
        );
        assert_eq!(
            init_resp["result"]["serverInfo"]["name"],
            serde_json::json!("Pandora-57xx")
        );

        let st_resp = post_mcp(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": { "name": "pandora_get_status", "arguments": {} }
            }),
        );
        assert_eq!(st_resp["result"]["isError"], serde_json::json!(false));

        // 2. Mutating tool `pandora_configure_endpoint` WITHOUT PIN returns JSON-RPC error -32001!
        let locked_resp = post_mcp(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "pandora_configure_endpoint",
                    "arguments": { "role": "calibrator", "backend": "simulated", "profile": "fluke5730a", "pad": 4 }
                }
            }),
        );
        assert_eq!(locked_resp["error"]["code"], serde_json::json!(-32001));

        // 3. Mutating tool WITH `X-Pandora-Pin: 7391` succeeds!
        let unlocked_resp = post_mcp(
            Some("7391"),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {
                    "name": "pandora_configure_endpoint",
                    "arguments": { "role": "calibrator", "backend": "simulated", "profile": "fluke5730a", "pad": 4 }
                }
            }),
        );
        assert_eq!(unlocked_resp["result"]["isError"], serde_json::json!(false));

        // 4. `pandora_emergency_standby` ALWAYS succeeds even without PIN!
        let stby_resp = post_mcp(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "pandora_emergency_standby", "arguments": {} }
            }),
        );
        assert_eq!(stby_resp["result"]["isError"], serde_json::json!(false));
        let received_cmd = cmd_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("emergency standby sent");
        assert!(matches!(received_cmd, EngineCommand::EmergencyStandby));

        srv.stop();
    }

    #[test]
    fn shared_web_snapshot_retains_uncapped_bus_and_activity_logs() {
        let mut snapshot = SharedWebSnapshot::new(AppFlavor::Cal57xx, true);
        let total = 2_500usize;
        for i in 0..total {
            snapshot.apply_engine_event(&EngineEvent::Bus(BusEvent {
                seq: i as u64,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "FL5720A".to_string(),
                direction: pandora_transport::BusDirection::Tx,
                payload: format!("*IDN? {i}"),
                eoi: true,
                stb: None,
                elapsed_us: 10,
            }));
            snapshot.apply_engine_event(&EngineEvent::Log {
                timestamp: Utc::now(),
                level: LogLevel::Info,
                message: format!("Log msg {i}"),
            });
        }
        assert_eq!(snapshot.bus_events.len(), total);
        assert_eq!(snapshot.activity_log.len(), total);
        assert_eq!(snapshot.activity_log_seq, total as u64);
        assert_eq!(snapshot.bus_events.back().unwrap().seq, 0);
        assert_eq!(snapshot.activity_log.back().unwrap().2, "Log msg 0");
    }

    #[test]
    fn api_state_incremental_log_seq_avoids_resending_full_history() {
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Cal57xx,
            true,
        )));
        {
            let mut g = shared.write().unwrap();
            g.security.clear_pin();
            for i in 0..500 {
                g.apply_engine_event(&EngineEvent::Log {
                    timestamp: Utc::now(),
                    level: LogLevel::Info,
                    message: format!("Entry #{i}"),
                });
            }
        }
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut srv = spawn_web_server("127.0.0.1:0", Arc::clone(&shared), channels).unwrap();
        let addr = srv.bound_addr.clone();

        // 1. Initial GET /api/state returns full 500-item history
        let (code1, body1) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(code1, 200);
        let v1: serde_json::Value = serde_json::from_str(&body1).unwrap();
        assert_eq!(v1["activity_log_delta"], false);
        assert_eq!(v1["activity_log_seq"], 500);
        assert_eq!(v1["activity_log"].as_array().unwrap().len(), 500);

        // 2. Caught-up poll GET /api/state?log_seq=500 returns 0 items (delta=true)
        let (code2, body2) = raw_http_call(&addr, "GET", "/api/state?log_seq=500", None, "");
        assert_eq!(code2, 200);
        let v2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["activity_log_delta"], true);
        assert_eq!(v2["activity_log_seq"], 500);
        assert_eq!(v2["activity_log"].as_array().unwrap().len(), 0);

        // 3. Two new log entries arrive -> GET /api/state?log_seq=500 returns only those 2 newest entries
        {
            let mut g = shared.write().unwrap();
            for i in 500..502 {
                g.apply_engine_event(&EngineEvent::Log {
                    timestamp: Utc::now(),
                    level: LogLevel::Warn,
                    message: format!("Entry #{i}"),
                });
            }
        }
        let (code3, body3) = raw_http_call(&addr, "GET", "/api/state?log_seq=500", None, "");
        assert_eq!(code3, 200);
        let v3: serde_json::Value = serde_json::from_str(&body3).unwrap();
        assert_eq!(v3["activity_log_delta"], true);
        assert_eq!(v3["activity_log_seq"], 502);
        let delta_arr = v3["activity_log"].as_array().unwrap();
        assert_eq!(delta_arr.len(), 2);
        assert_eq!(delta_arr[0][2], "Entry #501");
        assert_eq!(delta_arr[1][2], "Entry #500");

        srv.stop();
    }

    #[test]
    fn header_pin_failures_share_lockout_with_api_auth() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        shared.write().unwrap().security.set_pin("7391");

        let mut srv = spawn_web_server("127.0.0.1:0", shared, channels).expect("spawn web server");
        let addr = srv.bound_addr.clone();

        let call_with_pin_header = |pin: &str| -> u16 {
            let mut stream = TcpStream::connect(&addr).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let req = format!(
                "GET /api/state HTTP/1.1\r\nHost: {addr}\r\nX-Pandora-Pin: {pin}\r\nConnection: close\r\n\r\n"
            );
            stream.write_all(req.as_bytes()).unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).unwrap();
            resp.lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|s| s.parse::<u16>().ok())
                .unwrap_or(0)
        };

        // 5 failed guesses via X-Pandora-Pin header must trigger lockout
        for attempt in 0..5 {
            assert_eq!(
                call_with_pin_header("0000"),
                401,
                "header attempt {attempt} should fail with 401"
            );
        }

        // 6th attempt — even with the CORRECT PIN — must be locked out with 429 on BOTH header and /api/auth
        assert_eq!(call_with_pin_header("7391"), 429);
        let (c_auth, _) = raw_http_call(&addr, "POST", "/api/auth", None, r#"{"pin":"7391"}"#);
        assert_eq!(c_auth, 429);

        srv.stop();
    }

    #[test]
    fn api_state_incremental_slot_samples_avoids_resending_full_history() {
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));
        let mk_sample = |i: usize| Cal72Sample {
            timestamp_utc: Utc::now(),
            elapsed_hours: i as f64,
            slot_id: "slot_1".into(),
            meter_id: "HP3458A".into(),
            event_kind: "PASSIVE".into(),
            temp_c: 35.0,
            temp_imputed: false,
            cal72: 0.9977 + (i as f64) * 1e-7,
            cal72_ppm: (i as f64) * 0.1,
            cal73: None,
            cal_40k_ohm: None,
            cal_7v_ref: None,
            calnum: None,
            dcv_mean_v: None,
            rms_noise_ppm: None,
            allan_dev_ppm: None,
            nplc1_vs_100_ppm: None,
            err_codes: String::new(),
            extra_constants: Default::default(),
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            calstr: String::new(),
            annotation: None,
        };
        let mut initial_samples: Vec<Cal72Sample> = (0..10).map(mk_sample).collect();
        {
            let mut g = shared.write().unwrap();
            g.security.clear_pin();
            let slot_id = g.cal72_slots[0].slot_id.clone();
            let analysis = analyze_slot_with_limit(&slot_id, &initial_samples, 0.5);
            g.apply_engine_event(&EngineEvent::Cal72SlotUpdated {
                slot_id,
                csv_path: PathBuf::from("slot_1.csv"),
                samples: initial_samples.clone(),
                analysis,
            });
        }

        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let mut srv = spawn_web_server("127.0.0.1:0", Arc::clone(&shared), channels).unwrap();
        let addr = srv.bound_addr.clone();

        // 1. Initial poll without slot_counts returns all 10 samples (samples_delta=false)
        let (c1, b1) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(c1, 200);
        let v1: serde_json::Value = serde_json::from_str(&b1).unwrap();
        let s0 = &v1["cal72_slots"][0];
        assert_eq!(s0["samples_delta"], false);
        assert_eq!(s0["samples"].as_array().unwrap().len(), 10);
        assert_eq!(s0["samples_total"], 10);
        let ep0 = s0["samples_epoch"].as_u64().unwrap();

        // 2. Caught-up poll with matching slot_counts & slot_epochs returns 0 samples (samples_delta=true)
        let q2 = format!("/api/state?slot_counts=10&slot_epochs={ep0}");
        let (c2, b2) = raw_http_call(&addr, "GET", &q2, None, "");
        assert_eq!(c2, 200);
        let v2: serde_json::Value = serde_json::from_str(&b2).unwrap();
        assert_eq!(v2["cal72_slots"][0]["samples_delta"], true);
        assert_eq!(v2["cal72_slots"][0]["samples"].as_array().unwrap().len(), 0);
        assert_eq!(v2["cal72_slots"][0]["samples_total"], 10);

        // 3. Appending 2 new samples returns ONLY those 2 new samples (samples_delta=true)
        initial_samples.push(mk_sample(10));
        initial_samples.push(mk_sample(11));
        {
            let mut g = shared.write().unwrap();
            let slot_id = g.cal72_slots[0].slot_id.clone();
            let analysis = analyze_slot_with_limit(&slot_id, &initial_samples, 0.5);
            g.apply_engine_event(&EngineEvent::Cal72SlotUpdated {
                slot_id,
                csv_path: PathBuf::from("slot_1.csv"),
                samples: initial_samples.clone(),
                analysis,
            });
        }
        let (c3, b3) = raw_http_call(&addr, "GET", &q2, None, "");
        assert_eq!(c3, 200);
        let v3: serde_json::Value = serde_json::from_str(&b3).unwrap();
        assert_eq!(v3["cal72_slots"][0]["samples_delta"], true);
        assert_eq!(v3["cal72_slots"][0]["samples"].as_array().unwrap().len(), 2);
        assert_eq!(v3["cal72_slots"][0]["samples_total"], 12);
        assert_eq!(v3["cal72_slots"][0]["samples_epoch"], ep0);

        // 4. Editing an annotation in-place bumps samples_epoch -> next poll resends full history (samples_delta=false)
        initial_samples[0].annotation = Some("Adjusted trim".into());
        {
            let mut g = shared.write().unwrap();
            let slot_id = g.cal72_slots[0].slot_id.clone();
            let analysis = analyze_slot_with_limit(&slot_id, &initial_samples, 0.5);
            g.apply_engine_event(&EngineEvent::Cal72SlotUpdated {
                slot_id,
                csv_path: PathBuf::from("slot_1.csv"),
                samples: initial_samples.clone(),
                analysis,
            });
        }
        let (c4, b4) = raw_http_call(&addr, "GET", &q2, None, "");
        assert_eq!(c4, 200);
        let v4: serde_json::Value = serde_json::from_str(&b4).unwrap();
        assert_eq!(v4["cal72_slots"][0]["samples_delta"], false);
        assert_eq!(
            v4["cal72_slots"][0]["samples"].as_array().unwrap().len(),
            12
        );
        assert_ne!(v4["cal72_slots"][0]["samples_epoch"].as_u64().unwrap(), ep0);

        srv.stop();
    }

    #[test]
    fn unspecified_bind_rejects_arbitrary_hostname_dns_rebinding() {
        let bound: SocketAddr = "0.0.0.0:8570".parse().unwrap();
        assert!(
            validate_host_and_origin(Some(bound), "evil.example:8570", "GET", "/", None).is_err()
        );
        assert!(validate_host_and_origin(Some(bound), "192.0.2.10:8570", "GET", "/", None).is_ok());
        assert!(validate_host_and_origin(Some(bound), "localhost:8570", "GET", "/", None).is_ok());
    }
}
