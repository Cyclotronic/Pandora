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
use pandora_core::manual_specs::{CalInterval, Meter3458ARefTier, VerificationPointProfile};
use pandora_core::protocol::{
    CaptureStageMode, CurrentPostChoice, EditableTestPoint, InstrumentUserTags,
    Meter5790ADfiltMode, Meter5790ADfiltRestart, Meter5790AInputChoice, MAX_POINT_RETRIES,
};
use pandora_core::report::{
    export_results_csv, export_results_json_with_plans, generate_stage_pdf_report,
    generate_stage_pdf_report_summary, CertificateStage,
};
use pandora_core::{
    analyze_slot_deep, analyze_slot_with_limit, backfill_missing_custom_point_functions,
    default_editable_points_for_datron, default_editable_points_for_profile,
    export_ac_flatness_records, export_linearity_records, export_pps_spell,
    ingest_external_log_str_with_format, load_calibration_results_file_upgraded, parse_pps_spell,
    renormalize_samples, write_ac_flatness_pdf_report, write_linearity_pdf_report,
    AnalysisWindowMode, AnalysisWindowSpec, CableHarnessMode, Cal72MonitorConfig, Cal72Sample,
    Cal72SlotAnalysis, CalibrationPhase, EngineChannels, EngineCommand, EngineEvent,
    ExternalLogFormat, GateDecision, LinearityPointRecord, LinearityRefMeter, LinearitySweepConfig,
    LogLevel, OperationMode, OperatorGate, RangePointResult, RunConfiguration,
    SamplesToSettleConfig, WebSecurityConfig, ADJUSTMENT_UNLOCK_PASSWORD, CAL72_CSV_HEADER,
    DEFAULT_WEB_PORT,
};
use pandora_environmentals::LabConfiguration;
use pandora_instruments::{
    CalibratorLiveState, Fluke5790ALiveState, Fluke5790Model, GpibScanHit, Meter3458ALiveState,
    MeterOcompMode,
};
use pandora_transport::{BusEvent, DiscoveredResource, EndpointConfig};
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
/// Maximum in-memory `BusEvent`s retained in `SharedWebSnapshot` (full history stays on disk in the rotating flight log).
pub const MAX_RETAINED_BUS_EVENTS: usize = 8_192;
/// Maximum in-memory activity log entries retained in `SharedWebSnapshot` (full history stays on disk).
pub const MAX_RETAINED_ACTIVITY_LOG: usize = 4_096;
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
    #[serde(skip)]
    pub csv_path: Option<PathBuf>,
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

