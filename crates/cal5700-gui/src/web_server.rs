//! Lightweight, zero-async-bloat embedded HTTP/1.1 + JSON web server (`std::net::TcpListener`).
//! Designed to run cleanly on low-end hardware (Raspberry Pi Zero 2W / Pi 3 / Pi 4 / Linux SBCs)
//! in `--headless --web` mode (`< 15 MB` RAM) as well as alongside the desktop GUI on Windows/Linux.
//!
//! Security model:
//! - Read-only telemetry (`/api/state`), Deep Analyzer slicing (`/api/deep`), CSV downloads, and
//!   physical `EMERGENCY STANDBY` (`/api/emergency-standby`) are always accessible.
//! - Mutating operations (starting/stopping polls, importing files, bench connect/disconnect,
//!   resolving gates, importing/exporting config) require `X-Cal5700-Token` whenever a Control PIN
//!   is configured in `WebSecurityConfig`.

use crate::presets::UserProfilesStore;
use crate::updater::{
    fetch_latest_release, platform_label, UpdateCheckReport, APP_GIT_HASH, APP_VERSION,
};
use crate::AppFlavor;
use cal5700_core::{
    analyze_slot_deep, analyze_slot_with_limit, ingest_external_log_str_with_format,
    renormalize_samples, write_all_samples_csv, AnalysisWindowMode, AnalysisWindowSpec,
    CableHarnessMode, Cal72MonitorConfig, Cal72Sample, Cal72SlotAnalysis, CalibrationPhase,
    EngineChannels, EngineCommand, EngineEvent, ExternalLogFormat, GateDecision, LogLevel,
    OperatorGate, RangePointResult, RunConfiguration, WebSecurityConfig, DEFAULT_WEB_PORT,
};
use cal5700_instruments::{CalibratorLiveState, Meter3458ALiveState};
use cal5700_transport::BusEvent;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, RwLock,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const WEB_UI_HTML: &str = include_str!("web_ui.html");
pub const WIRING_HELP_HTML: &str = include_str!("wiring_help.html");
const MAX_HTTP_BODY_BYTES: usize = 16 * 1024 * 1024; // 16 MB max CSV upload

#[derive(Debug, Clone, Serialize)]
pub struct WebSlotView {
    pub slot_id: String,
    pub label: String,
    pub enabled: bool,
    pub samples: Vec<Cal72Sample>,
    pub analysis: Cal72SlotAnalysis,
}