/// Validates LAN bind security settings.
///
/// The Web Control PIN is optional and disabled by default. Listening beyond loopback
/// (e.g. `0.0.0.0`) is permitted with no PIN or with any configured PIN.
pub fn validate_lan_bind_security(
    _sec: &WebSecurityConfig,
    _bind_addr: &str,
) -> Result<(), String> {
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
    pub validation_results:
        std::collections::BTreeMap<String, pandora_instruments::InstrumentValidationResult>,
    pub discovered_visa: Vec<DiscoveredResource>,
    pub gpib_scan_hits: Vec<GpibScanHit>,
    pub precheck_summary: Option<(bool, Vec<String>)>,
    pub last_manual_reply: Option<Result<String, String>>,
    pub last_cal_backup_path: Option<PathBuf>,
    pub last_meter_backup_path: Option<PathBuf>,
    pub mcp_config_dirty: bool,
    pub web_ac_flatness_dirty: bool,
    pub web_wbv_dirty: bool,
    pub web_linearity_dirty: bool,
    pub web_results_dirty: bool,
    pub phase_status: (Option<CalibrationPhase>, String, f32, bool),
    pub settling_countdown: Option<(String, f64, f64)>,
    pub pending_gate: Option<(u64, OperatorGate)>,
    pub pending_gate_context: pandora_core::GateContext,
    pub completed_results: Vec<RangePointResult>,
    pub completed_results_epoch: u64,
    pub ac_flatness_config: pandora_core::AcFlatnessSweepConfig,
    pub ac_flatness_records: Vec<pandora_core::AcFlatnessPointRecord>,
    pub ac_flatness_rerun_base_len: usize,
    pub ac_flatness_running: bool,
    pub wbv_config: pandora_core::AcFlatnessSweepConfig,
    pub wbv_records: Vec<pandora_core::AcFlatnessPointRecord>,
    pub wbv_rerun_base_len: usize,
    pub wbv_running: bool,
    pub phase_wideband: bool,
    pub linearity_config: LinearitySweepConfig,
    pub linearity_records: Vec<LinearityPointRecord>,
    pub linearity_rerun_base_len: usize,
    pub linearity_running: bool,
    pub campaign_paused: bool,
    pub activity_log: VecDeque<(DateTime<Utc>, LogLevel, String)>,
    pub activity_log_seq: u64,
    pub bus_events: VecDeque<BusEvent>,
    pub bus_events_seq: u64,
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
                csv_path: None,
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
        let mut run_config = RunConfiguration {
            calibrator_endpoint: cal_form.to_endpoint(),
            meter_endpoint: meter_form.to_endpoint(),
            calibrator_family: match app_flavor {
                AppFlavor::Datron4708 => pandora_core::CalibratorFamily::Datron4808,
                _ => pandora_core::CalibratorFamily::Fluke5720A,
            },
            point_profile: VerificationPointProfile::CustomTable,
            custom_points: match app_flavor {
                AppFlavor::Datron4708 => default_editable_points_for_datron(
                    pandora_instruments::DatronModel::Datron4808,
                    pandora_core::datron_specs::DatronSpecInterval::Year1,
                    false,
                ),
                _ => default_editable_points_for_profile(VerificationPointProfile::ServiceManual),
            },
            ..RunConfiguration::default()
        };
        if !run_config.calibrator_family.is_datron() {
            backfill_missing_custom_point_functions(
                &mut run_config.custom_points,
                run_config.point_profile,
            );
        }
        Self {
            app_flavor,
            security,
            run_config,
            calibrator_state: None,
            meter_state: None,
            meter_5790a_state: None,
            validation_results: std::collections::BTreeMap::new(),
            discovered_visa: Vec::new(),
            gpib_scan_hits: Vec::new(),
            precheck_summary: None,
            last_manual_reply: None,
            last_cal_backup_path: None,
            last_meter_backup_path: None,
            mcp_config_dirty: false,
            web_ac_flatness_dirty: false,
            web_wbv_dirty: false,
            web_linearity_dirty: false,
            web_results_dirty: false,
            phase_status: (None, "Ready".into(), 0.0, false),
            settling_countdown: None,
            pending_gate: None,
            pending_gate_context: Default::default(),
            completed_results: Vec::new(),
            completed_results_epoch: 1,
            ac_flatness_config: pandora_core::AcFlatnessSweepConfig::default(),
            ac_flatness_records: Vec::new(),
            ac_flatness_rerun_base_len: 0,
            ac_flatness_running: false,
            wbv_config: pandora_core::AcFlatnessSweepConfig::default_wbv(),
            wbv_records: Vec::new(),
            wbv_rerun_base_len: 0,
            wbv_running: false,
            phase_wideband: false,
            linearity_config: LinearitySweepConfig::default(),
            linearity_records: Vec::new(),
            linearity_rerun_base_len: 0,
            linearity_running: false,
            campaign_paused: false,
            activity_log: VecDeque::new(),
            activity_log_seq: 0,
            bus_events: VecDeque::new(),
            bus_events_seq: 0,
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

    /// Returns `true` when at least one instrument (calibrator source OR reference meter)
    /// has a Wideband AC option configured or detected, matching `CalApp::wbv_option_available`.
    pub fn wbv_option_available(&self) -> bool {
        let source_has_wb = if self.run_config.calibrator_family.is_datron() {
            self.run_config.datron_opt_70_wideband
        } else {
            self.phase_wideband
                || self
                    .calibrator_state
                    .as_ref()
                    .is_some_and(|c| c.active_range.eq_ignore_ascii_case("WB"))
        };
        let meter_has_wb = self.meter_5790a_state.as_ref().is_some_and(|s| s.has_wbnd)
            || (self.run_config.meter_5790a_endpoint.is_some() && self.meter_5790a_state.is_none());
        source_has_wb || meter_has_wb
    }

    /// Applies a `calibrator_family` change if permitted by `self.app_flavor`.
    /// When the family changes, updates `run_config.custom_points` to the incoming
    /// family's default test-point table (mirroring desktop `switch_calibrator_family`),
    /// updates simulated endpoint profile if applicable, and disarms write-gates / HV unlock.
    pub fn apply_calibrator_family_change(&mut self, new_fam: pandora_core::CalibratorFamily) {
        let allowed = match self.app_flavor {
            AppFlavor::Calibration => true,
            AppFlavor::Datron4708 => new_fam.is_datron(),
            AppFlavor::Cal57xx => !new_fam.is_datron(),
            AppFlavor::Study3458a => true,
        };
        if !allowed || self.run_config.calibrator_family == new_fam {
            return;
        }
        let old_fam = self.run_config.calibrator_family;
        self.run_config.calibrator_family = new_fam;
        if new_fam.is_fluke_5440() {
            self.run_config.custom_points =
                pandora_core::protocol::default_editable_points_for_fluke5440b(
                    self.run_config.cal_spec_interval,
                );
            self.run_config.enabled_functions = vec!["DCV".to_string()];
            if let EndpointConfig::Simulated {
                ref mut profile,
                ref mut pad,
            } = self.run_config.calibrator_endpoint
            {
                *profile = "Fluke5440B".to_string();
                *pad = 3;
            }
        } else if new_fam.is_fluke_5450a() {
            self.run_config.custom_points =
                pandora_core::protocol::default_editable_points_for_fluke5450a(
                    self.run_config.cal_spec_interval,
                    false,
                );
            self.run_config.enabled_functions = vec!["OHM".to_string()];
            if let EndpointConfig::Simulated {
                ref mut profile,
                ref mut pad,
            } = self.run_config.calibrator_endpoint
            {
                *profile = "Fluke5450A".to_string();
                *pad = 11;
            }
        } else if new_fam.is_datron() {
            let dm = if new_fam == pandora_core::CalibratorFamily::Datron4708 {
                pandora_instruments::DatronModel::Datron4708
            } else {
                pandora_instruments::DatronModel::Datron4808
            };
            self.run_config.custom_points = default_editable_points_for_datron(
                dm,
                pandora_core::datron_specs::DatronSpecInterval::Year1,
                false,
            );
            if let EndpointConfig::Simulated {
                ref mut profile, ..
            } = self.run_config.calibrator_endpoint
            {
                *profile = if new_fam == pandora_core::CalibratorFamily::Datron4708 {
                    "4708".to_string()
                } else {
                    "4808".to_string()
                };
            }
        } else if old_fam.is_datron() {
            self.run_config.custom_points =
                default_editable_points_for_profile(self.run_config.point_profile);
            pandora_core::backfill_missing_custom_point_functions(
                &mut self.run_config.custom_points,
                self.run_config.point_profile,
            );
            if let EndpointConfig::Simulated {
                ref mut profile, ..
            } = self.run_config.calibrator_endpoint
            {
                *profile = new_fam.sub_profile_key().to_string();
            }
        }
        self.run_config.perform_adjustment = false;
        self.run_config.allow_hv_above_100v = false;
        if self.run_config.operation_mode.writes_nvm() {
            self.run_config.operation_mode = OperationMode::BasicCalibration;
        }
    }

    pub fn apply_engine_event(&mut self, ev: &EngineEvent) {
        match ev {
            EngineEvent::Bus(b) => {
                self.bus_events.push_front(b.clone());
                while self.bus_events.len() > MAX_RETAINED_BUS_EVENTS {
                    self.bus_events.pop_back();
                }
                self.bus_events_seq = self.bus_events_seq.wrapping_add(1);
            }
            EngineEvent::Log {
                timestamp,
                level,
                message,
            } => {
                self.activity_log
                    .push_front((*timestamp, *level, message.clone()));
                while self.activity_log.len() > MAX_RETAINED_ACTIVITY_LOG {
                    self.activity_log.pop_back();
                }
                self.activity_log_seq = self.activity_log_seq.wrapping_add(1);
            }
            EngineEvent::CalibratorState(s) => self.calibrator_state = Some(s.clone()),
            EngineEvent::MeterState(s) => self.meter_state = Some(s.clone()),
            EngineEvent::Meter5790AState(s) => self.meter_5790a_state = Some(s.clone()),
            EngineEvent::InstrumentValidated { target_key, result } => {
                self.validation_results
                    .insert(target_key.clone(), result.clone());
            }
            EngineEvent::InstrumentDisplayRestored {
                target_key,
                ok,
                message,
            } => {
                if let Some(r) = self.validation_results.get_mut(target_key) {
                    if *ok {
                        r.display_label_written = None;
                    } else {
                        r.warnings.push(message.clone());
                    }
                }
            }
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
            EngineEvent::AcFlatnessPointCompleted(rec) => {
                let is_wbv = rec.function.eq_ignore_ascii_case("WBV")
                    || rec.function.eq_ignore_ascii_case("WB")
                    || rec.function.eq_ignore_ascii_case("WIDEBAND");
                if is_wbv {
                    if !self.wbv_running {
                        if self.wbv_config.keep_data_on_reruns {
                            self.wbv_rerun_base_len = self.wbv_records.len();
                        } else {
                            self.wbv_records.clear();
                            self.wbv_rerun_base_len = 0;
                        }
                        self.wbv_running = true;
                    }
                    self.wbv_records.push(rec.clone());
                    let base = self.wbv_rerun_base_len.min(self.wbv_records.len());
                    pandora_core::recompute_ac_flatness_relative_metrics(
                        &mut self.wbv_records[base..],
                        self.wbv_config.ref_freq_hz,
                    );
                } else {
                    if !self.ac_flatness_running {
                        if self.ac_flatness_config.keep_data_on_reruns {
                            self.ac_flatness_rerun_base_len = self.ac_flatness_records.len();
                        } else {
                            self.ac_flatness_records.clear();
                            self.ac_flatness_rerun_base_len = 0;
                        }
                        self.ac_flatness_running = true;
                    }
                    self.ac_flatness_records.push(rec.clone());
                    let base = self
                        .ac_flatness_rerun_base_len
                        .min(self.ac_flatness_records.len());
                    pandora_core::recompute_ac_flatness_relative_metrics(
                        &mut self.ac_flatness_records[base..],
                        self.ac_flatness_config.ref_freq_hz,
                    );
                }
            }
            EngineEvent::LinearityPointCompleted(rec) => {
                if !self.linearity_running {
                    if self.linearity_config.keep_data_on_reruns {
                        self.linearity_rerun_base_len = self.linearity_records.len();
                    } else {
                        self.linearity_records.clear();
                        self.linearity_rerun_base_len = 0;
                    }
                    self.linearity_running = true;
                }
                self.linearity_records.push(rec.clone());
                let base = self
                    .linearity_rerun_base_len
                    .min(self.linearity_records.len());
                pandora_core::compute_best_fit_inl_ppm_fs(
                    &mut self.linearity_records[base..],
                    self.linearity_config.full_scale_value,
                );
            }
            EngineEvent::LinearitySweepCompleted { records, .. } => {
                self.campaign_paused = false;
                self.linearity_running = false;
                let mut completed = records.clone();
                if !completed.is_empty() {
                    pandora_core::compute_best_fit_inl_ppm_fs(
                        &mut completed,
                        self.linearity_config.full_scale_value,
                    );
                    if self.linearity_config.keep_data_on_reruns
                        && self.linearity_rerun_base_len > 0
                    {
                        let base = self
                            .linearity_rerun_base_len
                            .min(self.linearity_records.len());
                        self.linearity_records.truncate(base);
                        self.linearity_records.extend(completed);
                    } else {
                        self.linearity_records = completed;
                    }
                } else if self.linearity_config.keep_data_on_reruns
                    && self.linearity_rerun_base_len > 0
                {
                    let base = self
                        .linearity_rerun_base_len
                        .min(self.linearity_records.len());
                    self.linearity_records.truncate(base);
                }
                self.linearity_rerun_base_len = 0;
                self.phase_status.3 = false;
            }
            EngineEvent::AcFlatnessSweepCompleted { records, .. } => {
                self.campaign_paused = false;
                let is_wbv = self.wbv_running
                    || records.first().is_some_and(|r| {
                        r.function.eq_ignore_ascii_case("WBV")
                            || r.function.eq_ignore_ascii_case("WB")
                            || r.function.eq_ignore_ascii_case("WIDEBAND")
                    });
                let mut completed = records.clone();
                if is_wbv {
                    self.wbv_running = false;
                    if !completed.is_empty() {
                        pandora_core::recompute_ac_flatness_relative_metrics(
                            &mut completed,
                            self.wbv_config.ref_freq_hz,
                        );
                        if self.wbv_config.keep_data_on_reruns && self.wbv_rerun_base_len > 0 {
                            let base = self.wbv_rerun_base_len.min(self.wbv_records.len());
                            self.wbv_records.truncate(base);
                            self.wbv_records.extend(completed);
                        } else {
                            self.wbv_records = completed;
                        }
                    } else if self.wbv_config.keep_data_on_reruns && self.wbv_rerun_base_len > 0 {
                        let base = self.wbv_rerun_base_len.min(self.wbv_records.len());
                        self.wbv_records.truncate(base);
                    }
                    self.wbv_rerun_base_len = 0;
                } else {
                    self.ac_flatness_running = false;
                    if !completed.is_empty() {
                        pandora_core::recompute_ac_flatness_relative_metrics(
                            &mut completed,
                            self.ac_flatness_config.ref_freq_hz,
                        );
                        if self.ac_flatness_config.keep_data_on_reruns
                            && self.ac_flatness_rerun_base_len > 0
                        {
                            let base = self
                                .ac_flatness_rerun_base_len
                                .min(self.ac_flatness_records.len());
                            self.ac_flatness_records.truncate(base);
                            self.ac_flatness_records.extend(completed);
                        } else {
                            self.ac_flatness_records = completed;
                        }
                    } else if self.ac_flatness_config.keep_data_on_reruns
                        && self.ac_flatness_rerun_base_len > 0
                    {
                        let base = self
                            .ac_flatness_rerun_base_len
                            .min(self.ac_flatness_records.len());
                        self.ac_flatness_records.truncate(base);
                    }
                    self.ac_flatness_rerun_base_len = 0;
                }
                self.phase_status.3 = false;
            }
            EngineEvent::CampaignFinished { summary, .. } => {
                self.pending_gate = None;
                self.settling_countdown = None;
                self.campaign_paused = false;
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
                                csv_path: None,
                                samples: Vec::new(),
                                samples_epoch: next_epoch,
                                analysis: analyze_slot_with_limit(&s.slot_id, &[], lim),
                            }
                        })
                        .collect();
                }
                for (sid, csv_path, samples, analysis) in slot_data {
                    if let Some(slot) = self.cal72_slots.iter_mut().find(|x| &x.slot_id == sid) {
                        if !samples_prefix_unchanged(&slot.samples, samples) {
                            slot.samples_epoch = slot.samples_epoch.wrapping_add(1).max(1);
                        }
                        slot.csv_path = Some(csv_path.clone());
                        slot.samples = samples.clone();
                        slot.analysis = analysis.clone();
                    }
                }
                self.cal72_active = *active;
                self.cal72_next_due_utc = *next_due_utc;
            }
            EngineEvent::Cal72SlotUpdated {
                slot_id,
                csv_path,
                samples,
                analysis,
            } => {
                if let Some(slot) = self.cal72_slots.iter_mut().find(|x| &x.slot_id == slot_id) {
                    if !samples_prefix_unchanged(&slot.samples, samples) {
                        slot.samples_epoch = slot.samples_epoch.wrapping_add(1).max(1);
                    }
                    slot.csv_path = Some(csv_path.clone());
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
            EngineEvent::CalibratorBackupSaved { path, .. } => {
                self.last_cal_backup_path = Some(path.clone());
            }
            EngineEvent::MeterBackupSaved { json_path, .. } => {
                self.last_meter_backup_path = Some(json_path.clone());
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

        // Incremental O(delta) sync for completed_results: avoid re-cloning the entire session
        // result history on every status read or 25 ms `wait_until` tick.
        if state.sync_completed_results_epoch == g.completed_results_epoch
            && state.completed_results.len() <= g.completed_results.len()
        {
            if state.completed_results.len() < g.completed_results.len() {
                state
                    .completed_results
                    .extend_from_slice(&g.completed_results[state.completed_results.len()..]);
            }
        } else {
            state.completed_results = g.completed_results.clone();
            state.sync_completed_results_epoch = g.completed_results_epoch;
        }

        // Incremental O(delta) sync for activity_log (newest-first VecDeque).
        if state.sync_activity_log_seq != g.activity_log_seq {
            let delta = g
                .activity_log_seq
                .saturating_sub(state.sync_activity_log_seq) as usize;
            if state.sync_activity_log_seq != 0
                && g.activity_log_seq > state.sync_activity_log_seq
                && delta <= g.activity_log.len()
            {
                for item in g.activity_log.iter().take(delta).rev() {
                    state.activity_log.push_front(item.clone());
                }
                while state.activity_log.len() > MAX_RETAINED_ACTIVITY_LOG {
                    state.activity_log.pop_back();
                }
            } else {
                state.activity_log = g.activity_log.clone();
            }
            state.sync_activity_log_seq = g.activity_log_seq;
        }

        // Incremental O(delta) sync for bus_events (newest-first VecDeque).
        if state.sync_bus_events_seq != g.bus_events_seq {
            let delta = g.bus_events_seq.saturating_sub(state.sync_bus_events_seq) as usize;
            if state.sync_bus_events_seq != 0
                && g.bus_events_seq > state.sync_bus_events_seq
                && delta <= g.bus_events.len()
            {
                for item in g.bus_events.iter().take(delta).rev() {
                    state.bus_events.push_front(item.clone());
                }
                while state.bus_events.len() > MAX_RETAINED_BUS_EVENTS {
                    state.bus_events.pop_back();
                }
            } else {
                state.bus_events = g.bus_events.clone();
            }
            state.sync_bus_events_seq = g.bus_events_seq;
        }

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
                sample_count: v.analysis.sample_count.max(v.samples.len()),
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

/// Spawns the engine worker, loads the profile store into a new [`SharedWebSnapshot`], and
/// initializes any `Pandora-3458A` session state for headless or TUI operation.
pub(crate) fn prepare_headless_engine_snapshot(
    flavor: AppFlavor,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: &std::path::Path,
) -> (EngineChannels, Arc<RwLock<SharedWebSnapshot>>) {
    let store = UserProfilesStore::load_for_flavor(store_path, flavor);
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
                guard.apply_calibrator_family_change(saved_fam);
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
        if guard.security.bind_addr.trim().is_empty() {
            guard.security.bind_addr = flavor.default_web_bind().to_string();
        }
    }

    let (log_dir, auto_res, cal72_cfg) = {
        let g = shared.read().unwrap_or_else(|e| e.into_inner());
        (
            g.cal72_config.log_dir.clone(),
            g.cal72_config.auto_resume_on_launch,
            g.cal72_config.clone(),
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

    (channels, shared)
}

pub fn run_headless_web_daemon_until_stop(
    flavor: AppFlavor,
    bind_override: Option<String>,
    start_in_sim: bool,
    fresh_session: bool,
    store_path: PathBuf,
    stop_signal: Arc<AtomicBool>,
) -> Result<(), String> {
    let (channels, shared) =
        prepare_headless_engine_snapshot(flavor, start_in_sim, fresh_session, &store_path);

    let (default_bind, has_pin) = {
        let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
        g.security.enabled = true;
        (g.security.bind_addr.clone(), g.security.has_pin())
    };

    let common = crate::cli::CommonCliArgs {
        headless: true,
        web_bind: bind_override,
        ..Default::default()
    };
    let (_web_on, bind) = crate::cli::resolve_web_launch_policy(
        crate::cli::LaunchMode::Headless,
        &common,
        Some(&default_bind),
        flavor.default_web_bind(),
    )?;
    let (mut srv, _) =
        spawn_web_server_with_port_fallback(&bind, shared.clone(), channels.clone())?;
    println!("{}", flavor.window_title());
    println!("{}", crate::CLI_CREDITS_LINE);
    println!(
        "{} headless server listening on {} (PIN required: {})",
        flavor.bin_name(),
        crate::service_manager::format_reachable_web_url(&srv.bound_addr),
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
struct WebRunConfigView<'a> {
    calibrator_family: pandora_core::CalibratorFamily,
    calibrator_endpoint: &'a EndpointConfig,
    meter_endpoint: &'a EndpointConfig,
    meter_5790a_endpoint: &'a Option<EndpointConfig>,
    user_tags: &'a InstrumentUserTags,
    keep_display_name: &'a pandora_core::InstrumentKeepDisplayFlags,
    operation_mode: OperationMode,
    cal_spec_interval: CalInterval,
    ref_spec_interval: CalInterval,
    meter_has_opt002: bool,
    meter_ref_tier: Meter3458ARefTier,
    meter_ocomp_mode: MeterOcompMode,
    current_post: CurrentPostChoice,
    datron_opt_20_acv: bool,
    datron_opt_30_hv_1000v: bool,
    datron_opt_40_current: bool,
    datron_opt_50_resistance: bool,
    datron_opt_60_current_10a: bool,
    datron_opt_70_wideband: bool,
    artifact_10v_pos: f64,
    artifact_10v_neg: f64,
    artifact_10k_ohm: f64,
    artifact_1_ohm: f64,
    lab_config: &'a LabConfiguration,
    nplc: f64,
    ac_aperture_secs: f64,
    readings_per_point: usize,
    discard_first_readings: usize,
    allow_hv_above_100v: bool,
    enabled_functions: &'a [String],
    point_profile: &'a str,
    point_profile_id: VerificationPointProfile,
    custom_points_count: usize,
    custom_points: &'a [EditableTestPoint],
    samples_to_settle: &'a SamplesToSettleConfig,
    meter_3458a_enabled: bool,
    meter_5790a_enabled: bool,
    use_5790a_for_acv: bool,
    use_5790a_for_aci: bool,
    keep_source_alive_5790a: bool,
    fluke_5790_model: Fluke5790Model,
    meter_5790a_input: Meter5790AInputChoice,
    meter_5790a_ext_guard: bool,
    meter_5790a_hires: bool,
    meter_5790a_dfilt_mode: Meter5790ADfiltMode,
    meter_5790a_dfilt_restart: Meter5790ADfiltRestart,
    capture_stage: CaptureStageMode,
    custom_ref_uncert_ppm: Option<f64>,
    global_soak_delay_secs: Option<f64>,
    adjustments_unlocked: bool,
}

#[derive(Serialize)]
struct ApiBusEventRow<'a>(
    &'a str,
    &'a str,
    &'a str,
    &'a str,
    u64,
    String,
    String,
    String,
    String,
    String,
    String,
);

#[derive(Serialize)]
struct ApiRangePointResult<'a> {
    #[serde(flatten)]
    inner: &'a RangePointResult,
    verdict: pandora_core::ConformanceVerdict,
    verdict_label: &'static str,
}

impl<'a> ApiRangePointResult<'a> {
    fn from_result(r: &'a RangePointResult) -> Self {
        let verdict = if r.is_skipped() {
            pandora_core::ConformanceVerdict::NotTested
        } else {
            let stats = r.post_stats.as_ref().unwrap_or(&r.pre_stats);
            r.stage_verdict(stats)
        };
        Self {
            inner: r,
            verdict,
            verdict_label: verdict.short_label(),
        }
    }
}

#[derive(Serialize)]
struct ApiStateResponse<'a> {
    app_flavor: AppFlavor,
    app_version: &'static str,
    git_hash: &'static str,
    platform: &'static str,
    pin_required: bool,
    authenticated: bool,
    endpoint_conflicts: Vec<pandora_transport::EndpointConflict>,
    calibrator_state: &'a Option<CalibratorLiveState>,
    meter_state: &'a Option<Meter3458ALiveState>,
    meter_5790a_state: &'a Option<Fluke5790ALiveState>,
    validation_results:
        &'a std::collections::BTreeMap<String, pandora_instruments::InstrumentValidationResult>,
    discovered_visa: &'a [DiscoveredResource],
    precheck_summary: &'a Option<(bool, Vec<String>)>,
    last_manual_reply: Option<serde_json::Value>,
    last_cal_backup_path: Option<String>,
    last_meter_backup_path: Option<String>,
    phase_title: &'a str,
    phase_progress: f32,
    phase_running: bool,
    campaign_paused: bool,
    settling_countdown: &'a Option<(String, f64, f64)>,
    control_seq: u64,
    pending_gate_id: Option<u64>,
    pending_gate: Option<&'a OperatorGate>,
    pending_gate_context: pandora_core::GateContext,
    cable_harness: CableHarnessMode,
    run_config: WebRunConfigView<'a>,
    completed_results: Vec<ApiRangePointResult<'a>>,
    completed_results_delta: bool,
    completed_results_epoch: u64,
    completed_results_total: usize,
    ac_flatness_config: &'a pandora_core::AcFlatnessSweepConfig,
    ac_flatness_records: &'a [pandora_core::AcFlatnessPointRecord],
    ac_flatness_running: bool,
    wbv_config: &'a pandora_core::AcFlatnessSweepConfig,
    wbv_records: &'a [pandora_core::AcFlatnessPointRecord],
    wbv_running: bool,
    wbv_option_available: bool,
    hv_gate_threshold_v: f64,
    linearity_config: &'a LinearitySweepConfig,
    linearity_records: &'a [LinearityPointRecord],
    linearity_running: bool,
    bus_events_tail: Vec<ApiBusEventRow<'a>>,
    bus_events_total: usize,
    bus_events_seq: u64,
    bus_events_delta: bool,
    activity_log: Vec<(String, String, String)>,
    activity_log_seq: u64,
    activity_log_delta: bool,
    cal72_active: bool,
    cal72_polling_now: bool,
    cal72_status_text: &'a str,
    cal72_next_due_secs: Option<i64>,
    cal72_interval_minutes: u32,
    cal72_drift_limit_ppm_per_day: f64,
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
    #[serde(default)]
    epoch_origin_utc: Option<String>,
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
            | ("GET", "/favicon.ico")
            | ("GET", "/assets/icon.svg")
            | ("GET", "/assets/icon.png")
            | ("GET", "/assets/logo-dark.svg")
            | ("GET", "/assets/logo-light.svg")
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
        ("GET", "/favicon.ico") => {
            write_response(&mut stream, 200, "image/x-icon", crate::branding::ICON_ICO)
        }
        ("GET", "/assets/icon.svg") => {
            write_response(&mut stream, 200, "image/svg+xml", crate::branding::ICON_SVG)
        }
        ("GET", "/assets/icon.png") => {
            write_response(&mut stream, 200, "image/png", crate::branding::ICON_PNG)
        }
        ("GET", "/assets/logo-dark.svg") => write_response(
            &mut stream,
            200,
            "image/svg+xml",
            crate::branding::HORIZONTAL_DARK_SVG,
        ),
        ("GET", "/assets/logo-light.svg") => write_response(
            &mut stream,
            200,
            "image/svg+xml",
            crate::branding::HORIZONTAL_LIGHT_SVG,
        ),
        ("GET", "/help") | ("GET", "/help.html") => write_response(
            &mut stream,
            200,
            "text/html; charset=utf-8",
            WIRING_HELP_HTML.as_bytes(),
        ),
        ("GET", "/api/state") => {
            let mut known_seq: Option<u64> = None;
            let mut known_io_seq: Option<u64> = None;
            let mut io_limit: Option<usize> = None;
            let mut io_offset: Option<usize> = None;
            let mut known_slot_counts: Option<Vec<usize>> = None;
            let mut known_slot_epochs: Option<Vec<u64>> = None;
            let mut known_results_len: Option<usize> = None;
            let mut known_results_epoch: Option<u64> = None;
            if let Some((_, qs)) = raw_path.split_once('?') {
                for kv in qs.split('&') {
                    if let Some((k, v)) = kv.split_once('=') {
                        match k {
                            "log_seq" => known_seq = v.parse::<u64>().ok(),
                            "io_seq" => known_io_seq = v.parse::<u64>().ok(),
                            "io_limit" => io_limit = v.parse::<usize>().ok(),
                            "io_offset" => io_offset = v.parse::<usize>().ok(),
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
            let (bus_events_delta, io_take_limit, io_skip) = match known_io_seq {
                Some(seq)
                    if seq <= g.bus_events_seq
                        && (g.bus_events_seq - seq) as usize <= g.bus_events.len() =>
                {
                    (true, Some((g.bus_events_seq - seq) as usize), 0usize)
                }
                _ => (false, io_limit, io_offset.unwrap_or(0)),
            };
            fn format_web_elapsed_us(us: u64) -> String {
                if us >= 1_000_000 {
                    format!("{:.2} s", us as f64 / 1_000_000.0)
                } else if us >= 1_000 {
                    format!("{:.2} ms", us as f64 / 1_000.0)
                } else {
                    format!("{us} µs")
                }
            }
            fn map_bus(b: &BusEvent) -> ApiBusEventRow<'_> {
                let (inst, gw, bus, pad) = b.display_address_columns();
                ApiBusEventRow(
                    b.target.as_str(),
                    bus_dir_label(b.direction),
                    b.payload.as_str(),
                    b.backend.as_str(),
                    b.seq,
                    b.timestamp.format("%H:%M:%S%.3f").to_string(),
                    inst,
                    gw,
                    bus,
                    pad,
                    format_web_elapsed_us(b.elapsed_us),
                )
            }
            let bus_iter = g.bus_events.iter().skip(io_skip);
            let bus_events_tail = match io_take_limit {
                Some(lim) => bus_iter.take(lim).map(map_bus).collect(),
                None => bus_iter.map(map_bus).collect(),
            };
            let endpoint_conflicts = if g.app_flavor == AppFlavor::Study3458a {
                g.cal72_config.duplicate_endpoint_conflicts()
            } else {
                g.run_config.duplicate_endpoint_conflicts()
            };
            let resp = ApiStateResponse {
                app_flavor: g.app_flavor,
                app_version: APP_VERSION,
                git_hash: APP_GIT_HASH,
                platform: platform_label(),
                pin_required,
                authenticated: is_authed,
                endpoint_conflicts,
                calibrator_state: &g.calibrator_state,
                meter_state: &g.meter_state,
                meter_5790a_state: &g.meter_5790a_state,
                validation_results: &g.validation_results,
                discovered_visa: &g.discovered_visa,
                precheck_summary: &g.precheck_summary,
                last_manual_reply: g.last_manual_reply.as_ref().map(|res| match res {
                    Ok(v) => serde_json::json!({"ok": true, "reply": v}),
                    Err(e) => serde_json::json!({"ok": false, "error": e}),
                }),
                last_cal_backup_path: g
                    .last_cal_backup_path
                    .as_ref()
                    .map(|p| p.display().to_string()),
                last_meter_backup_path: g
                    .last_meter_backup_path
                    .as_ref()
                    .map(|p| p.display().to_string()),
                phase_title: &g.phase_status.1,
                phase_progress: g.phase_status.2,
                phase_running: g.phase_status.3,
                campaign_paused: g.campaign_paused,
                settling_countdown: &g.settling_countdown,
                control_seq: g.control_seq,
                pending_gate_id: g.pending_gate.as_ref().map(|(id, _)| *id),
                pending_gate: g.pending_gate.as_ref().map(|(_, gate)| gate),
                pending_gate_context: g.pending_gate_context,
                cable_harness: g.run_config.cable_harness,
                run_config: WebRunConfigView {
                    calibrator_family: g.run_config.calibrator_family,
                    calibrator_endpoint: &g.run_config.calibrator_endpoint,
                    meter_endpoint: &g.run_config.meter_endpoint,
                    meter_5790a_endpoint: &g.run_config.meter_5790a_endpoint,
                    user_tags: &g.run_config.user_tags,
                    keep_display_name: &g.run_config.keep_display_name,
                    operation_mode: g.run_config.operation_mode,
                    cal_spec_interval: g.run_config.cal_spec_interval,
                    ref_spec_interval: g.run_config.ref_spec_interval,
                    meter_has_opt002: g.run_config.meter_has_opt002,
                    meter_ref_tier: g.run_config.meter_ref_tier,
                    meter_ocomp_mode: g.run_config.meter_ocomp_mode,
                    current_post: g.run_config.current_post,
                    datron_opt_20_acv: g.run_config.datron_opt_20_acv,
                    datron_opt_30_hv_1000v: g.run_config.datron_opt_30_hv_1000v,
                    datron_opt_40_current: g.run_config.datron_opt_40_current,
                    datron_opt_50_resistance: g.run_config.datron_opt_50_resistance,
                    datron_opt_60_current_10a: g.run_config.datron_opt_60_current_10a,
                    datron_opt_70_wideband: g.run_config.datron_opt_70_wideband,
                    artifact_10v_pos: g.run_config.artifact_10v_pos,
                    artifact_10v_neg: g.run_config.artifact_10v_neg,
                    artifact_10k_ohm: g.run_config.artifact_10k_ohm,
                    artifact_1_ohm: g.run_config.artifact_1_ohm,
                    lab_config: &g.run_config.lab_config,
                    nplc: g.run_config.nplc,
                    ac_aperture_secs: g.run_config.ac_aperture_secs,
                    readings_per_point: g.run_config.readings_per_point,
                    discard_first_readings: g.run_config.discard_first_readings,
                    allow_hv_above_100v: g.run_config.allow_hv_above_100v,
                    enabled_functions: &g.run_config.enabled_functions,
                    point_profile: g
                        .run_config
                        .point_profile
                        .label_for_family(g.run_config.calibrator_family.is_datron()),
                    point_profile_id: g.run_config.point_profile,
                    custom_points_count: g.run_config.custom_points.len(),
                    custom_points: &g.run_config.custom_points,
                    samples_to_settle: &g.run_config.samples_to_settle,
                    meter_3458a_enabled: g.run_config.meter_3458a_enabled,
                    meter_5790a_enabled: g.run_config.meter_5790a_endpoint.is_some(),
                    use_5790a_for_acv: g.run_config.use_5790a_for_acv,
                    use_5790a_for_aci: g.run_config.use_5790a_for_aci,
                    keep_source_alive_5790a: g.run_config.keep_source_alive_5790a,
                    fluke_5790_model: g.run_config.fluke_5790_model,
                    meter_5790a_input: g.run_config.meter_5790a_input,
                    meter_5790a_ext_guard: g.run_config.meter_5790a_ext_guard,
                    meter_5790a_hires: g.run_config.meter_5790a_hires,
                    meter_5790a_dfilt_mode: g.run_config.meter_5790a_dfilt_mode,
                    meter_5790a_dfilt_restart: g.run_config.meter_5790a_dfilt_restart,
                    capture_stage: g.run_config.capture_stage,
                    custom_ref_uncert_ppm: g.run_config.custom_ref_uncert_ppm,
                    global_soak_delay_secs: g.run_config.global_soak_delay_secs,
                    adjustments_unlocked: g.run_config.adjustments_unlocked,
                },
                completed_results: completed_results_slice
                    .iter()
                    .map(ApiRangePointResult::from_result)
                    .collect(),
                completed_results_delta,
                completed_results_epoch: g.completed_results_epoch,
                completed_results_total: g.completed_results.len(),
                ac_flatness_config: &g.ac_flatness_config,
                ac_flatness_records: &g.ac_flatness_records,
                ac_flatness_running: g.ac_flatness_running,
                wbv_config: &g.wbv_config,
                wbv_records: &g.wbv_records,
                wbv_running: g.wbv_running,
                wbv_option_available: g.wbv_option_available(),
                hv_gate_threshold_v: pandora_core::HV_GATE_THRESHOLD_V,
                linearity_config: &g.linearity_config,
                linearity_records: &g.linearity_records,
                linearity_running: g.linearity_running,
                bus_events_tail,
                bus_events_total: g.bus_events.len(),
                bus_events_seq: g.bus_events_seq,
                bus_events_delta,
                activity_log: log_items,
                activity_log_seq: g.activity_log_seq,
                activity_log_delta,
                cal72_active: g.cal72_active,
                cal72_polling_now: g.cal72_polling_now,
                cal72_status_text: &g.cal72_status_text,
                cal72_next_due_secs: next_secs,
                cal72_interval_minutes: g.cal72_config.interval_minutes,
                cal72_drift_limit_ppm_per_day: g.cal72_config.drift_limit_ppm_per_day,
                graph_time_axis_mode: g.graph_time_axis_mode,
                cal72_slots,
            };
            let js = serde_json::to_string(&resp).unwrap_or_else(|_| "{}".into());
            write_json(&mut stream, 200, &js)
        }
        ("GET", "/api/io-log") => {
            let qs = raw_path.split_once('?').map(|(_, q)| q).unwrap_or("");
            let io_limit = query_param(qs, "io_limit").and_then(|v| v.parse::<usize>().ok());
            let io_offset = query_param(qs, "io_offset")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0);
            let q_filter = query_param(qs, "q")
                .map(|s| decode_url_component(&s).trim().to_ascii_lowercase())
                .unwrap_or_default();

            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            let filtered: Vec<&BusEvent> = g
                .bus_events
                .iter()
                .filter(|b| {
                    if q_filter.is_empty() {
                        return true;
                    }
                    let dir = bus_dir_label(b.direction);
                    b.target.to_ascii_lowercase().contains(&q_filter)
                        || dir.to_ascii_lowercase().contains(&q_filter)
                        || b.payload.to_ascii_lowercase().contains(&q_filter)
                        || b.backend.to_ascii_lowercase().contains(&q_filter)
                })
                .collect();
            let matched = filtered.len();
            let iter = filtered.into_iter().skip(io_offset);
            let entries: Vec<serde_json::Value> = match io_limit {
                Some(lim) => iter.take(lim).map(bus_event_to_json).collect(),
                None => iter.map(bus_event_to_json).collect(),
            };
            let body = serde_json::json!({
                "total": g.bus_events.len(),
                "matched": matched,
                "offset": io_offset,
                "limit": io_limit,
                "seq": g.bus_events_seq,
                "entries": entries,
            });
            write_json(&mut stream, 200, &body.to_string())
        }
        ("GET", "/api/io-log/export") => {
            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            let mut out = String::new();
            out.push_str("# Pandora I/O Stream Journal (chronological)\n");
            for b in g.bus_events.iter().rev() {
                use std::fmt::Write as _;
                let _ = writeln!(
                    &mut out,
                    "{} [seq={}] {} {} ({}) | {} | {} us",
                    b.timestamp.to_rfc3339(),
                    b.seq,
                    b.target,
                    bus_dir_label(b.direction),
                    b.backend,
                    b.payload,
                    b.elapsed_us
                );
            }
            write_download_response(
                &mut stream,
                "text/plain; charset=utf-8",
                "pandora_io_stream.log",
                out.as_bytes(),
            )
        }
        ("POST", "/api/deep") => {
            let Ok(req) = serde_json::from_slice::<DeepReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid deep request JSON"}"#);
            };
            let (slot_id, csv_path, in_mem_samples, total_count, spec) = {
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
                (
                    slot.slot_id.clone(),
                    slot.csv_path.clone(),
                    slot.samples.clone(),
                    slot.analysis.sample_count,
                    spec,
                )
            };
            let full_samples = if total_count > in_mem_samples.len() {
                csv_path
                    .as_deref()
                    .filter(|p| p.exists())
                    .and_then(|p| pandora_core::load_slot_csv(p, &slot_id).ok())
                    .filter(|rows| !rows.is_empty())
                    .unwrap_or(in_mem_samples)
            } else {
                in_mem_samples
            };
            let eff_samples = if let Some(parsed_utc) = req
                .epoch_origin_utc
                .as_deref()
                .and_then(pandora_core::parse_epoch_utc_input)
            {
                pandora_core::reanchor_samples_at_epoch_utc(&full_samples, Some(parsed_utc))
            } else {
                pandora_core::reanchor_samples_at_epoch(&full_samples, req.epoch_origin_idx)
            };
            let deep = analyze_slot_deep(&slot_id, &eff_samples, &spec);
            let js = serde_json::to_string(&deep).unwrap_or_else(|_| "{}".into());
            write_json(&mut stream, 200, &js)
        }
        ("GET", p) if p.starts_with("/api/csv/") => {
            let idx_str = p.trim_start_matches("/api/csv/");
            let Ok(idx) = idx_str.parse::<usize>() else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid slot index"}"#);
            };
            let (slot_id, csv_path, samples) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let Some(s) = g.cal72_slots.get(idx) else {
                    return write_json(&mut stream, 404, r#"{"error":"Slot not found"}"#);
                };
                (s.slot_id.clone(), s.csv_path.clone(), s.samples.clone())
            };
            let safe_slot_id = sanitize_slot_id(&slot_id);
            let filename = format!("{safe_slot_id}_cal72.csv");
            if let Some(bytes) = csv_path
                .as_deref()
                .filter(|p| p.exists())
                .and_then(|p| std::fs::read(p).ok())
                .filter(|b| !b.is_empty())
            {
                return write_download_response(
                    &mut stream,
                    "text/csv; charset=utf-8",
                    &filename,
                    &bytes,
                );
            }
            let mut csv = String::with_capacity(CAL72_CSV_HEADER.len() + samples.len() * 120 + 2);
            csv.push_str(CAL72_CSV_HEADER);
            csv.push('\n');
            for s in &samples {
                csv.push_str(&s.to_csv_line());
                csv.push('\n');
            }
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
                && !pandora_core::mcp::McpEngineSession::is_handshake_or_emergency_request(&req_val)
            {
                let err_body = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": req_val.get("id").cloned().unwrap_or(serde_json::Value::Null),
                    "error": {
                        "code": -32001,
                        "message": "Control locked — supply configured PIN via X-Pandora-Pin header or `--pin <PIN>`"
                    }
                });
                return write_json(&mut stream, 401, &err_body.to_string());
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
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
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
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .cal72_config
                .clone();
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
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
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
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
        ("POST", "/api/bench/config") => {
            #[derive(Deserialize, Default)]
            struct BenchConfigReq {
                calibrator_family: Option<pandora_core::CalibratorFamily>,
                calibrator_endpoint: Option<EndpointConfig>,
                meter_endpoint: Option<EndpointConfig>,
                meter_3458a_enabled: Option<bool>,
                meter_has_opt002: Option<bool>,
                meter_5790a_enabled: Option<bool>,
                meter_5790a_endpoint: Option<EndpointConfig>,
                fluke_5790_model: Option<Fluke5790Model>,
                user_tags: Option<InstrumentUserTags>,
                keep_display_name: Option<pandora_core::InstrumentKeepDisplayFlags>,
                datron_opt_20_acv: Option<bool>,
                datron_opt_30_hv_1000v: Option<bool>,
                datron_opt_40_current: Option<bool>,
                datron_opt_50_resistance: Option<bool>,
                datron_opt_60_current_10a: Option<bool>,
                datron_opt_70_wideband: Option<bool>,
            }
            let Ok(req) = serde_json::from_slice::<BenchConfigReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid bench config JSON"}"#);
            };
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if let Some(fam) = req.calibrator_family {
                    g.apply_calibrator_family_change(fam);
                }
                if let Some(ep) = req.calibrator_endpoint {
                    g.run_config.calibrator_endpoint = ep;
                }
                if let Some(ep) = req.meter_endpoint {
                    g.run_config.meter_endpoint = ep;
                }
                if let Some(v) = req.meter_3458a_enabled {
                    g.run_config.meter_3458a_enabled = v;
                }
                if let Some(v) = req.meter_has_opt002 {
                    g.run_config.meter_has_opt002 = v;
                }
                if let Some(m) = req.fluke_5790_model {
                    g.run_config.fluke_5790_model = m;
                }
                if let Some(en) = req.meter_5790a_enabled {
                    if en {
                        if let Some(ep) = req.meter_5790a_endpoint {
                            g.run_config.meter_5790a_endpoint = Some(ep);
                        } else if g.run_config.meter_5790a_endpoint.is_none() {
                            let is_sim = matches!(
                                g.run_config.calibrator_endpoint,
                                EndpointConfig::Simulated { .. }
                            );
                            g.run_config.meter_5790a_endpoint = Some(if is_sim {
                                EndpointConfig::Simulated {
                                    profile: "Sim5790A".to_string(),
                                    pad: 6,
                                }
                            } else {
                                EndpointConfig::Visa {
                                    resource: "GPIB0::6::INSTR".to_string(),
                                }
                            });
                        }
                    } else {
                        g.run_config.meter_5790a_endpoint = None;
                        g.run_config.use_5790a_for_acv = false;
                        g.run_config.use_5790a_for_aci = false;
                    }
                } else if let Some(ep) = req.meter_5790a_endpoint {
                    g.run_config.meter_5790a_endpoint = Some(ep);
                }
                if let Some(tags) = req.user_tags {
                    g.run_config.user_tags = tags;
                }
                if let Some(kdn) = req.keep_display_name {
                    g.run_config.keep_display_name = kdn;
                }
                if let Some(v) = req.datron_opt_20_acv {
                    g.run_config.datron_opt_20_acv = v;
                }
                if let Some(v) = req.datron_opt_30_hv_1000v {
                    g.run_config.datron_opt_30_hv_1000v = v;
                }
                if let Some(v) = req.datron_opt_40_current {
                    g.run_config.datron_opt_40_current = v;
                }
                if let Some(v) = req.datron_opt_50_resistance {
                    g.run_config.datron_opt_50_resistance = v;
                }
                if let Some(v) = req.datron_opt_60_current_10a {
                    g.run_config.datron_opt_60_current_10a = v;
                }
                if let Some(v) = req.datron_opt_70_wideband {
                    g.run_config.datron_opt_70_wideband = v;
                }
                g.mcp_config_dirty = true;
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/bench/scan-visa") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let _ = channels.cmd_tx.send(EngineCommand::ScanVisaResources);
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/bench/validate") => {
            #[derive(Deserialize)]
            struct ValidateReq {
                target_key: String,
                endpoint: Option<EndpointConfig>,
                identify_display: Option<bool>,
                display_label: Option<String>,
            }
            let Ok(req) = serde_json::from_slice::<ValidateReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid validate JSON"}"#);
            };
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let (kind, ep, lbl, tmo) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let tmo = g.run_config.io_timeout_secs.clamp(2, 30);
                match req.target_key.as_str() {
                    "cal" => {
                        let k = if g.app_flavor == AppFlavor::Datron4708
                            || g.run_config.calibrator_family.is_datron()
                        {
                            pandora_instruments::InstrumentProbeKind::Datron4708
                        } else {
                            pandora_instruments::InstrumentProbeKind::Fluke57xx
                        };
                        let ep = req
                            .endpoint
                            .unwrap_or_else(|| g.run_config.calibrator_endpoint.clone());
                        let lbl = req
                            .identify_display
                            .unwrap_or(false)
                            .then(|| {
                                req.display_label
                                    .unwrap_or_else(|| g.run_config.user_tags.calibrator.clone())
                            })
                            .filter(|s| !s.trim().is_empty());
                        (k, ep, lbl, tmo)
                    }
                    "dmm" => {
                        let ep = req
                            .endpoint
                            .unwrap_or_else(|| g.run_config.meter_endpoint.clone());
                        let lbl = req
                            .identify_display
                            .unwrap_or(false)
                            .then(|| {
                                req.display_label
                                    .unwrap_or_else(|| g.run_config.user_tags.meter_3458a.clone())
                            })
                            .filter(|s| !s.trim().is_empty());
                        (
                            pandora_instruments::InstrumentProbeKind::Hp3458A,
                            ep,
                            lbl,
                            tmo,
                        )
                    }
                    "dmm_5790a" => {
                        let ep = req
                            .endpoint
                            .or_else(|| g.run_config.meter_5790a_endpoint.clone())
                            .unwrap_or_else(|| EndpointConfig::Visa {
                                resource: "GPIB0::6::INSTR".to_string(),
                            });
                        let lbl = req
                            .identify_display
                            .unwrap_or(false)
                            .then(|| {
                                req.display_label
                                    .unwrap_or_else(|| g.run_config.user_tags.meter_5790a.clone())
                            })
                            .filter(|s| !s.trim().is_empty());
                        (
                            pandora_instruments::InstrumentProbeKind::Fluke5790A,
                            ep,
                            lbl,
                            tmo,
                        )
                    }
                    _ => {
                        return write_json(
                            &mut stream,
                            400,
                            r#"{"error":"Unknown target_key (expected cal, dmm, or dmm_5790a)"}"#,
                        );
                    }
                }
            };
            let _ = channels.cmd_tx.send(EngineCommand::ValidateInstrument {
                target_key: req.target_key,
                kind,
                endpoint: ep,
                display_label: lbl,
                timeout_secs: tmo,
            });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/bench/restore-display") => {
            #[derive(Deserialize)]
            struct RestoreReq {
                target_key: String,
                endpoint: Option<EndpointConfig>,
            }
            let Ok(req) = serde_json::from_slice::<RestoreReq>(body_bytes) else {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Invalid restore-display JSON"}"#,
                );
            };
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let (kind, ep, tmo) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let tmo = g.run_config.io_timeout_secs.clamp(2, 30);
                match req.target_key.as_str() {
                    "dmm" => (
                        pandora_instruments::InstrumentProbeKind::Hp3458A,
                        req.endpoint
                            .unwrap_or_else(|| g.run_config.meter_endpoint.clone()),
                        tmo,
                    ),
                    _ => {
                        return write_json(
                            &mut stream,
                            400,
                            r#"{"error":"Display restore is only applicable to display-capable targets (dmm)"}"#,
                        );
                    }
                }
            };
            let _ = channels
                .cmd_tx
                .send(EngineCommand::RestoreInstrumentDisplay {
                    target_key: req.target_key,
                    kind,
                    endpoint: ep,
                    timeout_secs: tmo,
                });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/bench/precheck") => {
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let _ = channels
                .cmd_tx
                .send(EngineCommand::PrecheckBench { config: cfg });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/lab-config") => {
            let Ok(lc) = serde_json::from_slice::<LabConfiguration>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid lab config JSON"}"#);
            };
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.run_config.lab_config = lc;
                g.mcp_config_dirty = true;
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/adjustments/unlock") => {
            #[derive(Deserialize, Default)]
            struct AdjUnlockReq {
                #[serde(default)]
                password: String,
                #[serde(default)]
                lock: bool,
            }
            let Ok(req) = serde_json::from_slice::<AdjUnlockReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid unlock JSON"}"#);
            };
            if !req.lock
                && !constant_time_eq(
                    req.password.as_bytes(),
                    ADJUSTMENT_UNLOCK_PASSWORD.as_bytes(),
                )
            {
                return write_json(
                    &mut stream,
                    403,
                    r#"{"ok":false,"error":"Incorrect adjustment unlock password."}"#,
                );
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let unlocked = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.run_config.adjustments_unlocked = !req.lock;
                g.mcp_config_dirty = true;
                g.run_config.adjustments_unlocked
            };
            let body = serde_json::json!({
                "ok": true,
                "control_seq": seq,
                "adjustments_unlocked": unlocked,
            });
            write_json(&mut stream, 200, &body.to_string())
        }
        ("POST", "/api/service/backup-calibrator") => {
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let _ = channels
                .cmd_tx
                .send(EngineCommand::CaptureCalibratorBackup { config: cfg });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/service/backup-meter") => {
            #[derive(Deserialize, Default)]
            struct MeterBackupReq {
                #[serde(default)]
                include_u132_nvram: bool,
            }
            let req = serde_json::from_slice::<MeterBackupReq>(body_bytes).unwrap_or_default();
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let _ = channels
                .cmd_tx
                .send(EngineCommand::CaptureMeter3458ABackup {
                    config: cfg,
                    include_u132_nvram: req.include_u132_nvram,
                });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/service/reset-range-constants") => {
            #[derive(Deserialize, Default)]
            struct ResetRngReq {
                #[serde(default)]
                confirm: bool,
            }
            let req = serde_json::from_slice::<ResetRngReq>(body_bytes).unwrap_or_default();
            if !req.confirm {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Explicit confirm:true required for FORMAT RNG"}"#,
                );
            }
            let (cfg, unlocked, is_datron) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                (
                    g.run_config.clone(),
                    g.run_config.adjustments_unlocked,
                    g.run_config.calibrator_family.is_datron(),
                )
            };
            if is_datron {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"FORMAT RNG applies to Fluke 57xx calibrators only"}"#,
                );
            }
            if !unlocked {
                return write_json(
                    &mut stream,
                    403,
                    r#"{"error":"Adjustments must be unlocked before running FORMAT RNG"}"#,
                );
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let _ = channels
                .cmd_tx
                .send(EngineCommand::ResetRangeConstants { config: cfg });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/service/manual-query") => {
            #[derive(Deserialize)]
            struct ManualQueryReq {
                #[serde(default)]
                target: String,
                query: String,
            }
            let Ok(req) = serde_json::from_slice::<ManualQueryReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid query JSON"}"#);
            };
            let q_trimmed = req.query.trim().to_string();
            if q_trimmed.is_empty() {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Query string cannot be empty"}"#,
                );
            }
            let cfg = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .clone();
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let target_is_meter = req.target.eq_ignore_ascii_case("meter")
                || req.target.eq_ignore_ascii_case("3458a");
            let _ = channels.cmd_tx.send(EngineCommand::ManualReadOnlyQuery {
                config: cfg,
                target_is_meter,
                query: q_trimmed,
            });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/config/update") => {
            #[derive(Deserialize, Default)]
            struct ConfigUpdateReq {
                operation_mode: Option<OperationMode>,
                calibrator_family: Option<pandora_core::CalibratorFamily>,
                cal_spec_interval: Option<CalInterval>,
                ref_spec_interval: Option<CalInterval>,
                meter_ref_tier: Option<Meter3458ARefTier>,
                meter_ocomp_mode: Option<MeterOcompMode>,
                current_post: Option<CurrentPostChoice>,
                datron_opt_20_acv: Option<bool>,
                datron_opt_30_hv_1000v: Option<bool>,
                datron_opt_40_current: Option<bool>,
                datron_opt_50_resistance: Option<bool>,
                datron_opt_60_current_10a: Option<bool>,
                datron_opt_70_wideband: Option<bool>,
                artifact_10v_pos: Option<f64>,
                artifact_10v_neg: Option<f64>,
                artifact_10k_ohm: Option<f64>,
                artifact_1_ohm: Option<f64>,
                nplc: Option<f64>,
                ac_aperture_secs: Option<f64>,
                readings_per_point: Option<usize>,
                discard_first_readings: Option<usize>,
                allow_hv_above_100v: Option<bool>,
                enabled_functions: Option<Vec<String>>,
                meter_3458a_enabled: Option<bool>,
                meter_5790a_enabled: Option<bool>,
                use_5790a_for_acv: Option<bool>,
                use_5790a_for_aci: Option<bool>,
                keep_source_alive_5790a: Option<bool>,
                fluke_5790_model: Option<Fluke5790Model>,
                meter_5790a_input: Option<Meter5790AInputChoice>,
                meter_5790a_ext_guard: Option<bool>,
                meter_5790a_hires: Option<bool>,
                meter_5790a_dfilt_mode: Option<Meter5790ADfiltMode>,
                meter_5790a_dfilt_restart: Option<Meter5790ADfiltRestart>,
                capture_stage: Option<CaptureStageMode>,
                cable_harness: Option<CableHarnessMode>,
                custom_ref_uncert_ppm: Option<f64>,
                clear_custom_ref_uncert: Option<bool>,
                global_soak_delay_secs: Option<f64>,
                clear_global_soak_delay: Option<bool>,
                samples_to_settle: Option<SamplesToSettleConfig>,
            }
            let Ok(req) = serde_json::from_slice::<ConfigUpdateReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid config JSON"}"#);
            };
            {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let cur_reads = g.run_config.readings_per_point;
                if let Err(msg) = validate_config_update_limits(
                    req.nplc,
                    req.ac_aperture_secs,
                    req.readings_per_point,
                    req.discard_first_readings,
                    cur_reads,
                    if req.clear_custom_ref_uncert == Some(true) {
                        None
                    } else {
                        req.custom_ref_uncert_ppm
                    },
                    if req.clear_global_soak_delay == Some(true) {
                        None
                    } else {
                        req.global_soak_delay_secs
                    },
                    req.samples_to_settle.as_ref(),
                    if g.run_config.adjustments_unlocked {
                        req.artifact_10v_pos
                    } else {
                        None
                    },
                    if g.run_config.adjustments_unlocked {
                        req.artifact_10v_neg
                    } else {
                        None
                    },
                    if g.run_config.adjustments_unlocked {
                        req.artifact_10k_ohm
                    } else {
                        None
                    },
                    if g.run_config.adjustments_unlocked {
                        req.artifact_1_ohm
                    } else {
                        None
                    },
                ) {
                    drop(g);
                    return write_json(
                        &mut stream,
                        400,
                        &serde_json::json!({ "error": msg }).to_string(),
                    );
                }
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if let Some(mode) = req.operation_mode {
                    g.run_config.operation_mode = mode;
                    g.run_config.perform_adjustment = mode.writes_nvm();
                }
                if let Some(fam) = req.calibrator_family {
                    g.apply_calibrator_family_change(fam);
                }
                if let Some(iv) = req.cal_spec_interval {
                    g.run_config.cal_spec_interval = iv;
                }
                if let Some(iv) = req.ref_spec_interval {
                    g.run_config.ref_spec_interval = iv;
                }
                if let Some(tier) = req.meter_ref_tier {
                    g.run_config.meter_ref_tier = tier;
                }
                if let Some(oc) = req.meter_ocomp_mode {
                    g.run_config.meter_ocomp_mode = oc;
                }
                if let Some(cp) = req.current_post {
                    g.run_config.current_post = cp;
                }
                if let Some(v) = req.datron_opt_20_acv {
                    g.run_config.datron_opt_20_acv = v;
                }
                if let Some(v) = req.datron_opt_30_hv_1000v {
                    g.run_config.datron_opt_30_hv_1000v = v;
                }
                if let Some(v) = req.datron_opt_40_current {
                    g.run_config.datron_opt_40_current = v;
                }
                if let Some(v) = req.datron_opt_50_resistance {
                    g.run_config.datron_opt_50_resistance = v;
                }
                if let Some(v) = req.datron_opt_60_current_10a {
                    g.run_config.datron_opt_60_current_10a = v;
                }
                if let Some(v) = req.datron_opt_70_wideband {
                    g.run_config.datron_opt_70_wideband = v;
                }
                if g.run_config.adjustments_unlocked {
                    if let Some(v) = req.artifact_10v_pos.filter(|x| x.is_finite() && *x > 0.0) {
                        g.run_config.artifact_10v_pos = v;
                    }
                    if let Some(v) = req.artifact_10v_neg.filter(|x| x.is_finite() && *x < 0.0) {
                        g.run_config.artifact_10v_neg = v;
                    }
                    if let Some(v) = req.artifact_10k_ohm.filter(|x| x.is_finite() && *x > 0.0) {
                        g.run_config.artifact_10k_ohm = v;
                    }
                    if let Some(v) = req.artifact_1_ohm.filter(|x| x.is_finite() && *x > 0.0) {
                        g.run_config.artifact_1_ohm = v;
                    }
                }
                if let Some(v) = req.nplc {
                    g.run_config.nplc = v;
                }
                if let Some(v) = req.ac_aperture_secs {
                    g.run_config.ac_aperture_secs = v;
                }
                if let Some(v) = req.readings_per_point {
                    g.run_config.readings_per_point = v;
                }
                if let Some(v) = req.discard_first_readings {
                    g.run_config.discard_first_readings = v;
                } else if g.run_config.discard_first_readings >= g.run_config.readings_per_point {
                    g.run_config.discard_first_readings =
                        g.run_config.readings_per_point.saturating_sub(1);
                }
                if let Some(v) = req.allow_hv_above_100v {
                    g.run_config.allow_hv_above_100v = v;
                }
                if let Some(fns) = req.enabled_functions {
                    g.run_config.enabled_functions = fns;
                }
                if let Some(v) = req.meter_3458a_enabled {
                    g.run_config.meter_3458a_enabled = v;
                }
                if let Some(v) = req.use_5790a_for_acv {
                    g.run_config.use_5790a_for_acv = v;
                }
                if let Some(v) = req.use_5790a_for_aci {
                    g.run_config.use_5790a_for_aci = v;
                }
                if let Some(v) = req.keep_source_alive_5790a {
                    g.run_config.keep_source_alive_5790a = v;
                }
                if let Some(m) = req.fluke_5790_model {
                    g.run_config.fluke_5790_model = m;
                }
                if let Some(inp) = req.meter_5790a_input {
                    g.run_config.meter_5790a_input = inp;
                }
                if let Some(v) = req.meter_5790a_ext_guard {
                    g.run_config.meter_5790a_ext_guard = v;
                }
                if let Some(v) = req.meter_5790a_hires {
                    g.run_config.meter_5790a_hires = v;
                }
                if let Some(m) = req.meter_5790a_dfilt_mode {
                    g.run_config.meter_5790a_dfilt_mode = m;
                }
                if let Some(r) = req.meter_5790a_dfilt_restart {
                    g.run_config.meter_5790a_dfilt_restart = r;
                }
                if let Some(st) = req.capture_stage {
                    g.run_config.capture_stage = st;
                }
                if let Some(ch) = req.cable_harness {
                    g.run_config.cable_harness = ch;
                }
                if req.clear_custom_ref_uncert == Some(true) {
                    g.run_config.custom_ref_uncert_ppm = None;
                } else if let Some(u) = req.custom_ref_uncert_ppm {
                    g.run_config.custom_ref_uncert_ppm = Some(u);
                }
                if req.clear_global_soak_delay == Some(true) {
                    g.run_config.global_soak_delay_secs = None;
                } else if let Some(s) = req.global_soak_delay_secs {
                    g.run_config.global_soak_delay_secs = Some(s);
                }
                if let Some(sts) = req.samples_to_settle {
                    g.run_config.samples_to_settle = sts;
                }
                let need_5790a = req.meter_5790a_enabled.unwrap_or(false)
                    || g.run_config.use_5790a_for_acv
                    || g.run_config.use_5790a_for_aci;
                if need_5790a && g.run_config.meter_5790a_endpoint.is_none() {
                    let is_sim = matches!(
                        g.run_config.calibrator_endpoint,
                        pandora_transport::EndpointConfig::Simulated { .. }
                    );
                    g.run_config.meter_5790a_endpoint = Some(if is_sim {
                        pandora_transport::EndpointConfig::Simulated {
                            profile: "Sim5790A".to_string(),
                            pad: 6,
                        }
                    } else {
                        pandora_transport::EndpointConfig::Visa {
                            resource: "GPIB0::6::INSTR".to_string(),
                        }
                    });
                } else if req.meter_5790a_enabled == Some(false)
                    && !g.run_config.use_5790a_for_acv
                    && !g.run_config.use_5790a_for_aci
                {
                    g.run_config.meter_5790a_endpoint = None;
                }
                g.mcp_config_dirty = true;
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/test-points") => {
            #[derive(Deserialize)]
            struct TestPointsReq {
                action: String,
                #[serde(default)]
                index: Option<usize>,
                #[serde(default)]
                from: Option<usize>,
                #[serde(default)]
                to: Option<usize>,
                #[serde(default)]
                point: Option<EditableTestPoint>,
                #[serde(default)]
                points: Option<Vec<EditableTestPoint>>,
                #[serde(default)]
                profile: Option<String>,
            }
            let Ok(req) = serde_json::from_slice::<TestPointsReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid test points JSON"}"#);
            };
            enum PreparedTpOp {
                Replace(Vec<EditableTestPoint>),
                Add(usize, EditableTestPoint),
                Update(usize, EditableTestPoint),
                Delete(usize),
                Move(usize, usize),
                EnableAll,
                DisableHv,
                LoadProfile(Vec<EditableTestPoint>),
            }
            let (seq, count, points_json) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if let Err(err_json) = check_test_points_write_allowed(&g) {
                    drop(g);
                    return write_json(&mut stream, 409, err_json);
                }
                let is_datron = g.run_config.calibrator_family.is_datron();
                let len = g.run_config.custom_points.len();
                let prepared = match req.action.as_str() {
                    "replace" => {
                        let Some(mut pts) = req.points else {
                            drop(g);
                            return write_json(
                                &mut stream,
                                400,
                                r#"{"error":"Missing points array"}"#,
                            );
                        };
                        for pt in &mut pts {
                            if let Err(msg) = validate_editable_test_point(pt) {
                                let body = serde_json::json!({ "error": msg }).to_string();
                                drop(g);
                                return write_json(&mut stream, 400, &body);
                            }
                        }
                        PreparedTpOp::Replace(pts)
                    }
                    "add" => {
                        let mut pt = req.point.unwrap_or_else(|| EditableTestPoint {
                            enabled: true,
                            function: "DCV".to_string(),
                            range_token: if is_datron { "R6" } else { "DC11V" }.to_string(),
                            value: 10.0,
                            unit: "V".to_string(),
                            freq_hz: 0.0,
                            range_lock_from: None,
                            custom_ref_uncert_ppm: None,
                            dmm_range_override: None,
                            samples_override: None,
                            reject_override: None,
                            nplc_override: None,
                            aper_override: None,
                            soak_delay_secs: None,
                            detector_override: Default::default(),
                            max_retries: pandora_core::protocol::default_point_retries(),
                            gate_before: None,
                            wiring_group: None,
                            parallel_triggers: Vec::new(),
                            sense_mode: pandora_core::SenseModeChoice::Auto,
                            mil6010b_override: None,
                            source_footprint_id: None,
                            zero_null_action: Default::default(),
                        });
                        if let Err(msg) = validate_editable_test_point(&mut pt) {
                            let body = serde_json::json!({ "error": msg }).to_string();
                            drop(g);
                            return write_json(&mut stream, 400, &body);
                        }
                        let idx = req.index.map(|i| i.min(len)).unwrap_or(len);
                        PreparedTpOp::Add(idx, pt)
                    }
                    "update" => {
                        let Some(idx) = req.index else {
                            drop(g);
                            return write_json(
                                &mut stream,
                                400,
                                r#"{"error":"Missing row index"}"#,
                            );
                        };
                        let Some(mut pt) = req.point else {
                            drop(g);
                            return write_json(
                                &mut stream,
                                400,
                                r#"{"error":"Missing point object"}"#,
                            );
                        };
                        if let Err(msg) = validate_editable_test_point(&mut pt) {
                            let body = serde_json::json!({ "error": msg }).to_string();
                            drop(g);
                            return write_json(&mut stream, 400, &body);
                        }
                        if idx >= len {
                            drop(g);
                            return write_json(
                                &mut stream,
                                404,
                                r#"{"error":"Row index out of range"}"#,
                            );
                        }
                        PreparedTpOp::Update(idx, pt)
                    }
                    "delete" => {
                        let Some(idx) = req.index else {
                            drop(g);
                            return write_json(
                                &mut stream,
                                400,
                                r#"{"error":"Missing row index"}"#,
                            );
                        };
                        if idx >= len {
                            drop(g);
                            return write_json(
                                &mut stream,
                                404,
                                r#"{"error":"Row index out of range"}"#,
                            );
                        }
                        PreparedTpOp::Delete(idx)
                    }
                    "move" => {
                        let (Some(from), Some(to)) = (req.from, req.to) else {
                            drop(g);
                            return write_json(
                                &mut stream,
                                400,
                                r#"{"error":"Missing from/to indices"}"#,
                            );
                        };
                        if from >= len || to >= len {
                            drop(g);
                            return write_json(
                                &mut stream,
                                404,
                                r#"{"error":"Row index out of range"}"#,
                            );
                        }
                        PreparedTpOp::Move(from, to)
                    }
                    "enable_all" => PreparedTpOp::EnableAll,
                    "disable_hv" => PreparedTpOp::DisableHv,
                    "load_profile" => {
                        let prof = req.profile.as_deref().unwrap_or("service_manual");
                        let fam = g.run_config.calibrator_family;
                        let use_in1 =
                            g.run_config.meter_5790a_input == Meter5790AInputChoice::Input1;
                        let allow_5790a = g.run_config.meter_5790a_endpoint.is_some()
                            || g.run_config.use_5790a_for_acv
                            || g.run_config.use_5790a_for_aci;
                        let dm = if fam == pandora_core::CalibratorFamily::Datron4708 {
                            pandora_instruments::DatronModel::Datron4708
                        } else {
                            pandora_instruments::DatronModel::Datron4808
                        };
                        let has_5725a = g.calibrator_state.as_ref().is_some_and(|c| c.boost_5725a)
                            || g.run_config.current_post
                                == pandora_core::protocol::CurrentPostChoice::Boost5725A;
                        let pts = match prof {
                            "5790a_ac" => {
                                pandora_core::protocol::default_editable_points_for_5790a_ac(
                                    is_datron, fam, has_5725a,
                                )
                            }
                            "5790a_acv" | "fluke_5790a_acv" => {
                                pandora_core::protocol::default_editable_points_for_5790a_acv(
                                    fam, has_5725a, use_in1,
                                )
                            }
                            "dmm_3458a_aligned" => {
                                if is_datron {
                                    pandora_core::protocol::default_editable_points_for_datron_profile(
                                        dm,
                                        pandora_core::datron_specs::DatronSpecInterval::Year1,
                                        VerificationPointProfile::Dmm3458AAligned,
                                        allow_5790a,
                                    )
                                } else {
                                    default_editable_points_for_profile(
                                        VerificationPointProfile::Dmm3458AAligned,
                                    )
                                }
                            }
                            _ => {
                                if is_datron {
                                    pandora_core::protocol::default_editable_points_for_datron_profile(
                                        dm,
                                        pandora_core::datron_specs::DatronSpecInterval::Year1,
                                        VerificationPointProfile::ServiceManual,
                                        allow_5790a,
                                    )
                                } else {
                                    default_editable_points_for_profile(
                                        VerificationPointProfile::ServiceManual,
                                    )
                                }
                            }
                        };
                        PreparedTpOp::LoadProfile(pts)
                    }
                    _ => {
                        drop(g);
                        return write_json(
                            &mut stream,
                            400,
                            r#"{"error":"Unknown test-points action"}"#,
                        );
                    }
                };
                let seq = match g.claim_control_seq(client_seq) {
                    Ok(next) => next,
                    Err(err) => {
                        let body = err.body(g.control_seq);
                        drop(g);
                        return write_json(&mut stream, 409, &body);
                    }
                };
                match prepared {
                    PreparedTpOp::Replace(pts) => {
                        g.run_config.custom_points = pts;
                        g.run_config.point_profile = VerificationPointProfile::CustomTable;
                    }
                    PreparedTpOp::Add(idx, pt) => {
                        g.run_config.custom_points.insert(idx, pt);
                        g.run_config.point_profile = VerificationPointProfile::CustomTable;
                    }
                    PreparedTpOp::Update(idx, pt) => {
                        g.run_config.custom_points[idx] = pt;
                        g.run_config.point_profile = VerificationPointProfile::CustomTable;
                    }
                    PreparedTpOp::Delete(idx) => {
                        g.run_config.custom_points.remove(idx);
                        g.run_config.point_profile = VerificationPointProfile::CustomTable;
                    }
                    PreparedTpOp::Move(from, to) => {
                        let item = g.run_config.custom_points.remove(from);
                        g.run_config.custom_points.insert(to, item);
                        g.run_config.point_profile = VerificationPointProfile::CustomTable;
                    }
                    PreparedTpOp::EnableAll => {
                        for p in &mut g.run_config.custom_points {
                            p.enabled = true;
                        }
                    }
                    PreparedTpOp::DisableHv => {
                        for p in &mut g.run_config.custom_points {
                            if p.unit.eq_ignore_ascii_case("V") && p.value.abs() > 100.0 {
                                p.enabled = false;
                            }
                        }
                    }
                    PreparedTpOp::LoadProfile(pts) => {
                        g.run_config.custom_points = pts;
                        g.run_config.point_profile = VerificationPointProfile::CustomTable;
                    }
                }
                if !is_datron {
                    let prof_copy = g.run_config.point_profile;
                    backfill_missing_custom_point_functions(
                        &mut g.run_config.custom_points,
                        prof_copy,
                    );
                }
                g.mcp_config_dirty = true;
                (
                    seq,
                    g.run_config.custom_points.len(),
                    serde_json::to_value(&g.run_config.custom_points).unwrap_or_default(),
                )
            };
            let body = serde_json::json!({
                "ok": true,
                "control_seq": seq,
                "custom_points_count": count,
                "custom_points": points_json,
            });
            write_json(&mut stream, 200, &body.to_string())
        }
        ("GET", "/api/test-points/export") => {
            let g = shared.read().unwrap_or_else(|e| e.into_inner());
            let spell = export_pps_spell(
                "Pandora Web Protocol",
                &g.run_config,
                &g.run_config.custom_points,
            );
            write_download_response(
                &mut stream,
                "text/plain; charset=utf-8",
                "pandora_protocol.pps",
                spell.as_bytes(),
            )
        }
        ("POST", "/api/test-points/import") => {
            #[derive(Deserialize)]
            struct PpsImportReq {
                spell_text: String,
            }
            let Ok(req) = serde_json::from_slice::<PpsImportReq>(body_bytes) else {
                return write_json(&mut stream, 400, r#"{"error":"Invalid PPS import JSON"}"#);
            };
            let mut spell = match parse_pps_spell(&req.spell_text) {
                Ok(s) => s,
                Err(e) => {
                    let body = serde_json::json!({ "error": e }).to_string();
                    return write_json(&mut stream, 400, &body);
                }
            };
            for pt in &mut spell.points {
                if let Err(msg) = validate_editable_test_point(pt) {
                    let body = serde_json::json!({ "error": msg }).to_string();
                    return write_json(&mut stream, 400, &body);
                }
            }
            let (seq, count) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if let Err(err_json) = check_test_points_write_allowed(&g) {
                    drop(g);
                    return write_json(&mut stream, 409, err_json);
                }
                let seq = match g.claim_control_seq(client_seq) {
                    Ok(next) => next,
                    Err(err) => {
                        let body = err.body(g.control_seq);
                        drop(g);
                        return write_json(&mut stream, 409, &body);
                    }
                };
                g.run_config.custom_points = spell.points;
                g.run_config.point_profile = VerificationPointProfile::CustomTable;
                if let Some(cpre) = spell.calibrator_pre_commands {
                    g.run_config.pre_run_calibrator_cmds = cpre;
                }
                if let Some(mpre) = spell.meter_3458a_pre_commands {
                    g.run_config.pre_run_meter_cmds = mpre;
                }
                if !g.run_config.calibrator_family.is_datron() {
                    let prof_copy = g.run_config.point_profile;
                    backfill_missing_custom_point_functions(
                        &mut g.run_config.custom_points,
                        prof_copy,
                    );
                }
                g.mcp_config_dirty = true;
                (seq, g.run_config.custom_points.len())
            };
            let body = serde_json::json!({
                "ok": true,
                "control_seq": seq,
                "custom_points_count": count,
            });
            write_json(&mut stream, 200, &body.to_string())
        }
        ("POST", "/api/campaign/start") => {
            #[derive(Deserialize, Default)]
            struct CampaignStartReq {
                operation_mode: Option<OperationMode>,
            }
            let req = serde_json::from_slice::<CampaignStartReq>(body_bytes).unwrap_or_default();
            {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                if let Err(reason) = g.run_config.validate_unique_endpoints() {
                    let err = serde_json::json!({"ok": false, "error": reason});
                    return write_json(&mut stream, 400, &err.to_string());
                }
                let eff_mode = req.operation_mode.unwrap_or(g.run_config.operation_mode);
                if eff_mode.writes_nvm() && !g.run_config.adjustments_unlocked {
                    return write_json(
                        &mut stream,
                        403,
                        r#"{"ok":false,"error":"Adjustments are locked — enter the adjustment unlock password first"}"#,
                    );
                }
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let (cfg, phases) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                let eff_mode = req.operation_mode.unwrap_or(g.run_config.operation_mode);
                g.run_config.operation_mode = eff_mode;
                g.run_config.perform_adjustment = eff_mode.writes_nvm();
                g.mcp_config_dirty = true;
                g.campaign_paused = false;
                let phases = match eff_mode {
                    OperationMode::BasicCalibration
                    | OperationMode::ExtendedCalibration
                    | OperationMode::DisciplinedCalibration
                    | OperationMode::QuickCheck => {
                        vec![CalibrationPhase::PerformanceVerification]
                    }
                    OperationMode::ArtifactAdjustment57xx => {
                        vec![CalibrationPhase::ExternalArtifactCal]
                    }
                    OperationMode::FullRangeAdjustment57xx => vec![
                        CalibrationPhase::ZeroCalibration,
                        CalibrationPhase::RangeAdjustment,
                    ],
                    OperationMode::ArtifactAdjustment3458A => {
                        vec![CalibrationPhase::Meter3458AArtifactCal]
                    }
                };
                g.phase_status = (None, format!("Starting {}", eff_mode.title()), 0.0, true);
                (g.run_config.clone(), phases)
            };
            let _ = channels.cmd_tx.send(EngineCommand::StartCampaign {
                config: cfg,
                phases,
            });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/campaign/pause") => {
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let next_paused = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.campaign_paused = !g.campaign_paused;
                g.campaign_paused
            };
            channels.set_paused(next_paused);
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/ac-flatness/config") => {
            let Ok(sw) = serde_json::from_slice::<pandora_core::AcFlatnessSweepConfig>(body_bytes)
            else {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Invalid AC flatness config JSON"}"#,
                );
            };
            if sw.is_wideband() && sw.ref_meter != LinearityRefMeter::Fluke5790A {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Wideband (WBV) sweep requires Fluke 5790A/B reference meter"}"#,
                );
            }
            let is_datron = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                g.app_flavor == AppFlavor::Datron4708 || g.run_config.calibrator_family.is_datron()
            };
            if let Err(msg) = validate_ac_flatness_config(&sw, is_datron) {
                return write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": msg }).to_string(),
                );
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if sw.is_wideband() {
                    let mut wbv = sw;
                    wbv.meter_5790a_input = pandora_core::Meter5790AInputChoice::Wbnd;
                    g.wbv_config = wbv;
                    g.web_wbv_dirty = true;
                } else {
                    g.ac_flatness_config = sw;
                    g.web_ac_flatness_dirty = true;
                }
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/ac-flatness/start") => {
            let sweep_opt =
                serde_json::from_slice::<pandora_core::AcFlatnessSweepConfig>(body_bytes).ok();
            if let Some(ref sw) = sweep_opt {
                if sw.is_wideband() && sw.ref_meter != LinearityRefMeter::Fluke5790A {
                    return write_json(
                        &mut stream,
                        400,
                        r#"{"error":"Wideband (WBV) sweep requires Fluke 5790A/B reference meter"}"#,
                    );
                }
                let is_datron = {
                    let g = shared.read().unwrap_or_else(|e| e.into_inner());
                    g.app_flavor == AppFlavor::Datron4708
                        || g.run_config.calibrator_family.is_datron()
                };
                if let Err(msg) = validate_ac_flatness_config(sw, is_datron) {
                    return write_json(
                        &mut stream,
                        400,
                        &serde_json::json!({ "error": msg }).to_string(),
                    );
                }
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let (cfg, sweep) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                let mut sw = sweep_opt.unwrap_or_else(|| g.ac_flatness_config.clone());
                if sw.is_wideband() {
                    sw.meter_5790a_input = pandora_core::Meter5790AInputChoice::Wbnd;
                    g.wbv_config = sw.clone();
                    if sw.keep_data_on_reruns {
                        g.wbv_rerun_base_len = g.wbv_records.len();
                    } else {
                        g.wbv_records.clear();
                        g.wbv_rerun_base_len = 0;
                    }
                    g.wbv_running = true;
                    g.web_wbv_dirty = true;
                } else {
                    g.ac_flatness_config = sw.clone();
                    if sw.keep_data_on_reruns {
                        g.ac_flatness_rerun_base_len = g.ac_flatness_records.len();
                    } else {
                        g.ac_flatness_records.clear();
                        g.ac_flatness_rerun_base_len = 0;
                    }
                    g.ac_flatness_running = true;
                    g.web_ac_flatness_dirty = true;
                }
                g.campaign_paused = false;
                g.phase_status = (None, "Starting AC Flatness Sweep".into(), 0.0, true);
                (g.run_config.clone(), sw)
            };
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.ac_flatness_running = false;
                g.wbv_running = false;
                g.phase_status = (None, "Idle".into(), 1.0, false);
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let _ = channels
                .cmd_tx
                .send(EngineCommand::StartAcFlatnessSweep { config: cfg, sweep });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/ac-flatness/clear") => {
            #[derive(Deserialize, Default)]
            struct ClearFlatReq {
                #[serde(default)]
                wbv: bool,
            }
            let req = serde_json::from_slice::<ClearFlatReq>(body_bytes).unwrap_or_default();
            {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                if g.ac_flatness_running || g.wbv_running || g.phase_status.3 {
                    return write_json(
                        &mut stream,
                        409,
                        r#"{"error":"Cannot clear sweep data while a sweep is running"}"#,
                    );
                }
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if req.wbv {
                    g.wbv_records.clear();
                    g.wbv_rerun_base_len = 0;
                    g.web_wbv_dirty = true;
                } else {
                    g.ac_flatness_records.clear();
                    g.ac_flatness_rerun_base_len = 0;
                    g.web_ac_flatness_dirty = true;
                }
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("GET", "/api/ac-flatness/export") => {
            let qs = raw_path.split_once('?').map(|(_, q)| q).unwrap_or("");
            let fmt = query_param(qs, "format").unwrap_or_else(|| "csv".to_string());
            let is_wbv = query_param(qs, "wbv").as_deref() == Some("1");
            let (sweep, records, cal_id, mtr_id) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let sw = if is_wbv {
                    g.wbv_config.clone()
                } else {
                    g.ac_flatness_config.clone()
                };
                let recs = if is_wbv {
                    g.wbv_records.clone()
                } else {
                    g.ac_flatness_records.clone()
                };
                let cid = format_web_calibrator_id(&g);
                let mid = format_web_meter_id(&g, sw.ref_meter == LinearityRefMeter::Fluke5790A);
                (sw, recs, cid, mid)
            };
            if records.is_empty() {
                return write_json(
                    &mut stream,
                    404,
                    r#"{"error":"No AC Flatness records to export"}"#,
                );
            }
            let pfx = if is_wbv {
                "wbv_flatness"
            } else {
                "ac_flatness"
            };
            match fmt.to_ascii_lowercase().as_str() {
                "csv" | "dsv" => {
                    let is_dsv = fmt.eq_ignore_ascii_case("dsv");
                    let ext = if is_dsv { "dsv" } else { "csv" };
                    let fname = format!("{pfx}_{}.{ext}", sanitize_slot_id(&sweep.range_token));
                    let mime = if is_dsv {
                        "text/plain; charset=utf-8"
                    } else {
                        "text/csv; charset=utf-8"
                    };
                    serve_temp_file_download(&mut stream, mime, &fname, ext, |p| {
                        export_ac_flatness_records(&records, p, is_dsv).map_err(|e| e.to_string())
                    })
                }
                "pdf" => {
                    let fname = format!("{pfx}_{}.pdf", sanitize_slot_id(&sweep.range_token));
                    serve_temp_file_download(&mut stream, "application/pdf", &fname, "pdf", |p| {
                        write_ac_flatness_pdf_report(&sweep, &records, &cal_id, &mtr_id, p)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    })
                }
                _ => write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Unsupported export format (use csv, dsv, or pdf)"}"#,
                ),
            }
        }
        ("POST", "/api/linearity/config") => {
            let Ok(sw) = serde_json::from_slice::<LinearitySweepConfig>(body_bytes) else {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Invalid linearity config JSON"}"#,
                );
            };
            let is_datron = shared
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .run_config
                .calibrator_family
                .is_datron();
            if let Err(msg) = validate_linearity_config(&sw, is_datron) {
                return write_json(
                    &mut stream,
                    400,
                    &serde_json::json!({ "error": msg }).to_string(),
                );
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.linearity_config = sw;
                g.web_linearity_dirty = true;
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/linearity/start") => {
            let sweep_opt = serde_json::from_slice::<LinearitySweepConfig>(body_bytes).ok();
            if let Some(ref sw) = sweep_opt {
                let is_datron = shared
                    .read()
                    .unwrap_or_else(|e| e.into_inner())
                    .run_config
                    .calibrator_family
                    .is_datron();
                if let Err(msg) = validate_linearity_config(sw, is_datron) {
                    return write_json(
                        &mut stream,
                        400,
                        &serde_json::json!({ "error": msg }).to_string(),
                    );
                }
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let (cfg, sweep) = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                let sw = sweep_opt.unwrap_or_else(|| g.linearity_config.clone());
                g.linearity_config = sw.clone();
                if sw.keep_data_on_reruns {
                    g.linearity_rerun_base_len = g.linearity_records.len();
                } else {
                    g.linearity_records.clear();
                    g.linearity_rerun_base_len = 0;
                }
                g.linearity_running = true;
                g.web_linearity_dirty = true;
                g.campaign_paused = false;
                g.phase_status = (None, "Starting Linearity Sweep".into(), 0.0, true);
                (g.run_config.clone(), sw)
            };
            if let Err(reason) = cfg.validate_unique_endpoints() {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.linearity_running = false;
                g.phase_status = (None, "Idle".into(), 1.0, false);
                let err = serde_json::json!({"ok": false, "error": reason});
                return write_json(&mut stream, 400, &err.to_string());
            }
            let _ = channels
                .cmd_tx
                .send(EngineCommand::StartLinearitySweep { config: cfg, sweep });
            write_ok_with_seq(&mut stream, seq)
        }
        ("POST", "/api/linearity/clear") => {
            {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                if g.linearity_running || g.phase_status.3 {
                    return write_json(
                        &mut stream,
                        409,
                        r#"{"error":"Cannot clear linearity data while a sweep is running"}"#,
                    );
                }
            }
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                g.linearity_records.clear();
                g.linearity_rerun_base_len = 0;
                g.web_linearity_dirty = true;
            }
            write_ok_with_seq(&mut stream, seq)
        }
        ("GET", "/api/linearity/export") => {
            let qs = raw_path.split_once('?').map(|(_, q)| q).unwrap_or("");
            let fmt = query_param(qs, "format").unwrap_or_else(|| "csv".to_string());
            let (sweep, records, cal_id, mtr_id) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let sw = g.linearity_config.clone();
                let recs = g.linearity_records.clone();
                let cid = format_web_calibrator_id(&g);
                let mid = format_web_meter_id(&g, sw.ref_meter == LinearityRefMeter::Fluke5790A);
                (sw, recs, cid, mid)
            };
            if records.is_empty() {
                return write_json(
                    &mut stream,
                    404,
                    r#"{"error":"No Linearity records to export"}"#,
                );
            }
            match fmt.to_ascii_lowercase().as_str() {
                "csv" | "dsv" => {
                    let is_dsv = fmt.eq_ignore_ascii_case("dsv");
                    let ext = if is_dsv { "dsv" } else { "csv" };
                    let fname = format!(
                        "linearity_{}_{}.{ext}",
                        sanitize_slot_id(&sweep.function),
                        sanitize_slot_id(&sweep.range_token)
                    );
                    let mime = if is_dsv {
                        "text/plain; charset=utf-8"
                    } else {
                        "text/csv; charset=utf-8"
                    };
                    serve_temp_file_download(&mut stream, mime, &fname, ext, |p| {
                        export_linearity_records(&records, p, is_dsv).map_err(|e| e.to_string())
                    })
                }
                "pdf" => {
                    let fname = format!(
                        "linearity_{}_{}.pdf",
                        sanitize_slot_id(&sweep.function),
                        sanitize_slot_id(&sweep.range_token)
                    );
                    serve_temp_file_download(&mut stream, "application/pdf", &fname, "pdf", |p| {
                        write_linearity_pdf_report(&sweep, &records, &cal_id, &mtr_id, p)
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    })
                }
                _ => write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Unsupported export format (use csv, dsv, or pdf)"}"#,
                ),
            }
        }
        ("GET", "/api/results/export") => {
            let qs = raw_path.split_once('?').map(|(_, q)| q).unwrap_or("");
            let fmt = query_param(qs, "format").unwrap_or_else(|| "csv".to_string());
            let stage = match query_param(qs, "stage").as_deref() {
                Some("as_returned") => CertificateStage::AsReturned,
                _ => CertificateStage::AsFound,
            };
            let summary_only = query_param(qs, "kind").as_deref() == Some("summary");
            let (results, cfg, cal_id, mtr_id) = {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                let mut c = g.run_config.clone();
                if c.lab_env_summary.is_none() {
                    c.lab_env_summary =
                        pandora_core::LabEnvSummary::from_results(&g.completed_results);
                }
                let cid = format_web_calibrator_id(&g);
                let mid = format_web_meter_id(&g, false);
                (g.completed_results.clone(), c, cid, mid)
            };
            if results.is_empty() {
                return write_json(
                    &mut stream,
                    404,
                    r#"{"error":"No completed calibration results to export"}"#,
                );
            }
            match fmt.to_ascii_lowercase().as_str() {
                "csv" => serve_temp_file_download(
                    &mut stream,
                    "text/csv; charset=utf-8",
                    "pandora_results.csv",
                    "csv",
                    |p| export_results_csv(&results, p).map_err(|e| e.to_string()),
                ),
                "json" => serve_temp_file_download(
                    &mut stream,
                    "application/json; charset=utf-8",
                    "pandora_results.json",
                    "json",
                    |p| {
                        export_results_json_with_plans(&results, &cfg, &[], p)
                            .map_err(|e| e.to_string())
                    },
                ),
                "pdf" => {
                    let fname = if stage == CertificateStage::AsReturned {
                        "pandora_certificate_as_returned.pdf"
                    } else {
                        "pandora_certificate_as_found.pdf"
                    };
                    serve_temp_file_download(&mut stream, "application/pdf", fname, "pdf", |p| {
                        if summary_only {
                            generate_stage_pdf_report_summary(
                                &results, &cfg, &cal_id, &mtr_id, stage, p,
                            )
                        } else {
                            generate_stage_pdf_report(&results, &cfg, &cal_id, &mtr_id, stage, p)
                        }
                        .map_err(|e| e.to_string())
                    })
                }
                _ => write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Unsupported export format (use csv, json, or pdf)"}"#,
                ),
            }
        }
        ("POST", "/api/results/import") => {
            #[derive(Deserialize)]
            struct ResultsImportReq {
                json_text: String,
                #[serde(default)]
                append: bool,
            }
            let Ok(req) = serde_json::from_slice::<ResultsImportReq>(body_bytes) else {
                return write_json(
                    &mut stream,
                    400,
                    r#"{"error":"Invalid results import JSON"}"#,
                );
            };
            {
                let g = shared.read().unwrap_or_else(|e| e.into_inner());
                if g.phase_status.3 {
                    return write_json(
                        &mut stream,
                        409,
                        r#"{"error":"Cannot import results while a run is active"}"#,
                    );
                }
            }
            let rand_suffix = &generate_session_token()[..16];
            let tmp_path =
                std::env::temp_dir().join(format!("pandora_results_imp_{rand_suffix}.json"));
            if let Err(e) = std::fs::write(&tmp_path, req.json_text.as_bytes()) {
                return write_json(&mut stream, 500, &format!(r#"{{"error":"{e}"}}"#));
            }
            let loaded = load_calibration_results_file_upgraded(&tmp_path);
            let _ = std::fs::remove_file(&tmp_path);
            let (dataset, _) = match loaded {
                Ok(v) => v,
                Err(e) => {
                    let body = serde_json::json!({ "error": e }).to_string();
                    return write_json(&mut stream, 400, &body);
                }
            };
            let Some(seq) = claim_seq_or_reject(&mut stream, shared, client_seq)? else {
                return Ok(());
            };
            let total = {
                let mut g = shared.write().unwrap_or_else(|e| e.into_inner());
                if !req.append {
                    g.completed_results = dataset.results;
                } else {
                    g.completed_results.extend(dataset.results);
                }
                for (i, r) in g.completed_results.iter_mut().enumerate() {
                    r.index = i;
                }
                g.completed_results_epoch = g.completed_results_epoch.wrapping_add(1).max(1);
                g.web_results_dirty = true;
                g.completed_results.len()
            };
            let body = serde_json::json!({
                "ok": true,
                "control_seq": seq,
                "completed_results_total": total,
            });
            write_json(&mut stream, 200, &body.to_string())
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
                let is_hv_gate = matches!(
                    g.pending_gate.as_ref().map(|(_, gate)| gate),
                    Some(OperatorGate::ConfirmHighVoltage { .. })
                );
                if is_hv_gate && matches!(dec, GateDecision::Proceed) {
                    g.run_config.allow_hv_above_100v = true;
                    g.mcp_config_dirty = true;
                }
                if let Some(h_mode) = req.cable_harness {
                    g.run_config.cable_harness = h_mode;
                    g.mcp_config_dirty = true;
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
                if matches!(
                    g.app_flavor,
                    AppFlavor::Calibration | AppFlavor::Cal57xx | AppFlavor::Datron4708
                ) {
                    g.completed_results.clear();
                    g.completed_results_epoch = g.completed_results_epoch.wrapping_add(1).max(1);
                    g.ac_flatness_records.clear();
                    g.wbv_records.clear();
                    g.linearity_records.clear();
                    g.web_results_dirty = true;
                    g.web_ac_flatness_dirty = true;
                    g.web_wbv_dirty = true;
                    g.web_linearity_dirty = true;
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
                    let bin = flavor.bin_name();
                    let _ = channels.cmd_tx.send(EngineCommand::ExportCsvJson {
                        results: prior_results,
                        csv_path: arch_dir.join(format!("{bin}_archived_{ts}.csv")),
                        json_path: arch_dir.join(format!("{bin}_archived_{ts}.json")),
                        config: None,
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

fn check_test_points_write_allowed(g: &SharedWebSnapshot) -> Result<(), &'static str> {
    if g.phase_status.3 || g.ac_flatness_running || g.wbv_running || g.linearity_running {
        return Err(
            r#"{"error":"Cannot modify test points while a campaign or sweep is running"}"#,
        );
    }
    if g.run_config.operation_mode.writes_nvm() && !g.run_config.adjustments_unlocked {
        return Err(r#"{"error":"Adjustment write lock active — unlock adjustments first"}"#);
    }
    Ok(())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn bus_dir_label(dir: pandora_transport::BusDirection) -> &'static str {
    match dir {
        pandora_transport::BusDirection::Tx => "TX",
        pandora_transport::BusDirection::Rx => "RX",
        pandora_transport::BusDirection::Spoll => "SPOLL",
        pandora_transport::BusDirection::Clear => "CLR",
        pandora_transport::BusDirection::Local => "GTL",
        pandora_transport::BusDirection::AddrSwitch => "ADDR",
        pandora_transport::BusDirection::GateRefused => "GATE",
        pandora_transport::BusDirection::Error => "ERR",
    }
}

fn bus_event_to_json(b: &BusEvent) -> serde_json::Value {
    serde_json::json!({
        "seq": b.seq,
        "timestamp_utc": b.timestamp.to_rfc3339(),
        "target": b.target,
        "direction": bus_dir_label(b.direction),
        "payload": b.payload,
        "backend": b.backend,
        "elapsed_us": b.elapsed_us,
    })
}

fn query_param(qs: &str, key: &str) -> Option<String> {
    for kv in qs.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == key {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn decode_url_component(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
                if let Some(val) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(val);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn validate_editable_test_point(pt: &mut EditableTestPoint) -> Result<(), String> {
    let fn_up = pt.function.trim().to_ascii_uppercase();
    if !matches!(
        fn_up.as_str(),
        "DCV" | "ACV" | "OHM" | "OHM2W" | "DCI" | "ACI" | "WBV" | "GATE"
    ) {
        return Err(format!("Unsupported test point function '{fn_up}'"));
    }
    pt.function = fn_up;
    if !pt.value.is_finite()
        || !pt.freq_hz.is_finite()
        || !(0.0..=30_000_000.0).contains(&pt.freq_hz)
    {
        return Err(
            "Setpoint value must be finite and frequency must be in 0..=30,000,000 Hz".to_string(),
        );
    }
    if pt.is_gate_row() {
        pt.range_token = "GATE".to_string();
        pt.unit.clear();
        pt.value = 0.0;
        pt.freq_hz = 0.0;
        let msg = pt
            .gate_before
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Verify wiring / safety connections before continuing")
            .to_string();
        pt.gate_before = Some(msg);
        pt.max_retries = 0;
        return Ok(());
    }
    pt.range_token = pt.range_token.trim().to_string();
    if pt.range_token.is_empty() {
        pt.range_token = "AUTO".to_string();
    }
    pt.unit = pt.unit.trim().to_string();
    if pt.unit.is_empty() {
        pt.unit = match pt.function.as_str() {
            "OHM" | "OHM2W" => "OHM",
            "DCI" | "ACI" => "A",
            _ => "V",
        }
        .to_string();
    }
    if let Some(nplc) = pt.nplc_override {
        if !nplc.is_finite() || !(crate::limits::NPLC_MIN..=crate::limits::NPLC_MAX).contains(&nplc)
        {
            return Err(format!(
                "nplc_override must be in {}..={}",
                crate::limits::NPLC_MIN,
                crate::limits::NPLC_MAX
            ));
        }
    }
    if let Some(aper) = pt.aper_override {
        if !aper.is_finite() || !(5.0e-7..=1.0).contains(&aper) {
            return Err("aper_override must be in 5e-7..=1.0 s".to_string());
        }
    }
    if let Some(soak) = pt.soak_delay_secs {
        if !soak.is_finite() || !(0.0..=600.0).contains(&soak) {
            return Err("soak_delay_secs must be in 0.0..=600.0 s".to_string());
        }
    }
    if let Some(u) = pt.custom_ref_uncert_ppm {
        if !u.is_finite() || !(0.05..=50_000.0).contains(&u) {
            return Err("custom_ref_uncert_ppm must be in 0.05..=50000.0 ppm".to_string());
        }
    }
    if let Some(samples) = pt.samples_override {
        if !(crate::limits::READINGS_PER_POINT_MIN..=crate::limits::READINGS_PER_POINT_MAX)
            .contains(&samples)
        {
            return Err(format!(
                "samples_override must be in {}..={}",
                crate::limits::READINGS_PER_POINT_MIN,
                crate::limits::READINGS_PER_POINT_MAX
            ));
        }
        if let Some(rej) = pt.reject_override {
            if rej >= samples {
                return Err("reject_override must be less than samples_override".to_string());
            }
        }
    }
    if pt.max_retries > MAX_POINT_RETRIES {
        return Err(format!("max_retries must be in 0..={MAX_POINT_RETRIES}"));
    }
    Ok(())
}

fn validate_samples_to_settle(sts: &SamplesToSettleConfig) -> Result<(), String> {
    if !(pandora_core::MIN_SAMPLES_TO_SETTLE_WINDOW..=pandora_core::MAX_SAMPLES_TO_SETTLE_WINDOW)
        .contains(&sts.window_samples)
    {
        return Err(format!(
            "samples_to_settle.window_samples must be in {}..={}",
            pandora_core::MIN_SAMPLES_TO_SETTLE_WINDOW,
            pandora_core::MAX_SAMPLES_TO_SETTLE_WINDOW
        ));
    }
    if let Some(thr) = sts.threshold_ppm {
        if !thr.is_finite() || !(0.0..=100_000.0).contains(&thr) {
            return Err(
                "samples_to_settle.threshold_ppm must be in 0.0..=100000.0 ppm".to_string(),
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_config_update_limits(
    nplc: Option<f64>,
    ac_aperture_secs: Option<f64>,
    readings_per_point: Option<usize>,
    discard_first_readings: Option<usize>,
    current_readings_per_point: usize,
    custom_ref_uncert_ppm: Option<f64>,
    global_soak_delay_secs: Option<f64>,
    samples_to_settle: Option<&SamplesToSettleConfig>,
    artifact_10v_pos: Option<f64>,
    artifact_10v_neg: Option<f64>,
    artifact_10k_ohm: Option<f64>,
    artifact_1_ohm: Option<f64>,
) -> Result<(), String> {
    if let Some(v) = nplc {
        if !v.is_finite() || !(crate::limits::NPLC_MIN..=crate::limits::NPLC_MAX).contains(&v) {
            return Err(format!(
                "nplc must be in {}..={}",
                crate::limits::NPLC_MIN,
                crate::limits::NPLC_MAX
            ));
        }
    }
    if let Some(v) = ac_aperture_secs {
        if !v.is_finite() || !(5.0e-7..=1.0).contains(&v) {
            return Err("ac_aperture_secs must be in 5e-7..=1.0 s".to_string());
        }
    }
    if let Some(v) = readings_per_point {
        if !(crate::limits::READINGS_PER_POINT_MIN..=crate::limits::READINGS_PER_POINT_MAX)
            .contains(&v)
        {
            return Err(format!(
                "readings_per_point must be in {}..={}",
                crate::limits::READINGS_PER_POINT_MIN,
                crate::limits::READINGS_PER_POINT_MAX
            ));
        }
    }
    let eff_reads = readings_per_point.unwrap_or(current_readings_per_point);
    if let Some(v) = discard_first_readings {
        if v >= eff_reads {
            return Err(format!(
                "discard_first_readings ({v}) must be less than readings_per_point ({eff_reads})"
            ));
        }
    }
    if let Some(v) = custom_ref_uncert_ppm {
        if !v.is_finite() || !(0.05..=50_000.0).contains(&v) {
            return Err("custom_ref_uncert_ppm must be in 0.05..=50000.0 ppm".to_string());
        }
    }
    if let Some(v) = global_soak_delay_secs {
        if !v.is_finite() || !(0.0..=600.0).contains(&v) {
            return Err("global_soak_delay_secs must be in 0.0..=600.0 s".to_string());
        }
    }
    if let Some(sts) = samples_to_settle {
        validate_samples_to_settle(sts)?;
    }
    if let Some(v) = artifact_10v_pos {
        if !v.is_finite()
            || !(crate::limits::ARTIFACT_10V_MIN..=crate::limits::ARTIFACT_10V_MAX).contains(&v)
        {
            return Err(format!(
                "artifact_10v_pos must be in {}..={} V",
                crate::limits::ARTIFACT_10V_MIN,
                crate::limits::ARTIFACT_10V_MAX
            ));
        }
    }
    if let Some(v) = artifact_10v_neg {
        if !v.is_finite()
            || !(-crate::limits::ARTIFACT_10V_MAX..=-crate::limits::ARTIFACT_10V_MIN).contains(&v)
        {
            return Err(format!(
                "artifact_10v_neg must be in {}..={} V",
                -crate::limits::ARTIFACT_10V_MAX,
                -crate::limits::ARTIFACT_10V_MIN
            ));
        }
    }
    if let Some(v) = artifact_10k_ohm {
        if !v.is_finite()
            || !(crate::limits::ARTIFACT_10K_OHM_MIN..=crate::limits::ARTIFACT_10K_OHM_MAX)
                .contains(&v)
        {
            return Err(format!(
                "artifact_10k_ohm must be in {}..={} ohm",
                crate::limits::ARTIFACT_10K_OHM_MIN,
                crate::limits::ARTIFACT_10K_OHM_MAX
            ));
        }
    }
    if let Some(v) = artifact_1_ohm {
        if !v.is_finite() || !(0.5..=1.5).contains(&v) {
            return Err("artifact_1_ohm must be in 0.5..=1.5 ohm".to_string());
        }
    }
    Ok(())
}

fn validate_ac_flatness_config(
    sw: &pandora_core::AcFlatnessSweepConfig,
    is_datron: bool,
) -> Result<(), String> {
    let is_wbv = sw.is_wideband();
    let max_amp = if is_wbv {
        if is_datron {
            10.0
        } else {
            3.5
        }
    } else if sw.function.eq_ignore_ascii_case("ACI") {
        2.2
    } else if sw.ref_meter == LinearityRefMeter::Fluke5790A {
        1000.0
    } else {
        700.0
    };
    let max_freq_hz = if is_wbv { 30_000_000.0 } else { 1_200_000.0 };
    for (name, val) in [
        ("amp_start", sw.amp_start),
        ("amp_stop", sw.amp_stop),
        ("amp_step", sw.amp_step),
        ("ref_amp", sw.ref_amp),
    ] {
        if !val.is_finite() || !(1e-5..=max_amp).contains(&val) {
            return Err(format!("{name} must be in 1e-5..={max_amp}"));
        }
    }
    for (name, val) in [
        ("freq_start_hz", sw.freq_start_hz),
        ("freq_stop_hz", sw.freq_stop_hz),
        ("ref_freq_hz", sw.ref_freq_hz),
    ] {
        if !val.is_finite() || !(10.0..=max_freq_hz).contains(&val) {
            return Err(format!("{name} must be in 10.0..={max_freq_hz} Hz"));
        }
    }
    if !sw.freq_step_hz.is_finite() || !(1.0..=max_freq_hz).contains(&sw.freq_step_hz) {
        return Err(format!("freq_step_hz must be in 1.0..={max_freq_hz} Hz"));
    }
    if !(2..=200).contains(&sw.freq_log_points) {
        return Err("freq_log_points must be in 2..=200".to_string());
    }
    if !sw.soak_secs.is_finite() || !(0.0..=600.0).contains(&sw.soak_secs) {
        return Err("soak_secs must be in 0.0..=600.0 s".to_string());
    }
    if !(1..=100_000).contains(&sw.samples_per_step) {
        return Err("samples_per_step must be in 1..=100000".to_string());
    }
    if sw.reject_first_samples >= sw.samples_per_step {
        return Err("reject_first_samples must be less than samples_per_step".to_string());
    }
    if !sw.nplc.is_finite()
        || !(crate::limits::NPLC_MIN..=crate::limits::NPLC_MAX).contains(&sw.nplc)
    {
        return Err(format!(
            "nplc must be in {}..={}",
            crate::limits::NPLC_MIN,
            crate::limits::NPLC_MAX
        ));
    }
    if !sw.ac_aperture_secs.is_finite() || !(5.0e-7..=1.0).contains(&sw.ac_aperture_secs) {
        return Err("ac_aperture_secs must be in 5e-7..=1.0 s".to_string());
    }
    validate_samples_to_settle(&sw.samples_to_settle)?;
    Ok(())
}

fn validate_linearity_config(sw: &LinearitySweepConfig, is_datron: bool) -> Result<(), String> {
    let pct_limit = if is_datron { 199.999 } else { 110.0 };
    if !sw.full_scale_value.is_finite() || sw.full_scale_value <= 0.0 {
        return Err("full_scale_value must be finite and > 0".to_string());
    }
    if !sw.freq_hz.is_finite() || !(0.0..=30_000_000.0).contains(&sw.freq_hz) {
        return Err("freq_hz must be in 0.0..=30000000.0 Hz".to_string());
    }
    for (name, val) in [
        ("start_pct_fs", sw.start_pct_fs),
        ("stop_pct_fs", sw.stop_pct_fs),
    ] {
        if !val.is_finite() || !(-pct_limit..=pct_limit).contains(&val) {
            return Err(format!("{name} must be in -{pct_limit}..={pct_limit} % FS"));
        }
    }
    if !(3..=401).contains(&sw.step_count) {
        return Err("step_count must be in 3..=401".to_string());
    }
    if !sw.soak_secs.is_finite() || !(0.0..=600.0).contains(&sw.soak_secs) {
        return Err("soak_secs must be in 0.0..=600.0 s".to_string());
    }
    if !sw.nplc.is_finite()
        || !(crate::limits::NPLC_MIN..=crate::limits::NPLC_MAX).contains(&sw.nplc)
    {
        return Err(format!(
            "nplc must be in {}..={}",
            crate::limits::NPLC_MIN,
            crate::limits::NPLC_MAX
        ));
    }
    if !(crate::limits::READINGS_PER_POINT_MIN..=crate::limits::READINGS_PER_POINT_MAX)
        .contains(&sw.samples_per_step)
    {
        return Err(format!(
            "samples_per_step must be in {}..={}",
            crate::limits::READINGS_PER_POINT_MIN,
            crate::limits::READINGS_PER_POINT_MAX
        ));
    }
    if sw.reject_first_samples >= sw.samples_per_step {
        return Err("reject_first_samples must be less than samples_per_step".to_string());
    }
    validate_samples_to_settle(&sw.samples_to_settle)?;
    Ok(())
}

fn format_web_calibrator_id(g: &SharedWebSnapshot) -> String {
    let base = if let Some(ref c) = g.calibrator_state {
        format!(
            "{} SN {} (FW {})",
            pandora_core::model_display_str(c.model),
            c.serial,
            c.firmware
        )
    } else {
        g.run_config.calibrator_family.label().to_string()
    };
    let tag = g.run_config.user_tags.calibrator.trim();
    if tag.is_empty() {
        base
    } else {
        format!("{base} [{tag}]")
    }
}

fn format_web_meter_id(g: &SharedWebSnapshot, prefer_5790a: bool) -> String {
    let use_5790a =
        prefer_5790a || (!g.run_config.meter_3458a_enabled && g.meter_5790a_state.is_some());
    if use_5790a {
        let base = g
            .meter_5790a_state
            .as_ref()
            .map(|m| {
                let model = m.model.trim();
                if model
                    .get(..5)
                    .is_some_and(|p| p.eq_ignore_ascii_case("fluke"))
                {
                    let rest = model[5..].trim_start_matches([' ', '-', '_']);
                    if rest.is_empty() {
                        format!("Fluke SN {}", m.serial)
                    } else {
                        format!("Fluke {rest} SN {}", m.serial)
                    }
                } else {
                    format!("Fluke {model} SN {}", m.serial)
                }
            })
            .unwrap_or_else(|| "Fluke 5790A AC Measurement Standard".to_string());
        let tag = g.run_config.user_tags.meter_5790a.trim();
        if tag.is_empty() {
            base
        } else {
            format!("{base} [{tag}]")
        }
    } else {
        let base = g
            .meter_state
            .as_ref()
            .map(|m| m.id_string.clone())
            .unwrap_or_else(|| "HP 3458A Reference DMM".to_string());
        let tag = g.run_config.user_tags.meter_3458a.trim();
        if tag.is_empty() {
            base
        } else {
            format!("{base} [{tag}]")
        }
    }
}

fn serve_temp_file_download<F>(
    stream: &mut TcpStream,
    content_type: &str,
    filename: &str,
    ext: &str,
    writer: F,
) -> std::io::Result<()>
where
    F: FnOnce(&std::path::Path) -> Result<(), String>,
{
    let suffix = &generate_session_token()[..16];
    let tmp = std::env::temp_dir().join(format!(
        "pandora_web_exp_{}_{}.{ext}",
        std::process::id(),
        suffix
    ));
    let res = writer(&tmp).and_then(|()| std::fs::read(&tmp).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&tmp);
    match res {
        Ok(bytes) => write_download_response(stream, content_type, filename, &bytes),
        Err(e) => {
            let body = serde_json::json!({ "error": e }).to_string();
            write_json(stream, 500, &body)
        }
    }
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

    fn raw_http_call_bytes(
        addr: &str,
        method: &str,
        path: &str,
        token: Option<&str>,
        body: &str,
    ) -> (u16, Vec<u8>) {
        let mut stream = TcpStream::connect(addr).expect("connect to test web server");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .expect("set read timeout");
        let hdr = token
            .map(|t| format!("X-Pandora-Token: {t}\r\n"))
            .unwrap_or_default();
        let req = format!(
            "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n{hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(req.as_bytes()).expect("write request");
        let mut resp = Vec::new();
        stream.read_to_end(&mut resp).expect("read response");
        let pos = resp
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("HTTP CRLF split");
        let hdrs = String::from_utf8_lossy(&resp[..pos]);
        let status_line = hdrs.lines().next().unwrap_or("");
        let code = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (code, resp[pos + 4..].to_vec())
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
        let mut raw_resp = Vec::new();
        stream.read_to_end(&mut raw_resp).expect("read response");
        let resp = String::from_utf8_lossy(&raw_resp);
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
        // Default port 6380, auto-start OFF by default on launch, and no PIN set by default
        assert!(!sec.enabled);
        assert_eq!(sec.bind_addr, "0.0.0.0:6380");
        assert!(!sec.has_pin());
        assert!(!sec.is_using_default_pin());
        assert!(sec.verify_pin(""));

        sec.reset_default_pin();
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
    fn non_loopback_bind_allowed_with_unset_or_default_pin() {
        let (channels, _cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Study3458a,
            true,
        )));

        // As installed (no PIN): 0.0.0.0 bind succeeds and state/control routes work without sign-in
        assert!(!shared.read().unwrap().security.has_pin());
        let mut srv = spawn_web_server("0.0.0.0:0", shared.clone(), channels.clone())
            .expect("0.0.0.0 bind with unset PIN must succeed");
        let port = srv
            .bound_addr
            .rsplit_once(':')
            .expect("bound port")
            .1
            .to_string();
        let local_addr = format!("127.0.0.1:{port}");
        let (c_state, st_json) = raw_http_call(&local_addr, "GET", "/api/state", None, "");
        assert_eq!(c_state, 200);
        assert!(st_json.contains(r#""pin_required":false"#));
        srv.stop();

        // Factory PIN (901) also allows 0.0.0.0 bind, and enforces PIN on state/control routes
        shared.write().unwrap().security.reset_default_pin();
        let mut srv2 = spawn_web_server("0.0.0.0:0", shared.clone(), channels)
            .expect("0.0.0.0 bind with factory PIN must succeed");
        let port2 = srv2
            .bound_addr
            .rsplit_once(':')
            .expect("bound port")
            .1
            .to_string();
        let local_addr2 = format!("127.0.0.1:{port2}");
        let (c_unauth, _) = raw_http_call(&local_addr2, "GET", "/api/state", None, "");
        assert_eq!(c_unauth, 401, "configured PIN must lock /api/state");
        let (c_emg, _) = raw_http_call(&local_addr2, "POST", "/api/emergency-standby", None, "{}");
        assert_eq!(c_emg, 200, "emergency standby remains PIN-free");
        srv2.stop();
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
    fn post_mcp_http_enforces_pin_on_state_and_control_tools_and_allows_standby() {
        let (channels, cmd_rx, _ev_tx) = EngineChannels::dummy();
        let shared = Arc::new(RwLock::new(SharedWebSnapshot::new(
            AppFlavor::Cal57xx,
            true,
        )));
        shared.write().unwrap().security.set_pin("7391");

        let mut srv = spawn_web_server("127.0.0.1:0", shared, channels).expect("spawn web server");
        let url = format!("http://{}/mcp", srv.bound_addr);

        let post_mcp = |pin: Option<&str>, body: serde_json::Value| -> (u16, serde_json::Value) {
            let mut req = ureq::post(&url).set("Content-Type", "application/json");
            if let Some(p) = pin {
                req = req.set("X-Pandora-Pin", p);
            }
            match req.send_string(&body.to_string()) {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.into_string().unwrap();
                    (status, serde_json::from_str(&text).unwrap())
                }
                Err(ureq::Error::Status(status, resp)) => {
                    let text = resp.into_string().unwrap();
                    (status, serde_json::from_str(&text).unwrap())
                }
                Err(e) => panic!("unexpected HTTP transport error: {e}"),
            }
        };

        // 1. Protocol handshake (`initialize`) succeeds WITHOUT PIN!
        let (status, init_resp) = post_mcp(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": "2024-11-05" }
            }),
        );
        assert_eq!(status, 200);
        assert_eq!(
            init_resp["result"]["serverInfo"]["name"],
            serde_json::json!("Pandora-57xx")
        );

        // 2. Every state-reading MCP tool WITHOUT PIN returns HTTP 401 and JSON-RPC -32001!
        for (idx, tool) in [
            "pandora_get_status",
            "pandora_get_results",
            "pandora_get_bus_events",
            "pandora_cal72_get_slots",
        ]
        .iter()
        .enumerate()
        {
            let (st, resp) = post_mcp(
                None,
                serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": 10 + idx,
                    "method": "tools/call",
                    "params": { "name": tool, "arguments": {} }
                }),
            );
            assert_eq!(st, 401, "expected HTTP 401 for unauthenticated {tool}");
            assert_eq!(
                resp["error"]["code"],
                serde_json::json!(-32001),
                "expected JSON-RPC -32001 for unauthenticated {tool}"
            );
        }

        // 3. Mutating tool `pandora_configure_endpoint` WITHOUT PIN returns HTTP 401 + -32001!
        let (st, locked_resp) = post_mcp(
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
        assert_eq!(st, 401);
        assert_eq!(locked_resp["error"]["code"], serde_json::json!(-32001));

        // 4. State-reading AND mutating tools WITH `X-Pandora-Pin: 7391` succeed with HTTP 200!
        let (st, status_authed) = post_mcp(
            Some("7391"),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 40,
                "method": "tools/call",
                "params": { "name": "pandora_get_status", "arguments": {} }
            }),
        );
        assert_eq!(st, 200);
        assert_eq!(status_authed["result"]["isError"], serde_json::json!(false));

        let (st, unlocked_resp) = post_mcp(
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
        assert_eq!(st, 200);
        assert_eq!(unlocked_resp["result"]["isError"], serde_json::json!(false));

        // 5. `pandora_emergency_standby` ALWAYS succeeds even without PIN!
        let (st, stby_resp) = post_mcp(
            None,
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": { "name": "pandora_emergency_standby", "arguments": {} }
            }),
        );
        assert_eq!(st, 200);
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
    fn shared_web_snapshot_bounds_bus_and_activity_logs_over_long_sessions() {
        let mut snapshot = SharedWebSnapshot::new(AppFlavor::Study3458a, true);
        let total_bus = MAX_RETAINED_BUS_EVENTS + 2_000;
        for i in 0..total_bus {
            snapshot.apply_engine_event(&EngineEvent::Bus(BusEvent {
                seq: i as u64,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "HP3458A".to_string(),
                direction: pandora_transport::BusDirection::Tx,
                payload: format!("CAL? {}", (i % 253) + 1),
                eoi: true,
                stb: None,
                elapsed_us: 10,
            }));
        }
        assert_eq!(snapshot.bus_events.len(), MAX_RETAINED_BUS_EVENTS);
        assert_eq!(snapshot.bus_events_seq, total_bus as u64);
        assert_eq!(
            snapshot.bus_events.front().unwrap().seq,
            (total_bus - 1) as u64
        );

        let total_logs = MAX_RETAINED_ACTIVITY_LOG + 1_000;
        for i in 0..total_logs {
            snapshot.apply_engine_event(&EngineEvent::Log {
                timestamp: Utc::now(),
                level: LogLevel::Info,
                message: format!("Poll log {i}"),
            });
        }
        assert_eq!(snapshot.activity_log.len(), MAX_RETAINED_ACTIVITY_LOG);
        assert_eq!(snapshot.activity_log_seq, total_logs as u64);
        assert_eq!(
            snapshot.activity_log.front().unwrap().2,
            format!("Poll log {}", total_logs - 1)
        );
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

    #[test]
    fn api_state_and_io_log_do_not_truncate_at_100_bus_events() {
        let (mut srv, shared, _recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            for i in 0..220 {
                g.apply_engine_event(&EngineEvent::Bus(BusEvent {
                    seq: i as u64,
                    timestamp: Utc::now(),
                    backend: "sim".to_string(),
                    target: if i % 2 == 0 {
                        "FL5720A".to_string()
                    } else {
                        "HP3458A".to_string()
                    },
                    direction: pandora_transport::BusDirection::Tx,
                    payload: format!("CMD_{i:03}"),
                    eoi: true,
                    stb: None,
                    elapsed_us: 12,
                }));
            }
        }

        // Unbounded /api/state returns all 220 events (must NOT truncate at 100)
        let (code, body) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(code, 200);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["bus_events_total"], 220);
        assert_eq!(v["bus_events_seq"], 220);
        assert_eq!(v["bus_events_delta"], false);
        let tail = v["bus_events_tail"].as_array().unwrap();
        assert_eq!(tail.len(), 220);
        assert_eq!(tail[0][2], "CMD_219");
        assert_eq!(tail[219][2], "CMD_000");

        // Incremental ?io_seq=220 returns 0 events, and new event returns 1 delta
        let (code2, body2) = raw_http_call(&addr, "GET", "/api/state?io_seq=220", None, "");
        assert_eq!(code2, 200);
        let v2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["bus_events_delta"], true);
        assert_eq!(v2["bus_events_tail"].as_array().unwrap().len(), 0);
        {
            let mut g = shared.write().unwrap();
            g.apply_engine_event(&EngineEvent::Bus(BusEvent {
                seq: 220,
                timestamp: Utc::now(),
                backend: "sim".to_string(),
                target: "FL5720A".to_string(),
                direction: pandora_transport::BusDirection::Rx,
                payload: "CMD_220".to_string(),
                eoi: true,
                stb: None,
                elapsed_us: 15,
            }));
        }
        let (code3, body3) = raw_http_call(&addr, "GET", "/api/state?io_seq=220", None, "");
        assert_eq!(code3, 200);
        let v3: serde_json::Value = serde_json::from_str(&body3).unwrap();
        assert_eq!(v3["bus_events_delta"], true);
        assert_eq!(v3["bus_events_seq"], 221);
        let delta = v3["bus_events_tail"].as_array().unwrap();
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0][2], "CMD_220");

        // Dedicated /api/io-log supports unbounded default as well as ?io_limit, ?io_offset, ?q=
        let (c_io, b_io) = raw_http_call(&addr, "GET", "/api/io-log", None, "");
        assert_eq!(c_io, 200);
        let vio: serde_json::Value = serde_json::from_str(&b_io).unwrap();
        assert_eq!(vio["total"], 221);
        assert_eq!(vio["entries"].as_array().unwrap().len(), 221);

        let (c_filt, b_filt) =
            raw_http_call(&addr, "GET", "/api/io-log?q=CMD_15&io_limit=5", None, "");
        assert_eq!(c_filt, 200);
        let vfilt: serde_json::Value = serde_json::from_str(&b_filt).unwrap();
        assert_eq!(vfilt["matched"], 10);
        assert_eq!(vfilt["entries"].as_array().unwrap().len(), 5);

        // /api/io-log/export returns full chronological log
        let (c_exp, b_exp) = raw_http_call(&addr, "GET", "/api/io-log/export", None, "");
        assert_eq!(c_exp, 200);
        assert!(b_exp.contains("CMD_000") && b_exp.contains("CMD_220"));

        srv.stop();
    }

    #[test]
    fn test_points_editor_api_round_trip_adds_updates_deletes_and_enforces_locks() {
        let (mut srv, shared, _recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        shared.write().unwrap().app_flavor = AppFlavor::Cal57xx;

        let initial_len = shared.read().unwrap().run_config.custom_points.len();
        assert!(initial_len > 0);

        // 1. Add a new test point
        let add_body = serde_json::json!({
            "action": "add",
            "index": 0,
            "point": {
                "enabled": true,
                "function": "ACV",
                "range_token": "AC22V",
                "value": 10.0,
                "unit": "V",
                "freq_hz": 1000.0,
                "detector_override": "fluke5790_a",
                "soak_delay_secs": 3.5,
                "custom_ref_uncert_ppm": 12.0
            }
        })
        .to_string();
        let (c_add, b_add) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(seq_of(&shared)),
            &add_body,
        );
        assert_eq!(c_add, 200, "{b_add}");
        {
            let g = shared.read().unwrap();
            assert_eq!(g.run_config.custom_points.len(), initial_len + 1);
            assert_eq!(g.run_config.custom_points[0].function, "ACV");
            assert!((g.run_config.custom_points[0].freq_hz - 1000.0).abs() < 1e-9);
            assert!(g.mcp_config_dirty);
        }

        // 2. Update row 0
        let upd_body = serde_json::json!({
            "action": "update",
            "index": 0,
            "point": {
                "enabled": false,
                "function": "DCV",
                "range_token": "DC11V",
                "value": 5.0,
                "unit": "V",
                "freq_hz": 0.0,
                "detector_override": "auto",
                "nplc_override": 20.0
            }
        })
        .to_string();
        let (c_upd, b_upd) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(seq_of(&shared)),
            &upd_body,
        );
        assert_eq!(c_upd, 200, "{b_upd}");
        {
            let g = shared.read().unwrap();
            let p0 = &g.run_config.custom_points[0];
            assert!(!p0.enabled);
            assert_eq!(p0.function, "DCV");
            assert!((p0.value - 5.0).abs() < 1e-9);
            assert_eq!(p0.nplc_override, Some(20.0));
        }

        // 3. Delete row 0
        let (c_del, b_del) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(seq_of(&shared)),
            r#"{"action":"delete","index":0}"#,
        );
        assert_eq!(c_del, 200, "{b_del}");
        assert_eq!(
            shared.read().unwrap().run_config.custom_points.len(),
            initial_len
        );

        // 4. Write-lock check while campaign/sweep is running -> 409 Conflict
        shared.write().unwrap().phase_status.3 = true;
        let (c_lock, b_lock) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(seq_of(&shared)),
            r#"{"action":"enable_all"}"#,
        );
        assert_eq!(c_lock, 409, "{b_lock}");
        assert!(b_lock.contains("running"));
        shared.write().unwrap().phase_status.3 = false;

        // 5. Export & re-import .pps spell round-trip
        let (c_pps_exp, pps_text) =
            raw_http_call(&addr, "GET", "/api/test-points/export", None, "");
        assert_eq!(c_pps_exp, 200);
        assert!(pps_text.contains("DCV"));
        let imp_payload = serde_json::json!({ "spell_text": pps_text }).to_string();
        let (c_pps_imp, b_pps_imp) = raw_http_call_seq(
            &addr,
            "/api/test-points/import",
            None,
            Some(seq_of(&shared)),
            &imp_payload,
        );
        assert_eq!(c_pps_imp, 200, "{b_pps_imp}");

        srv.stop();
    }

    #[test]
    fn web_ui_html_setup_canvas_stores_base_height_without_compounding_dpr() {
        let start = WEB_UI_HTML
            .find("function setupCanvas(id)")
            .expect("setupCanvas(id) must exist in web_ui.html");
        let end = WEB_UI_HTML[start..]
            .find("\nfunction ")
            .map(|rel| start + rel)
            .unwrap_or(WEB_UI_HTML.len());
        let body = &WEB_UI_HTML[start..end];
        assert!(
            body.contains("dataset.baseHeight"),
            "setupCanvas must cache logical height in cv.dataset.baseHeight: {body}"
        );
        assert!(
            body.contains("cv.style.height"),
            "setupCanvas must preserve CSS logical height via cv.style.height: {body}"
        );
        assert!(
            !body.contains("parseInt(cv.getAttribute('height')"),
            "setupCanvas must NOT re-parse cv.getAttribute('height') after scaling cv.height: {body}"
        );
        assert!(
            !WEB_UI_HTML.contains("Latest 100 Bus Frames"),
            "web_ui.html must not advertise 100-frame I/O truncation"
        );
    }

    #[test]
    fn config_update_and_exports_cover_5790a_parity_results_ac_flatness_and_linearity() {
        let (mut srv, shared, recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        // 1. Calibration Settings + 5790A / keep-source-alive parity update
        let cfg_payload = serde_json::json!({
            "nplc": 20.0,
            "ac_aperture_secs": 0.05,
            "use_5790a_for_acv": true,
            "use_5790a_for_aci": true,
            "keep_source_alive_5790a": true,
            "fluke_5790_model": "fluke5790_b",
            "meter_5790a_input": "input2",
            "meter_5790a_ext_guard": true,
            "meter_5790a_hires": true,
            "meter_5790a_dfilt_mode": "medium",
            "meter_5790a_dfilt_restart": "fine",
            "capture_stage": "as_returned",
            "cable_harness": "hexahose6_wire_guard",
            "samples_to_settle": { "enabled": true, "window_samples": 8, "threshold_ppm": 0.25 }
        })
        .to_string();
        let (c_cfg, b_cfg) = raw_http_call_seq(
            &addr,
            "/api/config/update",
            None,
            Some(seq_of(&shared)),
            &cfg_payload,
        );
        assert_eq!(c_cfg, 200, "{b_cfg}");
        let (_, st_raw) = raw_http_call(&addr, "GET", "/api/state", None, "");
        let st_val: serde_json::Value = serde_json::from_str(&st_raw).unwrap();
        assert_eq!(st_val["run_config"]["use_5790a_for_acv"], true);
        assert_eq!(st_val["run_config"]["keep_source_alive_5790a"], true);
        assert_eq!(st_val["run_config"]["meter_5790a_input"], "input2");
        assert_eq!(st_val["run_config"]["meter_5790a_dfilt_mode"], "medium");
        assert_eq!(st_val["run_config"]["capture_stage"], "as_returned");
        assert_eq!(st_val["run_config"]["meter_5790a_enabled"], true);

        // 2. Seed Results, AC Flatness, and Linearity records and verify CSV + PDF exports
        {
            let mut g = shared.write().unwrap();
            let stats = pandora_core::SampleBurstStats::compute_with_discard(
                10.0,
                vec![10.00001; 8],
                2,
                Some(1.0),
            );
            g.completed_results.push(RangePointResult {
                index: 0,
                completed_at: Utc::now(),
                phase: CalibrationPhase::PerformanceVerification,
                function: "DCV".into(),
                range_token: "DC11V".into(),
                point_label: "DCV 10 V".into(),
                nominal_setpoint: Some(10.0),
                nominal: 10.0,
                unit: "V".into(),
                freq_hz: 0.0,
                measured_freq_hz: None,
                spec_ppm: 10.0,
                ref_uncert_ppm: Some(1.5),
                tur: Some(6.6),
                pre_stats: stats,
                post_stats: None,
                applied_adjustment: None,
                pre_grade: pandora_core::SpecGrade::Pass,
                post_grade: None,
                pct_of_spec_pre: 10.0,
                pct_of_spec_post: None,
                notes: String::new(),
                spec_source: "UNCERT?".into(),
                skipped_reason: None,
                env_temp_c: Some(23.1),
                env_rh_pct: Some(45.0),
                env_pressure_hpa: Some(1013.0),
                env_temp_std_c: None,
                env_rh_std_pct: None,
                env_pressure_std_hpa: None,
                env_sample_count: 0,
                env_temp_samples_c: Vec::new(),
                env_rh_samples_pct: Vec::new(),
                env_pressure_samples_hpa: Vec::new(),
                annotation: None,
                dmm_range_label: None,
                run_id: None,
                attempt: None,
                capture_stage: None,
                units_basis: None,
                readback_source: None,
                instrument_roles: None,
                post_run_id: None,
                post_attempt: None,
                superseded_post: Vec::new(),
                point_id: String::new(),
                readback_at: None,
                failed_attempts: Vec::new(),
                env_age_secs: None,
                capture_context: None,
                disciplined_audit: None,
                zero_null_offset: None,
            });
            g.ac_flatness_records
                .push(pandora_core::AcFlatnessPointRecord {
                    point_index: 0,
                    amp_index: 0,
                    freq_index: 0,
                    completed_at: Utc::now(),
                    function: "ACV".into(),
                    range_token: "AC2_2V".into(),
                    programmed_amplitude: 1.0,
                    unit: "V".into(),
                    programmed_freq_hz: 1000.0,
                    measured_freq_hz: Some(1000.0),
                    measured_mean: 1.00001,
                    measured_median: 1.00001,
                    abs_error: 1e-5,
                    error_ppm: 10.0,
                    error_pct: 0.001,
                    error_db: 0.000087,
                    flatness_vs_ref_ppm: Some(0.0),
                    stdev_ppm: 1.2,
                    ref_uncert_ppm: Some(15.0),
                    uut_spec_ppm: Some(45.0),
                    pct_of_spec: Some(22.2),
                    kept_samples: 8,
                    discarded_samples: 2,
                    meter_temp_c: None,
                    env_temp_c: Some(23.1),
                    env_rh_pct: Some(45.0),
                    env_pressure_hpa: Some(1013.0),
                    raw_readings: Vec::new(),
                    discarded_readings: Vec::new(),
                    is_reference_point: true,
                    annotation: None,
                    tur: None,
                    grade: None,
                    spec_source: None,
                    capture_context: None,
                });
            g.linearity_records.push(LinearityPointRecord {
                step_index: 0,
                sweep_order_index: 0,
                completed_at: Utc::now(),
                function: "DCV".into(),
                range_token: "DC11V".into(),
                pct_full_scale: 50.0,
                nominal: 5.0,
                unit: "V".into(),
                freq_hz: 0.0,
                measured_mean: 5.000001,
                measured_median: 5.000001,
                raw_error_ppm_fs: 0.1,
                inl_residual_ppm_fs: 0.05,
                stdev_ppm_fs: 0.02,
                kept_samples: 12,
                discarded_samples: 4,
                meter_temp_c: Some(36.0),
                env_temp_c: Some(23.1),
                env_rh_pct: Some(45.0),
                env_pressure_hpa: Some(1013.0),
                aux_readings: Vec::new(),
                raw_readings: Vec::new(),
                discarded_readings: Vec::new(),
                annotation: None,
                spec_ppm: None,
                ref_uncert_ppm: None,
                tur: None,
                pct_of_spec: None,
                grade: None,
                spec_source: None,
                capture_context: None,
            });
        }

        for path in [
            "/api/results/export?format=csv",
            "/api/results/export?format=json",
            "/api/ac-flatness/export?format=csv",
            "/api/linearity/export?format=csv",
        ] {
            let (c, b) = raw_http_call_bytes(&addr, "GET", path, None, "");
            assert_eq!(c, 200, "GET {path}");
            assert!(!b.is_empty(), "empty body for {path}");
        }
        for pdf_path in [
            "/api/results/export?format=pdf&stage=as_found",
            "/api/ac-flatness/export?format=pdf",
            "/api/linearity/export?format=pdf",
        ] {
            let (c, b) = raw_http_call_bytes(&addr, "GET", pdf_path, None, "");
            assert_eq!(c, 200, "GET {pdf_path}");
            assert!(
                b.starts_with(b"%PDF-"),
                "expected PDF header from {pdf_path}"
            );
        }

        // 3. Starting AC Flatness with keep_data_on_reruns=true must preserve prior records
        let mut flat_cfg = shared.read().unwrap().ac_flatness_config.clone();
        flat_cfg.keep_data_on_reruns = true;
        flat_cfg.keep_source_live = true;
        let flat_body = serde_json::to_string(&flat_cfg).unwrap();
        let (c_fs, _) = raw_http_call_seq(
            &addr,
            "/api/ac-flatness/start",
            None,
            Some(seq_of(&shared)),
            &flat_body,
        );
        assert_eq!(c_fs, 200);
        assert_eq!(shared.read().unwrap().ac_flatness_records.len(), 1);
        assert!(shared.read().unwrap().ac_flatness_config.keep_source_live);
        assert!(matches!(
            recv(1000).unwrap(),
            EngineCommand::StartAcFlatnessSweep { .. }
        ));

        srv.stop();
    }

    #[test]
    fn test_points_import_enforces_active_run_and_nvm_write_locks_and_backfills() {
        let (mut srv, shared, _recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        shared.write().unwrap().app_flavor = AppFlavor::Cal57xx;

        let (_, pps_text) = raw_http_call(&addr, "GET", "/api/test-points/export", None, "");
        let imp_payload = serde_json::json!({ "spell_text": pps_text }).to_string();

        // 1. Active AC flatness / WBV / linearity sweep locks both /api/test-points and /import
        shared.write().unwrap().ac_flatness_running = true;
        let (c_acf_tp, _) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(seq_of(&shared)),
            r#"{"action":"enable_all"}"#,
        );
        assert_eq!(c_acf_tp, 409);
        let (c_acf_imp, _) = raw_http_call_seq(
            &addr,
            "/api/test-points/import",
            None,
            Some(seq_of(&shared)),
            &imp_payload,
        );
        assert_eq!(c_acf_imp, 409);
        shared.write().unwrap().ac_flatness_running = false;

        shared.write().unwrap().linearity_running = true;
        let (c_lin_imp, _) = raw_http_call_seq(
            &addr,
            "/api/test-points/import",
            None,
            Some(seq_of(&shared)),
            &imp_payload,
        );
        assert_eq!(c_lin_imp, 409);
        shared.write().unwrap().linearity_running = false;

        // 2. NVM write lock without adjustment unlock blocks /import
        {
            let mut g = shared.write().unwrap();
            g.run_config.operation_mode = pandora_core::OperationMode::FullRangeAdjustment57xx;
            g.run_config.adjustments_unlocked = false;
        }
        let (c_nvm, b_nvm) = raw_http_call_seq(
            &addr,
            "/api/test-points/import",
            None,
            Some(seq_of(&shared)),
            &imp_payload,
        );
        assert_eq!(c_nvm, 409, "{b_nvm}");
        assert!(b_nvm.contains("Adjustment write lock"));

        // 3. When unlocked and !is_datron, partial .pps import backfills missing functions
        shared.write().unwrap().run_config.adjustments_unlocked = true;
        let partial_spell = {
            let g = shared.read().unwrap();
            export_pps_spell("Partial", &g.run_config, &g.run_config.custom_points[..1])
        };
        let partial_body = serde_json::json!({ "spell_text": partial_spell }).to_string();
        let (c_ok, b_ok) = raw_http_call_seq(
            &addr,
            "/api/test-points/import",
            None,
            Some(seq_of(&shared)),
            &partial_body,
        );
        assert_eq!(c_ok, 200, "{b_ok}");
        {
            let g = shared.read().unwrap();
            assert!(g.mcp_config_dirty);
            assert!(
                g.run_config
                    .custom_points
                    .iter()
                    .any(|p| p.function == "OHM2W"),
                "partial import should backfill missing standard functions"
            );
        }

        srv.stop();
    }

    #[test]
    fn sweep_results_and_gate_harness_endpoints_mark_dirty_flags() {
        let (mut srv, shared, _recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        let flat_cfg = shared.read().unwrap().ac_flatness_config.clone();
        let (c1, _) = raw_http_call_seq(
            &addr,
            "/api/ac-flatness/config",
            None,
            Some(seq_of(&shared)),
            &serde_json::to_string(&flat_cfg).unwrap(),
        );
        assert_eq!(c1, 200);
        assert!(shared.read().unwrap().web_ac_flatness_dirty);

        let lin_cfg = shared.read().unwrap().linearity_config.clone();
        let (c2, _) = raw_http_call_seq(
            &addr,
            "/api/linearity/config",
            None,
            Some(seq_of(&shared)),
            &serde_json::to_string(&lin_cfg).unwrap(),
        );
        assert_eq!(c2, 200);
        assert!(shared.read().unwrap().web_linearity_dirty);

        {
            let mut g = shared.write().unwrap();
            g.pending_gate = Some((
                42,
                pandora_core::OperatorGate::WiringChange {
                    group: pandora_core::WiringGroup::OpenTerminals,
                    title: "Connect leads".into(),
                    instructions: "Connect leads".into(),
                },
            ));
            g.mcp_config_dirty = false;
        }
        let (c3, b3) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            None,
            Some(seq_of(&shared)),
            r#"{"gate_id":42,"decision":"proceed","cable_harness":"hexahose6_wire_guard"}"#,
        );
        assert_eq!(c3, 200, "{b3}");
        {
            let g = shared.read().unwrap();
            assert_eq!(
                g.run_config.cable_harness,
                pandora_core::CableHarnessMode::Hexahose6WireGuard
            );
            assert!(g.mcp_config_dirty);
        }

        srv.stop();
    }

    fn mk_flat_rec(
        func: &str,
        idx: usize,
        freq_hz: f64,
        err_ppm: f64,
    ) -> pandora_core::AcFlatnessPointRecord {
        pandora_core::AcFlatnessPointRecord {
            point_index: idx,
            amp_index: 0,
            freq_index: idx,
            completed_at: Utc::now(),
            function: func.to_string(),
            range_token: "AUTO".to_string(),
            programmed_amplitude: 1.0,
            unit: "V".to_string(),
            programmed_freq_hz: freq_hz,
            measured_freq_hz: Some(freq_hz),
            measured_mean: 1.0 * (1.0 + err_ppm * 1e-6),
            measured_median: 1.0 * (1.0 + err_ppm * 1e-6),
            abs_error: err_ppm * 1e-6,
            error_ppm: err_ppm,
            error_pct: err_ppm * 1e-4,
            error_db: 0.0,
            flatness_vs_ref_ppm: Some(err_ppm),
            stdev_ppm: 0.1,
            ref_uncert_ppm: Some(1.0),
            uut_spec_ppm: Some(50.0),
            pct_of_spec: Some(err_ppm.abs() / 50.0 * 100.0),
            kept_samples: 5,
            discarded_samples: 1,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            is_reference_point: idx == 0,
            annotation: None,
            tur: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        }
    }

    fn mk_lin_rec(idx: usize, pct_fs: f64) -> LinearityPointRecord {
        LinearityPointRecord {
            step_index: idx,
            sweep_order_index: idx,
            completed_at: Utc::now(),
            function: "DCV".to_string(),
            range_token: "DC11V".to_string(),
            pct_full_scale: pct_fs,
            nominal: 10.0 * pct_fs / 100.0,
            unit: "V".to_string(),
            freq_hz: 0.0,
            measured_mean: 10.0 * pct_fs / 100.0,
            measured_median: 10.0 * pct_fs / 100.0,
            raw_error_ppm_fs: 0.5,
            inl_residual_ppm_fs: 0.0,
            stdev_ppm_fs: 0.05,
            kept_samples: 16,
            discarded_samples: 4,
            meter_temp_c: None,
            env_temp_c: None,
            env_rh_pct: None,
            env_pressure_hpa: None,
            aux_readings: Vec::new(),
            raw_readings: Vec::new(),
            discarded_readings: Vec::new(),
            annotation: None,
            spec_ppm: None,
            ref_uncert_ppm: None,
            tur: None,
            pct_of_spec: None,
            grade: None,
            spec_source: None,
            capture_context: None,
        }
    }

    #[test]
    fn keep_data_on_reruns_preserves_prior_records_on_sweep_completion() {
        let (mut srv, shared, _recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        {
            let mut g = shared.write().unwrap();
            g.ac_flatness_records = vec![mk_flat_rec("ACV", 0, 1000.0, 1.0)];
            g.wbv_records = vec![mk_flat_rec("WBV", 0, 1000.0, 2.0)];
            g.linearity_records = vec![mk_lin_rec(0, -100.0)];
        }

        // Start AC Flatness rerun with keep_data_on_reruns = true
        let mut acf_cfg = shared.read().unwrap().ac_flatness_config.clone();
        acf_cfg.keep_data_on_reruns = true;
        let (c1, b1) = raw_http_call_seq(
            &addr,
            "/api/ac-flatness/start",
            None,
            Some(seq_of(&shared)),
            &serde_json::to_string(&acf_cfg).unwrap(),
        );
        assert_eq!(c1, 200, "{b1}");

        // Start WBV rerun with keep_data_on_reruns = true
        let mut wbv_cfg = shared.read().unwrap().wbv_config.clone();
        wbv_cfg.keep_data_on_reruns = true;
        let (c2, b2) = raw_http_call_seq(
            &addr,
            "/api/ac-flatness/start",
            None,
            Some(seq_of(&shared)),
            &serde_json::to_string(&wbv_cfg).unwrap(),
        );
        assert_eq!(c2, 200, "{b2}");

        // Start Linearity rerun with keep_data_on_reruns = true
        let mut lin_cfg = shared.read().unwrap().linearity_config.clone();
        lin_cfg.keep_data_on_reruns = true;
        let (c3, b3) = raw_http_call_seq(
            &addr,
            "/api/linearity/start",
            None,
            Some(seq_of(&shared)),
            &serde_json::to_string(&lin_cfg).unwrap(),
        );
        assert_eq!(c3, 200, "{b3}");

        // Simulate engine point + sweep completion containing ONLY the rerun's records
        let acf_new = mk_flat_rec("ACV", 0, 10_000.0, 5.0);
        let wbv_new = mk_flat_rec("WBV", 0, 100_000.0, 7.0);
        let lin_new = mk_lin_rec(0, 100.0);
        {
            let mut g = shared.write().unwrap();
            g.apply_engine_event(&EngineEvent::AcFlatnessPointCompleted(acf_new.clone()));
            g.apply_engine_event(&EngineEvent::AcFlatnessPointCompleted(wbv_new.clone()));
            g.apply_engine_event(&EngineEvent::LinearityPointCompleted(lin_new.clone()));

            assert_eq!(g.ac_flatness_records.len(), 2);
            assert_eq!(g.wbv_records.len(), 2);
            assert_eq!(g.linearity_records.len(), 2);

            g.wbv_running = false;
            g.apply_engine_event(&EngineEvent::AcFlatnessSweepCompleted {
                records: vec![acf_new],
                aborted: false,
            });
            g.wbv_running = true;
            g.apply_engine_event(&EngineEvent::AcFlatnessSweepCompleted {
                records: vec![wbv_new],
                aborted: false,
            });
            g.apply_engine_event(&EngineEvent::LinearitySweepCompleted {
                records: vec![lin_new],
                aborted: false,
            });

            assert_eq!(
                g.ac_flatness_records.len(),
                2,
                "prior AC flatness record must survive completion"
            );
            assert_eq!(g.ac_flatness_records[0].programmed_freq_hz, 1000.0);
            assert_eq!(g.ac_flatness_records[1].programmed_freq_hz, 10_000.0);

            assert_eq!(
                g.wbv_records.len(),
                2,
                "prior WBV record must survive completion"
            );
            assert_eq!(g.wbv_records[0].programmed_freq_hz, 1000.0);
            assert_eq!(g.wbv_records[1].programmed_freq_hz, 100_000.0);

            assert_eq!(
                g.linearity_records.len(),
                2,
                "prior linearity record must survive completion"
            );
            assert_eq!(g.linearity_records[0].pct_full_scale, -100.0);
            assert_eq!(g.linearity_records[1].pct_full_scale, 100.0);
        }

        // Now start a rerun with keep_data_on_reruns = false -> clears prior records
        acf_cfg.keep_data_on_reruns = false;
        let (c4, b4) = raw_http_call_seq(
            &addr,
            "/api/ac-flatness/start",
            None,
            Some(seq_of(&shared)),
            &serde_json::to_string(&acf_cfg).unwrap(),
        );
        assert_eq!(c4, 200, "{b4}");
        assert!(shared.read().unwrap().ac_flatness_records.is_empty());

        srv.stop();
    }

    #[test]
    fn test_points_validation_error_does_not_advance_control_seq() {
        let (mut srv, shared, _recv) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        let initial_seq = seq_of(&shared);

        // 400 unknown action
        let (c1, _) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(initial_seq),
            r#"{"action":"bogus"}"#,
        );
        assert_eq!(c1, 400);
        assert_eq!(seq_of(&shared), initial_seq);

        // 404 out-of-range delete
        let (c2, _) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(initial_seq),
            r#"{"action":"delete","index":99999}"#,
        );
        assert_eq!(c2, 404);
        assert_eq!(seq_of(&shared), initial_seq);

        // 400 invalid point function
        let (c3, _) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(initial_seq),
            r#"{"action":"add","point":{"enabled":true,"function":"NOPE","range_token":"AUTO","value":1.0,"unit":"V","freq_hz":0.0}}"#,
        );
        assert_eq!(c3, 400);
        assert_eq!(seq_of(&shared), initial_seq);

        // Immediate valid retry with the SAME initial_seq succeeds (no 409 stale_control_seq)
        let (c4, b4) = raw_http_call_seq(
            &addr,
            "/api/test-points",
            None,
            Some(initial_seq),
            r#"{"action":"enable_all"}"#,
        );
        assert_eq!(c4, 200, "{b4}");
        assert_eq!(seq_of(&shared), initial_seq + 1);

        srv.stop();
    }

    #[test]
    fn web_api_flags_and_rejects_duplicate_instrument_endpoints() {
        let (mut srv, shared, cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            g.app_flavor = AppFlavor::Cal57xx;
            g.run_config.calibrator_endpoint = pandora_transport::EndpointConfig::Visa {
                resource: "GPIB1::22::INSTR".to_string(),
            };
            g.run_config.meter_endpoint = pandora_transport::EndpointConfig::Visa {
                resource: "gpib1::22::instr".to_string(),
            };
        }

        // /api/state exposes the plain-English endpoint_conflicts list
        let (st_code, st_body) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(st_code, 200);
        let st_json: serde_json::Value = serde_json::from_str(&st_body).unwrap();
        let conflicts = st_json["endpoint_conflicts"].as_array().unwrap();
        assert_eq!(conflicts.len(), 1);
        assert!(conflicts[0]["message"]
            .as_str()
            .unwrap()
            .contains("Duplicate instrument connection endpoint"));

        // /api/bench/connect and /api/campaign/start both return HTTP 400 and do not dispatch commands
        let seq = seq_of(&shared);
        let (c_conn, b_conn) =
            raw_http_call_seq(&addr, "/api/bench/connect", None, Some(seq), "{}");
        assert_eq!(c_conn, 400, "{b_conn}");
        assert!(b_conn.contains("Duplicate instrument connection endpoint"));
        assert_eq!(seq_of(&shared), seq);

        let (c_camp, b_camp) =
            raw_http_call_seq(&addr, "/api/campaign/start", None, Some(seq), "{}");
        assert_eq!(c_camp, 400, "{b_camp}");
        assert!(b_camp.contains("Duplicate instrument connection endpoint"));
        assert_eq!(seq_of(&shared), seq);
        assert!(cmd_rx(100).is_none());

        srv.stop();
    }

    #[test]
    fn web_ui_and_api_support_protocol_step_high_voltage_and_fault_halt_gates() {
        // 1. Web UI HTML renders interactive cards for every OperatorGate variant
        assert!(WEB_UI_HTML.contains("pg.ProtocolStepGate"));
        assert!(WEB_UI_HTML.contains("pg.ConfirmHighVoltage"));
        assert!(WEB_UI_HTML.contains("pg.DiagnosticFaultHalt"));

        let (mut srv, shared, cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        // 2. ProtocolStepGate: visible in /api/state and resolvable via /api/gate/resolve
        {
            let mut g = shared.write().unwrap();
            g.pending_gate = Some((
                11,
                OperatorGate::ProtocolStepGate {
                    point_label: "DCV 10 V".into(),
                    message: "Verify thermal soak before proceeding.".into(),
                    wiring_group: None,
                },
            ));
        }
        let (st_code, st_body) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(st_code, 200);
        let st_json: serde_json::Value = serde_json::from_str(&st_body).unwrap();
        assert_eq!(st_json["pending_gate_id"], 11);
        assert_eq!(
            st_json["pending_gate"]["ProtocolStepGate"]["point_label"],
            "DCV 10 V"
        );
        let seq = seq_of(&shared);
        let (c1, b1) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            None,
            Some(seq),
            r#"{"gate_id":11,"decision":"proceed"}"#,
        );
        assert_eq!(c1, 200, "{b1}");
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ResolveGate {
                gate_id: 11,
                decision: GateDecision::Proceed
            })
        ));

        // 3. ConfirmHighVoltage: resolving with proceed unlocks allow_hv_above_100v
        {
            let mut g = shared.write().unwrap();
            g.run_config.allow_hv_above_100v = false;
            g.pending_gate = Some((
                12,
                OperatorGate::ConfirmHighVoltage {
                    max_voltage_v: 1000.0,
                    function: "DCV".into(),
                },
            ));
        }
        let seq = seq_of(&shared);
        let (c2, b2) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            None,
            Some(seq),
            r#"{"gate_id":12,"decision":"proceed"}"#,
        );
        assert_eq!(c2, 200, "{b2}");
        assert!(shared.read().unwrap().run_config.allow_hv_above_100v);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ResolveGate {
                gate_id: 12,
                decision: GateDecision::Proceed
            })
        ));

        // 4. DiagnosticFaultHalt: resolvable with abort without needing control_seq
        {
            let mut g = shared.write().unwrap();
            g.pending_gate = Some((
                13,
                OperatorGate::DiagnosticFaultHalt {
                    substate: "DC_ZERO".into(),
                    faults: vec![(205, "Hardware failure".into())],
                },
            ));
        }
        let (c3, b3) = raw_http_call(
            &addr,
            "POST",
            "/api/gate/resolve",
            None,
            r#"{"gate_id":13,"decision":"abort"}"#,
        );
        assert_eq!(c3, 200, "{b3}");
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ResolveGate {
                gate_id: 13,
                decision: GateDecision::AbortToStandby
            })
        ));

        srv.stop();
    }

    #[test]
    fn web_ui_phase2_bench_lab_suites_adjustments_service_and_bezel_parity() {
        // 1. UI HTML parity markers for all Phase 2 host-app workspaces & controls
        assert!(WEB_UI_HTML.contains("id=\"btn-lab-config\""));
        assert!(WEB_UI_HTML.contains("id=\"lab-config-modal\""));
        assert!(WEB_UI_HTML.contains("1. Bench Connection &amp; Instrument Configuration"));
        assert!(WEB_UI_HTML.contains("Start Basic Calibration"));
        assert!(WEB_UI_HTML.contains("Start Extended Calibration"));
        assert!(WEB_UI_HTML.contains("applyFnSuitePreset('all')"));
        assert!(WEB_UI_HTML.contains("5. Instrument Adjustments (NVM Write Procedures)"));
        assert!(WEB_UI_HTML.contains("8. Service, Calibration Vault &amp; Backups"));
        assert!(WEB_UI_HTML.contains("bezel-tiles"));
        assert!(WEB_UI_HTML.contains("bezel-digits-5790"));

        let (mut srv, shared, cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        // 2. Bench Connection configuration update
        let seq = seq_of(&shared);
        let bench_body = serde_json::json!({
            "calibrator_family": "fluke5730_a",
            "meter_has_opt002": true,
            "meter_5790a_enabled": true,
            "user_tags": {
                "calibrator": "Primary 5730A",
                "meter_3458a": "Ref 3458A-1",
                "meter_5790a": "AC Std 5790A",
                "thp_sensor": ""
            }
        })
        .to_string();
        let (c_bc, b_bc) =
            raw_http_call_seq(&addr, "/api/bench/config", None, Some(seq), &bench_body);
        assert_eq!(c_bc, 200, "{b_bc}");
        {
            let g = shared.read().unwrap();
            assert_eq!(
                g.run_config.calibrator_family,
                pandora_core::CalibratorFamily::Fluke5730A
            );
            assert!(g.run_config.meter_has_opt002);
            assert!(g.run_config.meter_5790a_endpoint.is_some());
            assert_eq!(g.run_config.user_tags.calibrator, "Primary 5730A");
            assert!(g.mcp_config_dirty);
        }

        // 3. Bench precheck & VISA scan dispatch
        let seq = seq_of(&shared);
        let (c_pre, _) = raw_http_call_seq(&addr, "/api/bench/precheck", None, Some(seq), "{}");
        assert_eq!(c_pre, 200);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::PrecheckBench { .. })
        ));

        let seq = seq_of(&shared);
        let (c_visa, _) = raw_http_call_seq(&addr, "/api/bench/scan-visa", None, Some(seq), "{}");
        assert_eq!(c_visa, 200);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ScanVisaResources)
        ));

        // 4. Lab Config update reflected in /api/state
        let seq = seq_of(&shared);
        let mut lc = LabConfiguration::default();
        lc.identity.lab_name = "Primary Standards Lab".into();
        lc.identity.operator_name = "Metrologist A".into();
        let lc_json = serde_json::to_string(&lc).unwrap();
        let (c_lc, b_lc) = raw_http_call_seq(&addr, "/api/lab-config", None, Some(seq), &lc_json);
        assert_eq!(c_lc, 200, "{b_lc}");
        let (st_c, st_b) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(st_c, 200);
        let st_v: serde_json::Value = serde_json::from_str(&st_b).unwrap();
        assert_eq!(
            st_v["run_config"]["lab_config"]["identity"]["lab_name"],
            "Primary Standards Lab"
        );

        // 5. Read-only Basic & Extended Calibration start cleanly; NVM adjustment blocked when locked
        let seq = seq_of(&shared);
        let (c_ext, b_ext) = raw_http_call_seq(
            &addr,
            "/api/campaign/start",
            None,
            Some(seq),
            r#"{"operation_mode":"extended_calibration"}"#,
        );
        assert_eq!(c_ext, 200, "{b_ext}");
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::StartCampaign { phases, .. })
                if phases == vec![CalibrationPhase::PerformanceVerification]
        ));

        let seq = seq_of(&shared);
        let (c_adj_blk, b_adj_blk) = raw_http_call_seq(
            &addr,
            "/api/campaign/start",
            None,
            Some(seq),
            r#"{"operation_mode":"artifact_adjustment57xx"}"#,
        );
        assert_eq!(c_adj_blk, 403, "{b_adj_blk}");
        assert!(cmd_rx(100).is_none());

        // 6. Adjustments password unlock gate + FORMAT RNG gate
        let seq = seq_of(&shared);
        let (c_bad_pw, _) = raw_http_call_seq(
            &addr,
            "/api/adjustments/unlock",
            None,
            Some(seq),
            r#"{"password":"wrong-password"}"#,
        );
        assert_eq!(c_bad_pw, 403);
        assert!(!shared.read().unwrap().run_config.adjustments_unlocked);

        let (c_rng_blk, _) = raw_http_call_seq(
            &addr,
            "/api/service/reset-range-constants",
            None,
            Some(seq),
            r#"{"confirm":true}"#,
        );
        assert_eq!(c_rng_blk, 403);

        let ok_pw = serde_json::json!({"password": ADJUSTMENT_UNLOCK_PASSWORD}).to_string();
        let (c_ok_pw, b_ok_pw) =
            raw_http_call_seq(&addr, "/api/adjustments/unlock", None, Some(seq), &ok_pw);
        assert_eq!(c_ok_pw, 200, "{b_ok_pw}");
        assert!(shared.read().unwrap().run_config.adjustments_unlocked);

        let seq = seq_of(&shared);
        let (c_adj_ok, b_adj_ok) = raw_http_call_seq(
            &addr,
            "/api/campaign/start",
            None,
            Some(seq),
            r#"{"operation_mode":"artifact_adjustment57xx"}"#,
        );
        assert_eq!(c_adj_ok, 200, "{b_adj_ok}");
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::StartCampaign { phases, .. })
                if phases == vec![CalibrationPhase::ExternalArtifactCal]
        ));

        // 7. Service backups & read-only manual query
        let seq = seq_of(&shared);
        let (c_bkp1, _) = raw_http_call_seq(
            &addr,
            "/api/service/backup-calibrator",
            None,
            Some(seq),
            "{}",
        );
        assert_eq!(c_bkp1, 200);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::CaptureCalibratorBackup { .. })
        ));

        let seq = seq_of(&shared);
        let (c_bkp2, _) = raw_http_call_seq(
            &addr,
            "/api/service/backup-meter",
            None,
            Some(seq),
            r#"{"include_u132_nvram":true}"#,
        );
        assert_eq!(c_bkp2, 200);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::CaptureMeter3458ABackup {
                include_u132_nvram: true,
                ..
            })
        ));

        let seq = seq_of(&shared);
        let (c_mq, _) = raw_http_call_seq(
            &addr,
            "/api/service/manual-query",
            None,
            Some(seq),
            r#"{"target":"meter","query":"TEMP?"}"#,
        );
        assert_eq!(c_mq, 200);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ManualReadOnlyQuery {
                target_is_meter: true,
                ref query,
                ..
            }) if query == "TEMP?"
        ));

        srv.stop();
    }

    #[test]
    fn web_config_accepts_lowercase_spec_interval_rejects_out_of_range_and_clears_datron_session() {
        let (mut srv, shared, _cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            g.app_flavor = AppFlavor::Datron4708;
            g.run_config.calibrator_family = pandora_core::CalibratorFamily::Datron4808;
            let stats = pandora_core::SampleBurstStats::compute_with_discard(
                10.0,
                vec![10.0; 4],
                0,
                Some(1.0),
            );
            g.completed_results.push(RangePointResult {
                index: 0,
                completed_at: Utc::now(),
                phase: CalibrationPhase::PerformanceVerification,
                function: "DCV".into(),
                range_token: "R6".into(),
                point_label: "DCV 10 V".into(),
                nominal_setpoint: Some(10.0),
                nominal: 10.0,
                unit: "V".into(),
                freq_hz: 0.0,
                measured_freq_hz: None,
                spec_ppm: 10.0,
                ref_uncert_ppm: Some(1.5),
                tur: Some(6.6),
                pre_stats: stats,
                post_stats: None,
                applied_adjustment: None,
                pre_grade: pandora_core::SpecGrade::Pass,
                post_grade: None,
                pct_of_spec_pre: 10.0,
                pct_of_spec_post: None,
                notes: String::new(),
                spec_source: "UNCERT?".into(),
                skipped_reason: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                env_temp_std_c: None,
                env_rh_std_pct: None,
                env_pressure_std_hpa: None,
                env_sample_count: 0,
                env_temp_samples_c: Vec::new(),
                env_rh_samples_pct: Vec::new(),
                env_pressure_samples_hpa: Vec::new(),
                annotation: None,
                dmm_range_label: None,
                run_id: None,
                attempt: None,
                capture_stage: None,
                units_basis: None,
                readback_source: None,
                instrument_roles: None,
                post_run_id: None,
                post_attempt: None,
                superseded_post: Vec::new(),
                point_id: String::new(),
                readback_at: None,
                failed_attempts: Vec::new(),
                env_age_secs: None,
                capture_context: None,
                disciplined_audit: None,
                zero_null_offset: None,
            });
        }

        // 1. Lowercase ref_spec_interval ("days90") is accepted by /api/config/update (2.1)
        let seq = seq_of(&shared);
        let (c_iv, b_iv) = raw_http_call_seq(
            &addr,
            "/api/config/update",
            None,
            Some(seq),
            r#"{"ref_spec_interval":"days90"}"#,
        );
        assert_eq!(c_iv, 200, "days90 must be accepted: {b_iv}");
        assert_eq!(
            shared.read().unwrap().run_config.ref_spec_interval,
            CalInterval::Days90
        );

        // 2. Out-of-range numeric fields are rejected with HTTP 400 and NOT stored (2.3)
        let orig_aper = shared.read().unwrap().run_config.ac_aperture_secs;
        let seq = seq_of(&shared);
        let (c_low, _) = raw_http_call_seq(
            &addr,
            "/api/config/update",
            None,
            Some(seq),
            r#"{"ac_aperture_secs":2.5e-7}"#,
        );
        assert_eq!(c_low, 400);
        let (c_high, _) = raw_http_call_seq(
            &addr,
            "/api/config/update",
            None,
            Some(seq),
            r#"{"ac_aperture_secs":2.0}"#,
        );
        assert_eq!(c_high, 400);
        let (c_nplc, _) = raw_http_call_seq(
            &addr,
            "/api/config/update",
            None,
            Some(seq),
            r#"{"nplc":0.0}"#,
        );
        assert_eq!(c_nplc, 400);
        assert_eq!(
            shared.read().unwrap().run_config.ac_aperture_secs,
            orig_aper
        );

        // 3. Fresh session reset on Datron clears completed_results (2.4)
        assert_eq!(shared.read().unwrap().completed_results.len(), 1);
        let seq = seq_of(&shared);
        let (c_rst, _) = raw_http_call_seq(
            &addr,
            "/api/session/reset",
            None,
            Some(seq),
            r#"{"start_immediately":false}"#,
        );
        assert_eq!(c_rst, 200);
        assert!(shared.read().unwrap().completed_results.is_empty());

        // 4. Web UI HTML uses `sampleCal72` (reading `cal72`) and renders pending gate card in 3458A views (2.2, 2.10)
        assert!(WEB_UI_HTML.contains("function sampleCal72(p)"));
        assert!(WEB_UI_HTML.contains("id=\"drift-gate-host\""));

        // 5. Favicon & branding assets return 200 with embedded ICO/SVG (no CSP-blocked data:,),
        //    refused config saves show an error message (2.13), AC flatness/wideband use 8 decimals, Fluke model not duplicated (3.3, 3.4)
        let (c_fav, fav_body) = raw_http_call(&addr, "GET", "/favicon.ico", None, "");
        assert_eq!(c_fav, 200);
        assert!(!fav_body.is_empty());
        let (c_svg, svg_body) = raw_http_call(&addr, "GET", "/assets/icon.svg", None, "");
        assert_eq!(c_svg, 200);
        assert!(svg_body.contains("<svg"));
        let (c_logo, logo_body) = raw_http_call(&addr, "GET", "/assets/logo-dark.svg", None, "");
        assert_eq!(c_logo, 200);
        assert!(logo_body.contains("<svg"));
        assert!(WEB_UI_HTML.contains("link rel=\"icon\" href=\"/favicon.ico\""));
        assert!(WEB_UI_HTML.contains("href=\"/assets/icon.svg\""));
        assert!(!WEB_UI_HTML.contains("link rel=\"icon\" href=\"data:,\""));
        assert!(WEB_UI_HTML.contains("Save refused: "));
        assert!(WEB_UI_HTML.contains("function formatFlukeModel(raw)"));
        assert!(WEB_UI_HTML.contains("Number(r.measured_mean||0).toFixed(8)"));

        // 6. Incremental WebMcpSync::pull_into tracks appends and epoch resets without full re-cloning (4.1)
        use pandora_core::mcp::McpStateSync;
        let sync = WebMcpSync(shared.clone());
        let mut mcp_state = pandora_core::mcp::McpTrackedState::new(
            pandora_core::CalibratorFamily::Datron4808,
            true,
        );
        sync.pull_into(&mut mcp_state);
        assert_eq!(mcp_state.completed_results.len(), 0);
        {
            let mut g = shared.write().unwrap();
            g.apply_engine_event(&EngineEvent::Log {
                timestamp: chrono::Utc::now(),
                level: pandora_core::LogLevel::Info,
                message: "delta-1".into(),
            });
            g.apply_engine_event(&EngineEvent::Log {
                timestamp: chrono::Utc::now(),
                level: pandora_core::LogLevel::Info,
                message: "delta-2".into(),
            });
        }
        sync.pull_into(&mut mcp_state);
        assert_eq!(mcp_state.activity_log.front().unwrap().2, "delta-2");
        assert_eq!(mcp_state.activity_log[1].2, "delta-1");

        srv.stop();
    }

    #[test]
    fn hv_prompt_card_and_number_box_limits_match_desktop_on_57xx_and_datron() {
        let (mut srv, shared, cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();

        // ConfirmHighVoltage web UI card exposes desktop-matching PROCEED / Skip > {hvThr} V Points / ABORT buttons
        assert!(WEB_UI_HTML.contains("PROCEED (Unlock &gt; ${hvThr} V)"));
        assert!(WEB_UI_HTML.contains("Skip &gt; ${hvThr} V Points"));
        assert!(WEB_UI_HTML.contains("onclick=\"resolveGate('abort', null)\">ABORT</button>"));

        // Skip > 100 V Points resolves ConfirmHighVoltage with SkipStep without unlocking HV
        {
            let mut g = shared.write().unwrap();
            g.run_config.allow_hv_above_100v = false;
            g.pending_gate = Some((
                51,
                OperatorGate::ConfirmHighVoltage {
                    max_voltage_v: 1000.0,
                    function: "DCV".into(),
                },
            ));
        }
        let seq = seq_of(&shared);
        let (c_skip, b_skip) = raw_http_call_seq(
            &addr,
            "/api/gate/resolve",
            None,
            Some(seq),
            r#"{"gate_id":51,"decision":"skip"}"#,
        );
        assert_eq!(c_skip, 200, "{b_skip}");
        assert!(!shared.read().unwrap().run_config.allow_hv_above_100v);
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ResolveGate {
                gate_id: 51,
                decision: GateDecision::SkipStep
            })
        ));

        // ABORT resolves ConfirmHighVoltage with AbortToStandby without requiring control_seq
        {
            let mut g = shared.write().unwrap();
            g.pending_gate = Some((
                52,
                OperatorGate::ConfirmHighVoltage {
                    max_voltage_v: 1000.0,
                    function: "ACV".into(),
                },
            ));
        }
        let (c_abort, b_abort) = raw_http_call(
            &addr,
            "POST",
            "/api/gate/resolve",
            None,
            r#"{"gate_id":52,"decision":"abort"}"#,
        );
        assert_eq!(c_abort, 200, "{b_abort}");
        assert!(matches!(
            cmd_rx(200),
            Some(EngineCommand::ResolveGate {
                gate_id: 52,
                decision: GateDecision::AbortToStandby
            })
        ));

        // Web UI AC flatness/WBV HTML enforces desktop min/max attributes on all 13 boxes
        for snippet in [
            r#"id="${pfx}-a0" type="number" min="0.00001" max="${maxAmp}""#,
            r#"id="${pfx}-a1" type="number" min="0.00001" max="${maxAmp}""#,
            r#"id="${pfx}-ax" type="number" min="0.00001" max="${maxAmp}""#,
            r#"id="${pfx}-f0" type="number" min="10" max="${maxFreq}""#,
            r#"id="${pfx}-f1" type="number" min="10" max="${maxFreq}""#,
            r#"id="${pfx}-fpts" type="number" min="2" max="200""#,
            r#"id="${pfx}-fstep" type="number" min="1" max="${maxFreq}""#,
            r#"id="${pfx}-refa" type="number" min="0.00001" max="${maxAmp}""#,
            r#"id="${pfx}-reff" type="number" min="10" max="${maxFreq}""#,
            r#"id="${pfx}-soak" type="number" min="0" max="600""#,
            r#"id="${pfx}-samp" type="number" min="1" max="100000""#,
            r#"id="${pfx}-rej" type="number" min="0" max="99999""#,
            r#"id="${pfx}-aper" type="number" min="0.0000005" max="1""#,
        ] {
            assert!(
                WEB_UI_HTML.contains(snippet),
                "Missing expected desktop-aligned input bounds in web_ui.html: {snippet}"
            );
        }

        // Server validation matches desktop limits including Datron WBV 10 V vs Fluke WBV 3.5 V
        let wbv = pandora_core::AcFlatnessSweepConfig {
            function: "WBV".to_string(),
            ref_meter: LinearityRefMeter::Fluke5790A,
            amp_start: 8.0,
            amp_stop: 8.0,
            ref_amp: 8.0,
            ..Default::default()
        };
        assert!(validate_ac_flatness_config(&wbv, true).is_ok());
        assert!(validate_ac_flatness_config(&wbv, false).is_err());

        let mut bad_pts = pandora_core::AcFlatnessSweepConfig {
            freq_log_points: 201,
            ..Default::default()
        };
        assert!(validate_ac_flatness_config(&bad_pts, false).is_err());
        bad_pts.freq_log_points = 1;
        assert!(validate_ac_flatness_config(&bad_pts, false).is_err());

        let bad_samp = pandora_core::AcFlatnessSweepConfig {
            samples_per_step: 100_001,
            ..Default::default()
        };
        assert!(validate_ac_flatness_config(&bad_samp, false).is_err());

        let bad_soak = pandora_core::AcFlatnessSweepConfig {
            soak_secs: 601.0,
            ..Default::default()
        };
        assert!(validate_ac_flatness_config(&bad_soak, false).is_err());

        srv.stop();
    }

    #[test]
    fn cal72_web_csv_and_deep_use_full_lossless_disk_history_when_ram_is_compacted() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "pandora_web_cal72_lossless_{}_{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let csv_path = tmp_dir.join("slot_1_cal72.csv");

        let base_ts = chrono::Utc::now() - chrono::Duration::hours(200);
        let all_samples: Vec<Cal72Sample> = (0..200usize)
            .map(|i| Cal72Sample {
                timestamp_utc: base_ts + chrono::Duration::hours(i as i64),
                elapsed_hours: i as f64,
                slot_id: "slot_1".into(),
                meter_id: "HP3458A".into(),
                event_kind: "PASSIVE".into(),
                temp_c: 35.0 + (i % 5) as f64 * 0.2,
                temp_imputed: false,
                cal72: 0.9977 + (i as f64) * 1e-9,
                cal72_ppm: (i as f64) * 0.001,
                cal73: None,
                cal_40k_ohm: None,
                cal_7v_ref: None,
                calnum: Some(42),
                dcv_mean_v: None,
                rms_noise_ppm: None,
                allan_dev_ppm: None,
                nplc1_vs_100_ppm: None,
                err_codes: String::new(),
                extra_constants: std::collections::BTreeMap::new(),
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                calstr: String::new(),
                annotation: None,
            })
            .collect();
        pandora_core::write_all_samples_csv(&csv_path, &all_samples).unwrap();

        let compacted: Vec<Cal72Sample> =
            all_samples[..pandora_core::MAX_IN_MEMORY_CAL72_SAMPLES].to_vec();
        let mut analysis = analyze_slot_with_limit("slot_1", &compacted, 0.43);
        analysis.sample_count = all_samples.len();

        let (mut srv, shared, _cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            let slot_id = g.cal72_slots[0].slot_id.clone();
            g.apply_engine_event(&EngineEvent::Cal72SlotUpdated {
                slot_id,
                csv_path: csv_path.clone(),
                samples: compacted.clone(),
                analysis,
            });
        }

        // WebMcpSync must report the full monotonic sample_count (200), not the 128 RAM cap
        use pandora_core::mcp::McpStateSync;
        let mut mcp_state = pandora_core::mcp::McpTrackedState::new(
            pandora_core::CalibratorFamily::Fluke5700A,
            true,
        );
        WebMcpSync(Arc::clone(&shared)).pull_into(&mut mcp_state);
        assert_eq!(mcp_state.cal72_slots[0].sample_count, 200);
        assert_eq!(
            shared.read().unwrap().cal72_slots[0].samples.len(),
            pandora_core::MAX_IN_MEMORY_CAL72_SAMPLES
        );

        // GET /api/csv/0 serves all 200 lossless rows from disk
        let (status, csv_body) = raw_http_call(&addr, "GET", "/api/csv/0", None, "");
        assert_eq!(status, 200);
        let data_lines = csv_body
            .lines()
            .filter(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with('#') && !t.starts_with("timestamp_utc")
            })
            .count();
        assert_eq!(data_lines, 200);

        // POST /api/deep analyzes all 200 lossless rows from disk
        let deep_req = serde_json::json!({
            "slot_idx": 0,
            "mode": "full",
            "param_a": 0.0,
            "param_b": 0.0,
            "rezero": false,
            "ref_temp_c": 35.0,
            "iso_target_c": 35.0,
            "iso_tol_c": 0.5,
            "constant_key": "CAL72",
            "compensate_ltz_steps": false
        })
        .to_string();
        let (status, deep_body) = raw_http_call(&addr, "POST", "/api/deep", None, &deep_req);
        assert_eq!(status, 200, "deep body: {deep_body}");
        let deep_json: serde_json::Value = serde_json::from_str(&deep_body).unwrap();
        assert_eq!(deep_json["total_session_samples"].as_u64(), Some(200));

        srv.stop();
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn web_ui_table_columns_and_captions_match_desktop_parity() {
        // 1. Desktop-matching table headers in web_ui.html
        for expected in [
            "<th>Function</th><th>Test Point</th><th>Calibrator Output</th><th>Cal Range</th><th>DMM Range</th><th>Standard Reading</th><th>Error</th><th>DMM Uncert.</th><th>UUT Spec</th><th>% Total</th><th>Total Uncertainty</th><th>TUR</th><th>Temp (°C)</th><th>RH (%)</th><th>Press (hPa)</th><th>Verdict</th><th>Flags / Notes</th><th>Annotation</th>",
            "<th>Value</th><th>Unit</th><th>Freq (Hz)</th><th>Detector</th><th>Sense</th><th>NPLC / APER(s)</th><th>Soak (s)</th><th>Ref Unc (ppm)</th><th>DMM Range</th><th>Samples</th><th>Reject</th><th>Retries</th><th>Gate</th><th>Action</th>",
            "<th>Seq #</th><th>Timestamp</th><th>Instrument</th><th>Gateway / Host</th><th>Interface / Bus</th><th>PAD</th><th>Direction</th><th>Duration</th><th>Payload</th>",
            "<th>UTC Timestamp</th><th>Hours</th><th>Event</th><th>TEMP?</th><th>Lab THP</th><th>CAL? 72</th><th>Δ (ppm)</th><th>CAL? 1,1 (40kΩ)</th><th>CAL? 2,1 (7V)</th><th>Noise RMS</th><th>NPLC 1-100</th><th>CALSTR?</th><th>Errors</th><th>Annotation</th>",
        ] {
            assert!(
                WEB_UI_HTML.contains(expected),
                "web_ui.html missing desktop-parity table headers: {expected}"
            );
        }

        // 2. Desktop-matching captions in web_ui.html
        for caption in [
            "Connect &amp; Verify All Instruments",
            "Release Instruments to Local Control",
            "Archive Current Results &amp; Start Fresh Session",
            "Archive &amp; Reset to Idle Day-0",
            "Wiring & Procedure Help",
            "Unlock High-Voltage Output (&gt; ${hvThr} V up to 1100 V)",
            "Open Help Manual",
            "ppm/d Limit Cone",
            "id=\"cfg-reads\"",
            "/> reads</label>",
        ] {
            assert!(
                WEB_UI_HTML.contains(caption),
                "web_ui.html missing desktop-parity caption: {caption}"
            );
        }

        // 2b. Web results table uses authoritative r.verdict / r.verdict_label, never signed pctSpec <= 100
        assert!(!WEB_UI_HTML.contains("pctSpec <= 100"));
        assert!(WEB_UI_HTML.contains("r.verdict_label"));

        // 3. /api/state exposes cal72_drift_limit_ppm_per_day, authoritative point verdicts (including negative errors), and 11-column bus_events_tail rows
        let (mut srv, shared, _cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            let neg_fail_stats = pandora_core::SampleBurstStats::compute_with_discard(
                -0.1,
                vec![-0.099_997_758; 3],
                0,
                Some(0.5),
            );
            g.completed_results.push(RangePointResult {
                index: 0,
                completed_at: Utc::now(),
                phase: CalibrationPhase::PerformanceVerification,
                function: "DCV".into(),
                range_token: "DC220MV".into(),
                point_label: "DCV -0.1 V".into(),
                nominal_setpoint: Some(-0.1),
                nominal: -0.1,
                unit: "V".into(),
                freq_hz: 0.0,
                measured_freq_hz: None,
                spec_ppm: 3.5,
                ref_uncert_ppm: Some(0.5),
                tur: Some(7.0),
                pre_stats: neg_fail_stats,
                post_stats: None,
                applied_adjustment: None,
                pre_grade: pandora_core::SpecGrade::Bad,
                post_grade: None,
                pct_of_spec_pre: -640.6,
                pct_of_spec_post: None,
                notes: String::new(),
                spec_source: "90d".into(),
                skipped_reason: None,
                env_temp_c: None,
                env_rh_pct: None,
                env_pressure_hpa: None,
                env_temp_std_c: None,
                env_rh_std_pct: None,
                env_pressure_std_hpa: None,
                env_sample_count: 0,
                env_temp_samples_c: Vec::new(),
                env_rh_samples_pct: Vec::new(),
                env_pressure_samples_hpa: Vec::new(),
                annotation: None,
                dmm_range_label: None,
                run_id: None,
                attempt: None,
                capture_stage: None,
                units_basis: None,
                readback_source: None,
                instrument_roles: None,
                post_run_id: None,
                post_attempt: None,
                superseded_post: Vec::new(),
                point_id: String::new(),
                readback_at: None,
                failed_attempts: Vec::new(),
                env_age_secs: None,
                capture_context: None,
                disciplined_audit: None,
                zero_null_offset: None,
            });
            g.apply_engine_event(&EngineEvent::Bus(BusEvent {
                seq: 42,
                timestamp: Utc::now(),
                backend: "vxi11:192.0.2.10/gpib0:22".to_string(),
                target: "HP3458A".to_string(),
                direction: pandora_transport::BusDirection::Tx,
                payload: "TEMP?".to_string(),
                eoi: true,
                stb: None,
                elapsed_us: 1250,
            }));
        }
        let (code, body) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(code, 200);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert!(v["cal72_drift_limit_ppm_per_day"].as_f64().is_some());
        assert_eq!(v["completed_results"][0]["verdict"], "Fail");
        assert_eq!(v["completed_results"][0]["verdict_label"], "FAIL");
        let row = v["bus_events_tail"][0].as_array().unwrap();
        assert_eq!(row.len(), 11);
        assert_eq!(row[0], "HP3458A");
        assert_eq!(row[1], "TX");
        assert_eq!(row[2], "TEMP?");
        assert_eq!(row[4], 42);
        assert_eq!(row[10], "1.25 ms");
        srv.stop();
    }

    #[test]
    fn calibration_flavor_state_exposes_wbv_option_hv_threshold_and_datron_support() {
        let (mut srv, shared, _cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            g.app_flavor = AppFlavor::Calibration;
            g.run_config.calibrator_family = pandora_core::CalibratorFamily::Datron4808;
            g.run_config.datron_opt_70_wideband = false;
            g.run_config.meter_5790a_endpoint = None;
            g.meter_5790a_state = None;
            g.phase_wideband = false;
        }
        let (code, body) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(code, 200);
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["app_flavor"], "calibration");
        assert_eq!(v["wbv_option_available"], false);
        assert_eq!(
            v["hv_gate_threshold_v"].as_f64(),
            Some(pandora_core::HV_GATE_THRESHOLD_V)
        );

        // Enabling Datron Opt 70 Wideband flips wbv_option_available to true
        {
            let mut g = shared.write().unwrap();
            g.run_config.datron_opt_70_wideband = true;
        }
        let (code2, body2) = raw_http_call(&addr, "GET", "/api/state", None, "");
        assert_eq!(code2, 200);
        let v2: serde_json::Value = serde_json::from_str(&body2).unwrap();
        assert_eq!(v2["wbv_option_available"], true);

        // Verify web_ui.html recognises the unified calibration flavor and Datron family selection
        assert!(WEB_UI_HTML.contains("st.app_flavor === 'calibration'"));
        assert!(WEB_UI_HTML.contains("function isDatronMode(st)"));
        assert!(WEB_UI_HTML.contains("function hvThresholdV(st)"));
        assert!(!WEB_UI_HTML.contains("HIGH VOLTAGE SAFETY INTERLOCK (&gt; 100 V)"));

        srv.stop();
    }

    #[test]
    fn switching_calibrator_family_via_web_routes_updates_custom_points_table() {
        let (mut srv, shared, _cmd_rx) = spawn_unlocked_test_server();
        let addr = srv.bound_addr.clone();
        {
            let mut g = shared.write().unwrap();
            g.app_flavor = AppFlavor::Calibration;
            g.run_config.calibrator_family = pandora_core::CalibratorFamily::Fluke5720A;
            g.run_config.custom_points =
                default_editable_points_for_profile(VerificationPointProfile::ServiceManual);
            g.run_config.allow_hv_above_100v = true;
        }

        // Switch to Datron4808 via POST /api/bench/config
        let (code, body) = raw_http_call_seq(
            &addr,
            "/api/bench/config",
            None,
            Some(1),
            r#"{"calibrator_family":"datron4808"}"#,
        );
        assert_eq!(code, 200, "bench/config body: {body}");
        {
            let g = shared.read().unwrap();
            assert_eq!(
                g.run_config.calibrator_family,
                pandora_core::CalibratorFamily::Datron4808
            );
            assert!(
                !g.run_config.allow_hv_above_100v,
                "HV unlock must be disarmed when switching calibrator family"
            );
            assert!(
                g.run_config
                    .custom_points
                    .iter()
                    .filter(|p| !p.is_gate_row())
                    .all(|p| p.range_token.starts_with('R')),
                "Switching to Datron4808 via /api/bench/config must load Datron R1..R8 table"
            );
            assert!(
                g.run_config
                    .custom_points
                    .iter()
                    .any(|p| p.function == "DCV"
                        && p.range_token == "R6"
                        && (p.value - 10.0).abs() < 1e-9),
                "Datron4808 table must include 10 V DCV on R6"
            );
        }

        // Switch back to Fluke5720A via POST /api/config/update
        let (code2, body2) = raw_http_call_seq(
            &addr,
            "/api/config/update",
            None,
            Some(2),
            r#"{"calibrator_family":"fluke5720_a"}"#,
        );
        assert_eq!(code2, 200, "config/update body: {body2}");
        {
            let g = shared.read().unwrap();
            assert_eq!(
                g.run_config.calibrator_family,
                pandora_core::CalibratorFamily::Fluke5720A
            );
            assert!(
                g.run_config
                    .custom_points
                    .iter()
                    .any(|p| p.function == "DCV"
                        && !p.range_token.starts_with('R')
                        && (p.value - 10.0).abs() < 1e-9),
                "Switching back to Fluke5720A via /api/config/update must restore Fluke table"
            );
        }

        srv.stop();
    }
}