/// Thread-safe live state mirror shared between the Engine/Desktop loop and the Web Server.
#[derive(Debug, Clone)]
pub struct SharedWebSnapshot {
    pub app_flavor: AppFlavor,
    pub security: WebSecurityConfig,
    pub run_config: RunConfiguration,
    pub calibrator_state: Option<CalibratorLiveState>,
    pub meter_state: Option<Meter3458ALiveState>,
    pub phase_status: (Option<CalibrationPhase>, String, f32, bool),
    pub settling_countdown: Option<(String, f64, f64)>,
    pub pending_gate: Option<OperatorGate>,
    pub completed_results: Vec<RangePointResult>,
    pub activity_log: VecDeque<(DateTime<Utc>, LogLevel, String)>,
    pub bus_events: VecDeque<BusEvent>,
    pub cal72_config: Cal72MonitorConfig,
    pub cal72_active: bool,
    pub cal72_polling_now: bool,
    pub cal72_status_text: String,
    pub cal72_last_cycle_utc: Option<DateTime<Utc>>,
    pub cal72_next_due_utc: Option<DateTime<Utc>>,
    pub cal72_slots: Vec<WebSlotView>,
    pub config_export_json: String,
    pub cached_update_check: Option<(Instant, Result<UpdateCheckReport, String>)>,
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
                analysis: analyze_slot_with_limit(&s.slot_id, &[], lim),
            })
            .collect();
        let security = WebSecurityConfig {
            bind_addr: app_flavor.default_web_bind().to_string(),
            ..Default::default()
        };
        Self {
            app_flavor,
            security,
            run_config: RunConfiguration::default(),
            calibrator_state: None,
            meter_state: None,
            phase_status: (None, "Ready".into(), 0.0, false),
            settling_countdown: None,
            pending_gate: None,
            completed_results: Vec::new(),
            activity_log: VecDeque::new(),
            bus_events: VecDeque::new(),
            cal72_config,
            cal72_active: false,
            cal72_polling_now: false,
            cal72_status_text: "Idle".into(),
            cal72_last_cycle_utc: None,
            cal72_next_due_utc: None,
            cal72_slots,
            config_export_json: "{}".into(),
            cached_update_check: None,
        }
    }

    pub fn apply_engine_event(&mut self, ev: &EngineEvent) {
        match ev {
            EngineEvent::Bus(b) => {
                if self.bus_events.len() >= 120 {
                    self.bus_events.pop_back();
                }
                self.bus_events.push_front(b.clone());
            }
            EngineEvent::Log {
                timestamp,
                level,
                message,
            } => {
                if self.activity_log.len() >= 120 {
                    self.activity_log.pop_back();
                }
                self.activity_log
                    .push_front((*timestamp, *level, message.clone()));
            }
            EngineEvent::CalibratorState(s) => self.calibrator_state = Some(s.clone()),
            EngineEvent::MeterState(s) => self.meter_state = Some(s.clone()),
            EngineEvent::BenchDisconnected => {
                self.calibrator_state = None;
                self.meter_state = None;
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
            EngineEvent::GatePending(g) => self.pending_gate = Some(g.clone()),
            EngineEvent::PointCompleted(r) => {
                self.pending_gate = None;
                if self.completed_results.len() >= 250 {
                    self.completed_results.remove(0);
                }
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
                    self.cal72_config = cfg.clone();
                    self.cal72_slots = cfg
                        .slots
                        .iter()
                        .map(|s| WebSlotView {
                            slot_id: s.slot_id.clone(),
                            label: s.label.clone(),
                            enabled: s.enabled,
                            samples: Vec::new(),
                            analysis: analyze_slot_with_limit(&s.slot_id, &[], lim),
                        })
                        .collect();
                }
                for (sid, _, samples, analysis) in slot_data {
                    if let Some(slot) = self.cal72_slots.iter_mut().find(|x| &x.slot_id == sid) {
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
            _ => {}
        }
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
    let listener = TcpListener::bind(bind_addr)
        .map_err(|e| format!("Failed to bind web interface on {bind_addr}: {e}"))?;
    let actual_addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| bind_addr.to_string());
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("set_nonblocking failed: {e}"))?;

    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_clone = stop_flag.clone();

    let jh = thread::Builder::new()
        .name("cal5700-web-srv".into())
        .spawn(move || {
            while !stop_clone.load(Ordering::SeqCst) {
                match listener.accept() {
                    Ok((stream, _peer)) => {
                        if stop_clone.load(Ordering::SeqCst) {
                            break;
                        }
                        let st = shared.clone();
                        let ch = channels.clone();
                        // Handle each short HTTP request on a lightweight scoped worker
                        thread::spawn(move || {
                            let _ = handle_http_connection(stream, &st, &ch);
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
    let channels = cal5700_core::spawn_engine();
    let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(flavor, start_in_sim)));

    {
        let mut guard = shared.write().unwrap_or_else(|e| e.into_inner());
        if let Ok(js) = serde_json::to_string_pretty(&store) {
            guard.config_export_json = js;
        }
        if let Some(ref snap) = store.last_session {
            guard.security = snap.web_security.clone();
            guard.run_config.calibrator_endpoint = snap.calibrator.to_endpoint();
            guard.run_config.meter_endpoint = snap.meter.to_endpoint();
            guard.run_config.meter_has_opt002 = snap.meter_has_opt002;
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
    pending_gate: &'a Option<OperatorGate>,
    cable_harness: CableHarnessMode,
    completed_results: &'a [RangePointResult],
    activity_log: Vec<(String, String, String)>,
    cal72_active: bool,
    cal72_polling_now: bool,
    cal72_status_text: &'a str,
    cal72_next_due_secs: Option<i64>,
    cal72_interval_minutes: u32,
    cal72_slots: &'a [WebSlotView],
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
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));

    let mut buf = Vec::with_capacity(8192);
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
            break pos;
        }
        if buf.len() > 65_536 {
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
    for hdr in lines {
        if let Some((k, v)) = hdr.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            if kl == "content-length" {
                content_len = v.trim().parse::<usize>().unwrap_or(0);
            } else if kl == "x-cal5700-token" {
                client_token = v.trim().to_string();
            }
        }
    }

    if content_len > MAX_HTTP_BODY_BYTES {
        return write_json(&mut stream, 413, r#"{"error":"Payload too large"}"#);
    }

    let body_start = header_end + 4;
    while buf.len() < body_start + content_len {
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

    // Check authentication state
    let (pin_required, is_authed) = {
        let g = shared.read().unwrap_or_else(|e| e.into_inner());
        if !g.security.has_pin() {
            (false, true)
        } else {
            let expected_tok = g.security.session_token();
            (
                true,
                !client_token.is_empty() && client_token == expected_tok,
            )
        }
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
            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            let next_secs = g
                .cal72_next_due_utc
                .map(|d| (d - Utc::now()).num_seconds().max(0));
            let log_items: Vec<(String, String, String)> = g
                .activity_log
                .iter()
                .take(50)
                .map(|(ts, lvl, msg)| {
                    (
                        ts.format("%H:%M:%S").to_string(),
                        format!("{lvl:?}"),
                        msg.clone(),
                    )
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
                pending_gate: &g.pending_gate,
                cable_harness: g.run_config.cable_harness,
                completed_results: &g.completed_results,
                activity_log: log_items,
                cal72_active: g.cal72_active,
                cal72_polling_now: g.cal72_polling_now,
                cal72_status_text: &g.cal72_status_text,
                cal72_next_due_secs: next_secs,
                cal72_interval_minutes: g.cal72_config.interval_minutes,
                cal72_slots: &g.cal72_slots,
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
            let deep = analyze_slot_deep(&slot.slot_id, &slot.samples, &spec);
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
            let tmp_csv = std::env::temp_dir().join(format!("cal5700_dl_{slot_id}.csv"));
            let _ = write_all_samples_csv(&tmp_csv, &samples);
            let bytes = std::fs::read(&tmp_csv).unwrap_or_default();
            let _ = std::fs::remove_file(&tmp_csv);
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/csv; charset=utf-8\r\nContent-Disposition: attachment; filename=\"{slot_id}_cal72.csv\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            );
            stream.write_all(hdr.as_bytes())?;
            stream.write_all(&bytes)?;
            stream.flush()
        }
        ("POST", "/api/auth") => {
            let Ok(req) = serde_json::from_slice::<AuthPinReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"ok":false,"error":"Invalid JSON"}"#);
            };
            let ok_tok = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                g.security
                    .verify_pin(&req.pin)
                    .then(|| g.security.session_token())
            };
            if let Some(tok) = ok_tok {
                write_json(
                    &mut stream,
                    200,
                    &format!(r#"{{"ok":true,"token":"{tok}"}}"#),
                )
            } else {
                // Brief constant back-off against PIN brute-force
                thread::sleep(Duration::from_millis(350));
                write_json(&mut stream, 401, r#"{"ok":false,"error":"Incorrect PIN"}"#)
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
        // Physical safety: Emergency Standby is ALWAYS allowed even without PIN unlock!
        ("POST", "/api/emergency-standby") => {
            channels.trigger_emergency_standby();
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        // All remaining mutating endpoints require PIN unlock when a PIN is configured:
        _ if !is_authed => write_json(
            &mut stream,
            401,
            r#"{"error":"Control locked — enter your configured PIN to unlock"}"#,
        ),
        ("POST", "/api/cal72/start") => {
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            let _ = channels.cmd_tx.send(EngineCommand::StartCal72Monitor {
                config: cfg,
                capture_immediately: true,
            });
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("POST", "/api/cal72/stop") => {
            let _ = channels.cmd_tx.send(EngineCommand::StopCal72Monitor);
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("POST", "/api/cal72/poll-now") => {
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            let _ = channels
                .cmd_tx
                .send(EngineCommand::TriggerCal72PollNow { config: cfg });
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
            let staging_path = std::env::temp_dir().join(format!(
                "cal5700_web_upload_{}_{}.log",
                slot_cfg.slot_id,
                Utc::now().timestamp_millis()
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
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            let _ = channels
                .cmd_tx
                .send(EngineCommand::ConnectAndPoll { config: cfg });
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("POST", "/api/bench/disconnect") => {
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            let _ = channels
                .cmd_tx
                .send(EngineCommand::DisconnectBench { config: cfg });
            write_json(&mut stream, 200, r#"{"ok":true}"#)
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
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if let Some(h_mode) = req.cable_harness {
                    g.run_config.cable_harness = h_mode;
                }
                g.pending_gate = None;
            }
            let _ = channels
                .cmd_tx
                .send(EngineCommand::ResolveGate { decision: dec });
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("POST", "/api/session/reset") => {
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
            write_json(&mut stream, 200, r#"{"ok":true}"#)
        }
        ("GET", "/api/config/export") => {
            let (js, dl_name) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                (
                    g.config_export_json.clone(),
                    g.app_flavor.default_bundle_filename(),
                )
            };
            let hdr = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Disposition: attachment; filename=\"{dl_name}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                js.len()
            );
            stream.write_all(hdr.as_bytes())?;
            stream.write_all(js.as_bytes())?;
            stream.flush()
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
        404 => "Not Found",
        413 => "Payload Too Large",
        _ => "Internal Server Error",
    };
    let hdr = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(hdr.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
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
        let mut stream = TcpStream::connect(addr).expect("connect to test web server");
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("set read timeout");
        let tok_hdr = token
            .map(|t| format!("X-Cal5700-Token: {t}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{tok_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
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
        // Default port 6380, enabled on launch, with factory-default PIN "901" (and "0901" alias)
        assert!(sec.enabled);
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

        // 1. Root HTML & read-only state work without a PIN
        let (c_html, html) = raw_http_call(&addr, "GET", "/", None, "");
        assert_eq!(c_html, 200);
        assert!(html.contains("data-theme=\"dark\""));

        let (c_state, st_json) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(c_state, 200);
        assert!(st_json.contains(r#""app_flavor":"study3458a""#));
        assert!(st_json.contains(r#""pin_required":true"#));
        assert!(st_json.contains(r#""authenticated":false"#));

        // Illustrated HTML Wiring & Procedure Help and /api/version are readable without PIN unlock
        let (c_help, help_html) = raw_http_call(&addr, "GET", "/help", None, "");
        assert_eq!(c_help, 200);
        assert!(help_html.contains("57xxCal HELP") && help_html.contains("Pentahose"));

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

        // 5. Mutating command + config export succeed with valid X-Cal5700-Token
        let (c_start, _) = raw_http_call(&addr, "POST", "/api/cal72/start", Some(&tok), "{}");
        assert_eq!(c_start, 200);
        let cmd = cmd_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("engine received StartCal72Monitor");
        assert!(matches!(cmd, EngineCommand::StartCal72Monitor { .. }));

        let (c_reset, _) = raw_http_call(
            &addr,
            "POST",
            "/api/session/reset",
            Some(&tok),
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

        srv.stop();
    }
}
